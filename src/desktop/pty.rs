//! Human-operated, memory-only terminals. No terminal traffic enters the chat store.
use agent_adapter::{Codex, TerminalControl};
use agent_one::{team::Stage, workbench::Workbench};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

const TAIL: usize = 64 * 1024;

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub text: String,
    pub exit: Option<String>,
    pub revision: u64,
}

#[derive(Clone, Default)]
pub(super) struct Sessions(Arc<Mutex<HashMap<String, Terminal>>>);

impl Sessions {
    #[cfg(not(test))]
    pub(super) fn has(&self, sid: &str) -> bool {
        self.0.lock().unwrap().contains_key(sid)
    }
    pub(super) fn alive(&self) -> bool {
        self.0.lock().unwrap().values().any(Terminal::alive)
    }

    pub(super) async fn dispatch(
        &self,
        host: &Arc<Workbench>,
        dir: &Path,
        codex: &Path,
        method: &str,
        args: Value,
    ) -> Result<Value> {
        let (sid, input): (String, String) = serde_json::from_value(args)?;
        ensure!(
            method == "pty.write" || input.is_empty(),
            "只有发送命令时可提供输入"
        );
        let target = match method {
            "pty.open" | "pty.write" => Some(authorized(host, dir, &sid).await?),
            "pty.read" | "pty.stop" => None,
            _ => bail!("未知终端操作"),
        };
        let mut sessions = self.0.lock().unwrap();
        if let Some((path, bin)) = target {
            if let Some(active) = sessions.get(&sid).filter(|t| t.alive()) {
                ensure!(active.path == path, "工作树授权已变化，请先停止旧终端");
                if method == "pty.write" {
                    active.write(&input)?;
                }
            } else {
                ensure!(method == "pty.open", "请先打开该成员的工作树终端");
                let program = selected_codex(&bin, codex)?;
                if sessions.len() >= 16 {
                    sessions.retain(|_, t| t.alive());
                    ensure!(sessions.len() < 16, "终端数量达到上限，请先停止空闲终端");
                }
                sessions.insert(sid.clone(), Terminal::start(&program, path));
            }
        }
        let terminal = sessions
            .get_mut(&sid)
            .context("请先打开该成员的工作树终端")?;
        if method == "pty.stop" {
            terminal.stop();
        }
        Ok(serde_json::to_value(
            &terminal.console.lock().unwrap().snapshot,
        )?)
    }
}

struct Terminal {
    path: PathBuf,
    controls: Option<mpsc::Sender<TerminalControl>>,
    console: Arc<Mutex<Console>>,
}

impl Terminal {
    fn start(codex: &Path, path: PathBuf) -> Self {
        let console = Arc::new(Mutex::new(Console::default()));
        let (controls, mut receiver) = mpsc::channel(2);
        let (output, mut chunks) = mpsc::channel(8);
        let sink = console.clone();
        let service = Codex(codex.to_owned());
        let cwd = path.clone();
        tokio::spawn(async move {
            let (result, ()) = tokio::join!(
                service.terminal(&cwd, 100, 28, &mut receiver, output),
                async {
                    while let Some(chunk) = chunks.recv().await {
                        sink.lock().unwrap().feed(&chunk);
                    }
                }
            );
            sink.lock().unwrap().finish(result);
        });
        Self {
            path,
            controls: Some(controls),
            console,
        }
    }

    fn alive(&self) -> bool {
        self.console.lock().unwrap().snapshot.exit.is_none()
    }

    fn write(&self, input: &str) -> Result<()> {
        let bytes = command(input)?;
        let tx = self.controls.as_ref().context("终端正在停止")?;
        // Reserve the second slot for Stop, even if the shell has not acknowledged a command.
        ensure!(tx.capacity() > 1, "请等待上一条命令送达");
        tx.try_send(TerminalControl::Write(bytes))
            .map_err(|_| anyhow::anyhow!("终端已退出"))?;
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(tx) = self.controls.take() {
            // A closed receiver has already exited. Dropping the last sender also stops the PTY.
            let _ = tx.try_send(TerminalControl::Stop);
        }
    }
}

#[derive(Default)]
struct Console {
    snapshot: Snapshot,
    carry: Vec<u8>,
    escape: Escape,
}

impl Console {
    fn feed(&mut self, chunk: &[u8]) {
        let mut bytes = std::mem::take(&mut self.carry);
        bytes.extend_from_slice(chunk);
        let mut parts = bytes.utf8_chunks().peekable();
        while let Some(part) = parts.next() {
            for c in part.valid().chars() {
                self.escape.push(c, &mut self.snapshot.text);
            }
            let bad = part.invalid();
            if !bad.is_empty() {
                if parts.peek().is_none()
                    && std::str::from_utf8(bad).is_err_and(|e| e.error_len().is_none())
                {
                    self.carry.extend_from_slice(bad);
                } else {
                    self.escape
                        .push(char::REPLACEMENT_CHARACTER, &mut self.snapshot.text);
                }
            }
        }
        let text = &mut self.snapshot.text;
        if text.len() > TAIL {
            *text = text.split_off(text.ceil_char_boundary(text.len() - TAIL));
        }
        self.snapshot.revision += 1;
    }

    fn finish(&mut self, result: Result<i32>) {
        if !self.carry.is_empty() {
            self.carry.clear();
            self.feed("\u{fffd}".as_bytes());
        }
        self.snapshot.exit = Some(match result {
            Ok(code) => format!("终端已退出 · 退出码 {code}"),
            Err(e) => {
                let mut message = Self::default();
                message.feed(format!("终端出错 · {e:#}").as_bytes());
                message.snapshot.text.chars().take(500).collect()
            }
        });
        self.snapshot.revision += 1;
    }
}

// Keep VT parsing state between chunks. Metadata such as OSC titles never becomes text.
#[derive(Default)]
enum Escape {
    #[default]
    Plain,
    Start,
    Csi,
    String,
    End,
}

impl Escape {
    fn push(&mut self, ch: char, out: &mut String) {
        use Escape::*;
        *self = match (&*self, ch) {
            (String | End, '\x07' | '\u{9c}') | (End, '\\') => Plain,
            (String | End, '\x1b') => End,
            (String | End, _) => String,
            (_, '\x1b') => Start,
            (Start, '[') | (_, '\u{9b}') => Csi,
            (Start, ']' | 'P' | 'X' | '^' | '_')
            | (_, '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}') => String,
            (Start, ' '..='/') => Start,
            (Start, _) | (Csi, '@'..='~') => Plain,
            (Csi, _) => Csi,
            (Plain, c) => {
                if c == '\t' {
                    out.push_str("    ");
                } else if c == '\n' || !c.is_control() {
                    out.push(c);
                }
                Plain
            }
        }
    }
}

fn command(input: &str) -> Result<Vec<u8>> {
    ensure!(
        !input.trim().is_empty() && input.len() < 65536,
        "请输入一条小于 64 KiB 的命令"
    );
    ensure!(
        !input
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
        "终端仅支持单行命令，不能包含控制字符"
    );
    let mut bytes = input.as_bytes().to_vec();
    bytes.push(if cfg!(windows) { b'\r' } else { b'\n' });
    Ok(bytes)
}

fn selected_codex(configured: &str, default: &Path) -> Result<PathBuf> {
    if configured.is_empty() {
        Ok(default.to_owned())
    } else {
        agent_one::agent::executable(configured, "codex")
    }
}

async fn authorized(host: &Workbench, dir: &Path, sid: &str) -> Result<(PathBuf, String)> {
    let run = host.team_for(sid)?.context("仅团队成员可打开终端")?;
    let team = run.team.as_ref().context("缺少团队授权")?;
    ensure!(team.leader != sid, "主会话不能打开成员终端");
    let project = run
        .steps
        .iter()
        .zip(&team.duties)
        .rev()
        .find(|(s, d)| {
            d.stage == Stage::Work
                && d.write
                && s.worktree.is_some()
                && s.task.as_ref().is_some_and(|t| t.session == sid)
        })
        .and_then(|(s, _)| s.worktree.as_ref())
        .context("该成员没有获准写入的独立工作树")?;
    ensure!(project != &run.project, "不能在原项目打开成员终端");
    let path = host.project_path(project)?;
    let member = host
        .threads(None)?
        .into_iter()
        .find(|t| t.id == sid && t.root == path)
        .context("会话与工作树不匹配")?;
    verify_path(dir, &host.project_path(&run.project)?, &path)?;
    host.check_member_worktree(project, &path).await?;
    Ok((path, member.model.bin))
}

fn verify_path(dir: &Path, root: &Path, path: &Path) -> Result<()> {
    let spaces = dir.canonicalize()?.join("worktrees");
    ensure!(
        root.canonicalize()? == root
            && !path.starts_with(root)
            && path.parent() == Some(&spaces)
            && path.canonicalize()? == path
            && path.join(".git").symlink_metadata()?.is_file(),
        "工作树目录无效或已被替换"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_one::{domain::Profile, store::Store};
    use rusqlite::Connection;
    use serde_json::json;

    #[test]
    fn member_cli_is_validated_before_using_any_fallback() -> Result<()> {
        let default = Path::new("default-codex");
        let configured = std::env::current_exe()?;
        assert_eq!(selected_codex("", default)?, default);
        assert_eq!(
            selected_codex(configured.to_str().unwrap(), default)?,
            configured
        );
        assert!(selected_codex("invalid-relative", default).is_err());
        Ok(())
    }

    #[test]
    fn split_utf8_and_terminal_controls_never_leave_escape_sequences_or_partial_text() {
        let mut c = Console::default();
        for b in
            "甲\u{1b}[31m乙\u{1b}[0m\r\n\u{1b}]0;hidden\u{7}丙\u{1b}Pprivate\u{1b}\\丁\0".as_bytes()
        {
            c.feed(&[*b]);
        }
        assert_eq!(c.snapshot.text, "甲乙\n丙丁");
        let rev = c.snapshot.revision;
        c.feed("界".repeat(TAIL).as_bytes());
        assert!(c.snapshot.text.len() <= TAIL);
        assert!(c.snapshot.text.ends_with("界界"));
        assert!(c.snapshot.revision > rev);
    }

    #[test]
    fn only_single_human_lines_are_accepted() {
        for text in [
            "",
            "  ",
            "a\nb",
            "a\rb",
            "\x1b[6n",
            "a\u{2028}b",
            &"x".repeat(TAIL),
        ] {
            assert!(command(text).is_err());
        }
        assert_eq!(
            command("echo 工作区").unwrap(),
            if cfg!(windows) {
                "echo 工作区\r"
            } else {
                "echo 工作区\n"
            }
            .as_bytes()
        );
    }

    #[test]
    fn root_outside_and_nested_directories_are_not_approved_spaces() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = tempfile::tempdir()?;
        let data = dir.path().canonicalize()?;
        let original = root.path().canonicalize()?;
        let path = data.join("worktrees").join("allowed");
        let nested = path.join("nested");
        std::fs::create_dir_all(&nested)?;
        for folder in [&path, &nested, &original] {
            std::fs::write(folder.join(".git"), "gitdir: fixture")?;
        }
        verify_path(&data, &original, &path)?;
        assert!(verify_path(&data, &original, &nested).is_err());
        assert!(verify_path(&data, &original, &original).is_err());
        assert!(verify_path(&data, &path, &path).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn detaching_keeps_the_session_and_stop_survives_pending_input() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let host = Workbench::new(Store::new(Connection::open_in_memory()?)?, vec![]);
        let sessions = Sessions::default();
        let (tx, mut rx) = mpsc::channel(2);
        let console = Arc::new(Mutex::new(Console::default()));
        let terminal = Terminal {
            controls: Some(tx),
            console: console.clone(),
            path: dir.path().to_owned(),
        };
        terminal.write("echo ok")?;
        assert!(terminal.write("echo busy").is_err());
        sessions.0.lock().unwrap().insert("member".into(), terminal);
        let owner = sessions.clone();
        drop(sessions);
        assert!(owner.alive());
        console.lock().unwrap().feed("测试".as_bytes());
        let request = |method| {
            owner.dispatch(
                &host,
                dir.path(),
                Path::new("missing"),
                method,
                json!(["member", ""]),
            )
        };
        let snapshot = request("pty.read").await?;
        assert_eq!(snapshot["text"], "测试");
        request("pty.stop").await?;
        request("pty.stop").await?;
        assert!(matches!(rx.try_recv(), Ok(TerminalControl::Write(_))));
        assert!(matches!(rx.try_recv(), Ok(TerminalControl::Stop)));
        assert!(rx.try_recv().is_err());
        console.lock().unwrap().finish(Ok(1));
        assert!(!owner.alive());
        assert!(request("pty.read").await?["exit"].is_string());
        Ok(())
    }

    #[tokio::test]
    async fn failed_terminal_launch_reports_an_exit_without_a_fallback_shell() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let terminal = Terminal::start(&dir.path().join("missing-codex"), dir.path().to_owned());
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while terminal.alive() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await?;
        assert!(
            terminal
                .console
                .lock()
                .unwrap()
                .snapshot
                .exit
                .as_deref()
                .unwrap()
                .contains("出错")
        );
        assert!(terminal.write("echo closed").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn ordinary_sessions_cannot_launch_or_feed_a_terminal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let host = Workbench::new(Store::new(Connection::open_in_memory()?)?, vec![]);
        let project = host.add_project(dir.path())?;
        let sid = host.create_native(&project, &Profile::default())?;
        let sessions = Sessions::default();
        for (op, input) in [
            ("pty.open", ""),
            ("pty.write", "echo hello"),
            ("pty.read", ""),
            ("pty.stop", ""),
        ] {
            assert!(
                sessions
                    .dispatch(
                        &host,
                        dir.path(),
                        Path::new("missing"),
                        op,
                        json!([sid, input])
                    )
                    .await
                    .is_err()
            );
        }
        assert!(!sessions.alive());
        Ok(())
    }
}
