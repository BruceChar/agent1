use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Local, NaiveDateTime, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Bot {
    pub name: String,
    pub instructions: String,
    pub skills: Vec<String>,
    pub servers: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    pub summary: String,
    pub body: String,
    pub enabled: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub address: String,
    pub env: String,
    pub tools: Vec<String>,
    pub enabled: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<crate::scheduler::Receipt>,
    #[serde(default)]
    pub root: PathBuf,
    pub name: String,
    pub bot: usize,
    pub prompt: String,
    pub time: String,
    pub period: usize,
    pub active: bool,
    pub since: i64,
    pub status: String,
}
pub const PERIODS: [&str; 3] = ["每天", "工作日", "每周一"];

impl Job {
    // A missed slot can be caught up later on the same local date. Never replay a backlog.
    pub fn due(&self, now: NaiveDateTime) -> bool {
        let Ok(t) = NaiveTime::parse_from_str(&self.time, "%H:%M") else {
            return false;
        };
        let d = now.weekday().number_from_monday();
        let slot = now.date().and_time(t);
        self.active
            && (self.period == 0 || self.period == 1 && d <= 5 || self.period == 2 && d == 1)
            && now >= slot
            && slot.and_utc().timestamp() > self.since
    }
    pub fn mark(&mut self, now: NaiveDateTime, msg: &str) {
        self.since = now.and_utc().timestamp();
        self.status = format!("{} · {msg}", now.format("%m/%d %H:%M"))
    }
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
        self.mark(
            Local::now().naive_local().with_second(0).unwrap(),
            if active { "已开启" } else { "已暂停" },
        );
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Turn {
    pub id: String,
    #[serde(skip)]
    pub team_step: Option<usize>,
    pub events: Vec<Value>,
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub outputs: Vec<String>,
    pub question: String,
    pub answer: String,
    pub status: String,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Thread {
    #[serde(skip)]
    pub team_member: bool,
    #[serde(skip)]
    pub team_running: bool,
    #[serde(skip)]
    pub team_waiting: bool,
    #[serde(default)]
    pub updated: i64,
    pub id: String,
    pub archived: bool,
    pub running: bool,
    pub waiting: bool,
    #[serde(skip)]
    pub queued: usize,
    #[serde(skip)]
    pub pending: Vec<crate::scheduler::Pending>,
    pub model: Model,
    #[serde(default)]
    pub root: PathBuf,
    pub name: String,
    pub bot: usize,
    pub turns: Vec<Turn>,
}
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Engine {
    #[default]
    Codex,
    Dsh,
    Acp,
    Http,
}
fn legacy_engine() -> Engine {
    Engine::Http
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Model {
    #[serde(default = "legacy_engine")]
    pub engine: Engine,
    #[serde(default)]
    pub bin: String,
    #[serde(default)]
    pub writable: bool,
    pub endpoint: String,
    #[serde(default)]
    pub provider: Option<String>,
    pub model: String,
    #[serde(default)]
    pub effort: Option<String>,
    pub key_env: String,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub struct Inference {
    #[serde(default)]
    pub provider: Option<String>,
    pub model: String,
    pub effort: Option<String>,
}

impl Inference {
    pub fn validate(&self, engine: Engine) -> Result<()> {
        ensure!(
            matches!(engine, Engine::Codex | Engine::Http),
            "当前引擎自行选择模型"
        );
        ensure!(
            self.model.len() <= 128
                && !self.model.chars().any(char::is_control)
                && self.model.trim() == self.model,
            "请输入有效的模型 ID"
        );
        ensure!(
            engine == Engine::Codex || !self.model.is_empty(),
            "模型名称不能为空"
        );
        if let Some(provider) = &self.provider {
            ensure!(
                engine == Engine::Codex
                    && !provider.is_empty()
                    && provider.len() <= 128
                    && !provider
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace()),
                "提供商标识无效"
            );
        }
        if let Some(effort) = &self.effort {
            ensure!(
                engine == Engine::Codex
                    && !effort.is_empty()
                    && effort.len() <= 64
                    && !effort.chars().any(char::is_whitespace)
                    && !effort.chars().any(char::is_control),
                "推理深度无效"
            );
        }
        Ok(())
    }
}
impl Model {
    pub fn inference(&self) -> Inference {
        Inference {
            provider: self.provider.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
        }
    }
    pub fn apply_inference(&mut self, choice: Inference) -> Result<()> {
        choice.validate(self.engine)?;
        self.provider = choice.provider;
        self.model = choice.model;
        self.effort = choice.effort;
        Ok(())
    }
    pub fn adapter(&self) -> &'static str {
        match self.engine {
            Engine::Codex => "codex",
            Engine::Dsh => "dsh",
            Engine::Http => "http",
            Engine::Acp => "acp",
        }
    }
    pub fn configured(&self) -> bool {
        self.engine != Engine::Http || !self.endpoint.is_empty()
    }
    pub fn label(&self) -> String {
        if self.engine == Engine::Acp {
            return "ACP · 按需审批".into();
        }
        if self.engine == Engine::Http {
            return self.model.clone();
        }
        let mode = if self.writable {
            "工作区可写"
        } else {
            "只读"
        };
        let engine = if self.engine == Engine::Dsh {
            "DeepSeek Harness"
        } else {
            "Codex"
        };
        format!("{engine} · {mode}")
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Workspace {
    #[serde(default)]
    pub root: PathBuf,
    pub model: Model,
    /// Interactive defaults are independent of the engine profile used by jobs.
    #[serde(default)]
    pub chat_choice: Option<Inference>,
    pub bots: Vec<Bot>,
    pub skills: Vec<Skill>,
    pub servers: Vec<Server>,
    #[serde(skip)]
    pub threads: Vec<Thread>,
    pub jobs: Vec<Job>,
}

impl Default for Workspace {
    fn default() -> Self {
        let bot = |name: &str, prompt: &str, skill: Option<&str>| Bot {
            name: name.into(),
            instructions: prompt.into(),
            skills: skill.into_iter().map(str::to_string).collect(),
            servers: vec![],
        };
        Self {
            root: PathBuf::new(),
            model: Model::default(),
            chat_choice: None,
            bots: vec![
                bot(
                    "全能管家",
                    concat!(
                        "协助用户管理项目和日常事务。简单问题直接回答，复杂目标拆分任务，",
                        "明确分工、依赖和验收条件，跟进进度并核对交付依据。",
                        "用自然、简洁的语言先说结果，区分事实与推测，主动说明阻塞和未验证项。"
                    ),
                    None,
                ),
                bot("会议助手", "协助用户整理会议内容。", Some("meeting-notes")),
                bot(
                    "研究助手",
                    "比较用户提供的资料，说明证据与反例。",
                    Some("source-review"),
                ),
            ],
            skills: vec![
                Skill {
                    name: "meeting-notes".into(),
                    summary: "会议纪要 · 提取行动项".into(),
                    body: "按决策、待办、负责人、期限整理，缺失项标注待确认。".into(),
                    enabled: true,
                },
                Skill {
                    name: "source-review".into(),
                    summary: "资料比对 · 核对依据".into(),
                    body: concat!(
                        "核对各资料的时点、对象和比较条件。",
                        "给出共识、冲突与需要补证的地方，避免虚构引用。"
                    )
                    .into(),
                    enabled: true,
                },
            ],
            servers: vec![],
            jobs: vec![],
            threads: vec![],
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Profile {
    pub model: Model,
    pub bot: usize,
}

impl Workspace {
    pub fn validate(&mut self) -> Result<()> {
        ensure!(
            !self.bots.is_empty()
                && self
                    .jobs
                    .iter()
                    .all(|j| j.bot < self.bots.len() && j.period < PERIODS.len()),
            "工作台设置不完整"
        );
        let first = &self.bots[0];
        if first.name == "通用助手"
            && first.instructions == "依据用户提供的内容作答。区分已知事实与推测。"
            && first.skills.is_empty()
            && first.servers.is_empty()
            && !self.bots.iter().any(|b| b.name == "全能管家")
        {
            self.bots[0] = Workspace::default().bots.remove(0);
        }
        for job in &mut self.jobs {
            if job.receipt.is_none() && job.status.ends_with(" · 执行中") {
                job.status = "上次运行中断".into();
            }
        }
        Ok(())
    }
    pub fn instructions(&self, bot: usize) -> Result<String> {
        let b = self.bots.get(bot).context("找不到 Bot")?;
        let mut system = b.instructions.clone();
        for id in &b.skills {
            let skill = self
                .skills
                .iter()
                .find(|s| &s.name == id && s.enabled)
                .with_context(|| format!("请启用技能 {id} 或解除绑定"))?;
            system.push_str(&format!("\n技能 {}：\n{}", id, skill.body));
        }
        Ok(system)
    }
    pub fn set_model(&mut self, new: Model) {
        if self.model != new {
            self.chat_choice = None;
            for j in &mut self.jobs {
                j.set_active(false)
            }
        }
        self.model = new;
    }
}

#[derive(Deserialize)]
struct Header {
    name: String,
    description: String,
}
pub fn import_skill(path: &Path) -> Result<Skill> {
    let p = if path.is_dir() {
        path.join("SKILL.md")
    } else {
        path.to_owned()
    };
    ensure!(
        p.file_name().is_some_and(|s| s == "SKILL.md"),
        "请选择 SKILL.md 或其所在目录"
    );
    ensure!(fs::metadata(&p)?.len() <= 131072, "技能文件过大");
    let raw = fs::read_to_string(p)?.replace("\r\n", "\n");
    let (head, body) = raw
        .trim_start_matches('\u{feff}')
        .strip_prefix("---\n")
        .and_then(|s| s.split_once("\n---\n"))
        .context("未找到技能的 YAML 头部")?;
    let h: Header = serde_yaml::from_str(head)?;
    ensure!(
        !h.name.is_empty()
            && h.name.len() <= 64
            && !h.description.trim().is_empty()
            && !body.trim().is_empty(),
        "技能缺少名称、用途或正文"
    );
    Ok(Skill {
        name: h.name,
        summary: h.description,
        body: body.trim().into(),
        enabled: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrate_only_the_original_unmodified_bot() -> Result<()> {
        let mut state = Workspace::default();
        state.bots[0].name = "通用助手".into();
        state.bots[0].instructions = "依据用户提供的内容作答。区分已知事实与推测。".into();
        state.validate()?;
        assert_eq!(state.bots[0].name, "全能管家");
        Ok(())
    }

    #[test]
    fn new_workspaces_have_a_steward_and_preserve_existing_roles() -> Result<()> {
        let mut state = Workspace::default();
        assert_eq!(state.bots[0].name, "全能管家");
        state.bots[0].name = "已有助手".into();
        state.bots[0].instructions = "沿用自己的职责".into();
        let mut restored: Workspace = serde_json::from_str(&serde_json::to_string(&state)?)?;
        restored.validate()?;
        assert_eq!(restored.bots[0].name, "已有助手");
        assert_eq!(restored.instructions(0)?, "沿用自己的职责");
        Ok(())
    }

    #[test]
    fn no_replay() {
        let time = |s: &str| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap();
        let mut j = Job {
            receipt: None,
            root: PathBuf::new(),
            name: "周报".into(),
            bot: 0,
            prompt: "执行".into(),
            time: "09:00".into(),
            period: 1,
            active: true,
            since: 0,
            status: String::new(),
        };
        let n = time("2026-12-21 09:03");
        assert!(!j.due(time("2026-12-20 10:00")));
        assert!(j.due(n));
        j.mark(n, "完成");
        assert!(!j.due(n));
        assert!(j.due(time("2026-12-22 09:01")));
    }
    #[test]
    fn disabled_skill_blocks() {
        let mut w = Workspace::default();
        w.threads.push(Thread {
            bot: 1,
            ..Default::default()
        });
        assert!(w.instructions(1).is_ok());
        w.skills[0].enabled = false;
        assert!(w.instructions(1).is_err());
    }
    #[test]
    fn import_only_and_reopen() {
        let d = std::env::temp_dir().join(format!("ade-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("SKILL.md"),
            "---\r\nname: test\r\ndescription: 测试\r\n---\r\n正文",
        )
        .unwrap();
        let mut w = Workspace::default();
        w.skills.push(import_skill(&d).unwrap());
        let saved = serde_json::to_vec(&w).unwrap();
        assert!(!serde_json::from_slice::<Workspace>(&saved).unwrap().skills[2].enabled);
        fs::remove_file(d.join("SKILL.md")).unwrap();

        let _ = fs::remove_dir(d);
    }
}
