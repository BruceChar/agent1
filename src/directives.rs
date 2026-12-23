//! Directives are scoped to one interactive prompt. File contents, jobs, past
//! messages and web requests are never scanned for commands.
use crate::domain::Workspace;
use anyhow::{Result, ensure};

pub const MODES: [(&str, &str); 3] = [
    ("chat", "对话 · 使用当前会话权限"),
    ("plan", "计划 · 仅分析并列出实施步骤"),
    ("review", "审查 · 只读检查问题和风险"),
];

pub fn token(marker: char, name: &str) -> String {
    if name.chars().any(char::is_whitespace) || name.starts_with('"') {
        format!("{marker}{}", serde_json::to_string(name).unwrap())
    } else {
        format!("{marker}{name}")
    }
}

#[derive(Default)]
pub struct Directives {
    pub bot: Option<usize>,
    pub skills: Vec<usize>,
    pub mode: Option<&'static str>,
    pub prompt: String,
}

impl Directives {
    pub fn parse(w: &Workspace, input: &str) -> Result<Self> {
        let out = Self::scan(w, input)?;
        ensure!(!out.prompt.is_empty(), "请在指令后输入任务");
        Ok(out)
    }

    /// A draft may contain just a mention before the task has been entered.
    pub fn draft_bot(w: &Workspace, input: &str, base: usize) -> Result<usize> {
        let bot = Self::scan(w, input)?.bot.unwrap_or(base);
        ensure!(bot < w.bots.len(), "找不到 Bot");
        Ok(bot)
    }

    fn scan(w: &Workspace, input: &str) -> Result<Self> {
        let mut out = Self::default();
        let mut fenced = false;
        for line in input.split_inclusive('\n') {
            let begin = line.trim_start();
            if begin.starts_with("~~~") || begin.starts_with("```") {
                fenced = !fenced;
                out.prompt.push_str(line);
                continue;
            }
            if fenced || line.starts_with("    ") {
                out.prompt.push_str(line);
                continue;
            }
            let mut rest = line;
            let mut code = false;
            while !rest.is_empty() {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let word = &rest[..end];
                let mut consumed = 0;
                if !code {
                    let matches = |prefix, name: &str| {
                        let cmd = token(prefix, name);
                        rest.strip_prefix(&cmd)
                            .filter(|tail| {
                                tail.is_empty()
                                    || tail.starts_with(char::is_whitespace)
                                    || tail.starts_with([
                                        '，', '。', '：', '、', ',', ':', '!', '！', '?', '？',
                                    ])
                            })
                            .map(|_| cmd.len())
                    };
                    match word.as_bytes().first() {
                        Some(b'@') => {
                            for (i, b) in w.bots.iter().enumerate() {
                                if let Some(n) = matches('@', &b.name) {
                                    ensure!(
                                        out.bot.is_none_or(|old| old == i),
                                        "一条消息只能唤醒一个 Bot"
                                    );
                                    out.bot = Some(i);
                                    consumed = n;
                                    break;
                                }
                            }
                        }
                        Some(b'$') => {
                            for (i, s) in w.skills.iter().enumerate() {
                                if let Some(n) = matches('$', &s.name) {
                                    ensure!(s.enabled, "请先在技能管理中启用 {}", s.name);
                                    if !out.skills.contains(&i) {
                                        out.skills.push(i)
                                    }
                                    consumed = n;
                                    break;
                                }
                            }
                        }
                        Some(b'/') => {
                            for (name, _) in MODES {
                                if let Some(n) = matches('/', name) {
                                    ensure!(
                                        out.mode.is_none_or(|old| old == name),
                                        "一条消息只能使用一个模式"
                                    );
                                    out.mode = Some(name);
                                    consumed = n;
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if consumed == 0 {
                    if word.matches('`').count() % 2 == 1 {
                        code = !code
                    }
                    out.prompt.push_str(word);
                    rest = &rest[end..];
                } else {
                    rest = &rest[consumed..];
                }
                let keep = rest.trim_start();
                out.prompt.push_str(&rest[..rest.len() - keep.len()]);
                rest = keep;
            }
        }
        out.prompt = out.prompt.trim().to_string();
        Ok(out)
    }
    pub fn read_only(&self) -> bool {
        matches!(self.mode, Some("plan" | "review"))
    }
    pub fn instructions(&self, w: &Workspace, base: usize) -> Result<String> {
        let bot = self.bot.unwrap_or(base);
        let mut instructions = w.instructions(bot)?;
        for &i in &self.skills {
            let s = &w.skills[i];
            if !w.bots[bot].skills.contains(&s.name) {
                instructions.push_str(&format!("\n技能 {}：\n{}", s.name, s.body));
            }
        }
        match self.mode {
            Some("plan") => instructions
                .push_str("\n本轮为计划模式。只读分析任务，列出步骤、依赖和验收方法，不执行变更。"),
            Some("review") => instructions.push_str(
                "\n本轮为审查模式。只读检查，按严重程度列出问题、依据和建议，不执行变更。",
            ),
            _ => {}
        }
        Ok(instructions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bot_mode_and_skill_are_applied_once() -> Result<()> {
        let mut w = Workspace::default();
        let d = Directives::parse(
            &w,
            "@会议助手 /plan $meeting-notes $source-review $source-review 整理会议",
        )?;
        assert_eq!(d.prompt, "整理会议");
        assert_eq!(d.bot, Some(1));
        assert!(d.read_only());
        let text = d.instructions(&w, 0)?;
        assert_eq!(text.matches("技能 meeting-notes").count(), 1);
        assert_eq!(text.matches("技能 source-review").count(), 1);
        assert!(text.contains("计划模式") && text.contains(&w.bots[1].instructions));
        assert!(Directives::parse(&w, "@会议助手 @研究助手 未知").is_err());
        w.skills[0].enabled = false;
        assert!(Directives::parse(&w, "$meeting-notes 内容").is_err());
        w.bots[2].name = "Project Team".to_owned();
        assert_eq!(
            Directives::parse(&w, "@\"Project Team\" 比较")?.bot,
            Some(2)
        );
        Ok(())
    }
    #[test]
    fn paths_email_and_code_are_not_directives() -> Result<()> {
        let w = Workspace::default();
        let text =
            "hello@会议助手 /plan/roadmap $12 `foo @研究助手`\n```\n$source-review /plan\n```";
        let d = Directives::parse(&w, text)?;
        assert!(d.bot.is_none() && d.skills.is_empty() && d.mode.is_none());
        assert_eq!(d.prompt, text);
        Ok(())
    }
}
