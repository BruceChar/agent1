//! Program discovery and supervision for local CLI engines.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub enum Update {
    Text(String),
    Activity(String),
}
pub fn executable(custom: &str, name: &str) -> Result<PathBuf> {
    if !custom.is_empty() {
        let path = PathBuf::from(custom);
        ensure!(
            path.is_absolute() && path.is_file(),
            "请填写可执行文件的绝对路径"
        );
        #[cfg(windows)]
        ensure!(
            path.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("exe")),
            "请使用原生 .exe 程序"
        );
        return Ok(path);
    }
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let mut paths =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>();
    #[cfg(target_os = "macos")]
    {
        paths.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/Applications/Codex.app/Contents/Resources",
            ]
            .map(PathBuf::from),
        );
        if let Some(home) = std::env::var_os("HOME") {
            paths.push(PathBuf::from(home).join(".local/bin"));
        }
    }
    #[cfg(windows)]
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(dir).join("Microsoft/WindowsApps"));
    }
    paths
        .iter()
        .filter(|d| d.is_absolute())
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
        .or_else(|| packaged_program(name))
        .with_context(|| format!("找不到 {file}，请在引擎设置中填写完整路径"))
}

#[cfg(windows)]
fn packaged_program(name: &str) -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    if name != "codex" {
        return None;
    }
    let shell = PathBuf::from(std::env::var_os("SystemRoot")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let answer=Command::new(shell).creation_flags(0x08000000)
        .args(["-NoProfile","-NonInteractive","-Command",
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; (Get-AppxPackage -Name OpenAI.Codex).InstallLocation"])
        .output().ok()?;
    let path = PathBuf::from(
        std::str::from_utf8(&answer.stdout)
            .ok()?
            .trim()
            .trim_start_matches('\u{feff}'),
    )
    .join("app/resources/codex.exe");
    (path.is_absolute() && path.is_file()).then_some(path)
}
#[cfg(not(windows))]
fn packaged_program(_: &str) -> Option<PathBuf> {
    None
}

pub fn command(program: &Path, root: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}
pub struct Guard {
    done: mpsc::Sender<()>,
    join: Option<std::thread::JoinHandle<Option<std::process::ExitStatus>>>,
}
impl Guard {
    pub fn wait(mut self) -> Result<()> {
        let status = self
            .join
            .take()
            .unwrap()
            .join()
            .ok()
            .flatten()
            .context("运行已中止")?;
        ensure!(status.success(), "引擎退出异常 · {status}");
        Ok(())
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.done.send(());
        if let Some(worker) = self.join.take() {
            let _ = worker.join();
        }
    }
}
pub fn watch(mut process: Child, cancel: Arc<AtomicBool>) -> Guard {
    let (done, rx) = mpsc::channel();
    let join = std::thread::spawn(move || {
        let start = Instant::now();
        while !cancel.load(Ordering::Relaxed)
            && start.elapsed() < Duration::from_secs(1800)
            && matches!(
                rx.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            )
        {
            if let Ok(Some(status)) = process.try_wait() {
                return Some(status);
            }
        }
        let _ = process.kill();
        let _ = process.wait();
        None
    });
    Guard {
        done,
        join: Some(join),
    }
}
pub fn prompt(messages: &[Value]) -> String {
    let n = messages.len();
    let last = messages
        .last()
        .and_then(|m| m["content"].as_str())
        .unwrap_or("");
    if n <= 2 {
        return last.to_owned();
    }
    format!(
        "以下是历史对话，仅供参考。\n{}\n\n当前用户请求\n{last}",
        json!(&messages[1..n - 1])
    )
}
