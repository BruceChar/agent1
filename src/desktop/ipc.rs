//! The runtime owns the database and all live sessions. A window owns only its pipes.
use super::{Workbench, remote};
use anyhow::{Context, Result, bail, ensure};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const MAX_FRAME: u64 = 64 * 1024 * 1024;
type Answer = Result<Value, String>;
type Pending = Arc<Mutex<HashMap<u64, mpsc::Sender<Answer>>>>;
type Request = (u64, String, Value);
type Reply = (u64, Answer);

#[derive(Clone)]
pub(super) struct Client {
    next: Arc<AtomicU64>,
    pending: Pending,
    disconnected: Arc<AtomicBool>,
    activate: Arc<AtomicBool>,
}

impl Client {
    fn new() -> Self {
        let client = Self {
            next: Arc::new(AtomicU64::new(1)),
            pending: Default::default(),
            disconnected: Default::default(),
            activate: Default::default(),
        };
        let reader = client.clone();
        std::thread::spawn(move || {
            let mut input = std::io::stdin().lock();
            loop {
                let mut line = Vec::new();
                if !matches!(
                    input.by_ref().take(MAX_FRAME).read_until(b'\n', &mut line),
                    Ok(1..)
                ) || line.last() != Some(&b'\n')
                {
                    break;
                }
                let Ok((id, answer)) = serde_json::from_slice::<Reply>(&line) else {
                    break;
                };
                if id == 0 {
                    reader.activate.store(true, Ordering::Release);
                } else if let Some(sender) = reader.pending.lock().unwrap().remove(&id) {
                    let _ = sender.send(answer);
                }
            }
            reader.disconnected.store(true, Ordering::Release);
            reader.pending.lock().unwrap().clear();
        });
        client
    }

    pub(super) fn check(&self) -> Result<bool> {
        ensure!(
            !self.disconnected.load(Ordering::Acquire),
            "后台连接已断开，请重新打开工作台并核对上次任务"
        );
        Ok(self.activate.swap(false, Ordering::AcqRel))
    }

    pub(super) fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        args: impl Serialize,
    ) -> Result<T> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut bytes = serde_json::to_vec(&(id, method, args))?;
        ensure!(bytes.len() < MAX_FRAME as usize, "请求内容过大");
        bytes.push(b'\n');
        let (tx, rx) = mpsc::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            ensure!(!self.disconnected.load(Ordering::Acquire), "后台连接已断开");
            pending.insert(id, tx);
        }
        let result = (|| {
            let mut out = std::io::stdout().lock();
            out.write_all(&bytes)?;
            out.flush()?;
            drop(out);
            let reply = rx
                .recv_timeout(Duration::from_secs(90))
                .context("后台未响应，操作结果未知，请核对任务记录")?;
            Ok(serde_json::from_value(reply.map_err(anyhow::Error::msg)?)?)
        })();
        self.pending.lock().unwrap().remove(&id);
        result
    }

    pub(super) async fn call_async<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        args: impl Serialize,
    ) -> Result<T> {
        let args = serde_json::to_value(args)?;
        let client = self.clone();
        tokio::task::spawn_blocking(move || client.call(method, args)).await?
    }
}

pub(crate) fn attach() -> Result<()> {
    let client = Client::new();
    let (dir, project, smoke, resume, terminal) = client.call("attach", ())?;
    super::window(
        Arc::new(remote::Remote(client)),
        dir,
        project,
        smoke,
        resume,
        terminal,
    )
}

const WAKE: &str = "window.request";
const READY: &str = "window.ready";

// A second launch can request focus only. It cannot send paths, instructions or controls.
pub(crate) fn wake(dir: &Path) -> Result<bool> {
    let request = dir.join(WAKE);
    if !dir.join(READY).is_file() {
        return Ok(false);
    }
    match fs::File::create_new(&request) {
        Ok(_) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let start = Instant::now();
    while request.try_exists()? && start.elapsed() < Duration::from_secs(20) {
        if !dir.join(READY).try_exists()? {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Ok(!request.try_exists()?)
}

pub(super) fn acknowledge(dir: &Path) -> Result<()> {
    match fs::remove_file(dir.join(WAKE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

struct Runtime {
    host: Arc<Workbench>,
    terminals: super::pty::Sessions,
    codex: PathBuf,
    dir: PathBuf,
    project: String,
    smoke: bool,
    selected: Option<String>,
}

pub(crate) async fn serve(
    host: Arc<Workbench>,
    dir: PathBuf,
    project: String,
    smoke: bool,
    codex: PathBuf,
) -> Result<()> {
    let resume = dir.join("window.session");
    let selected = if smoke {
        None
    } else {
        fs::read_to_string(&resume)
            .ok()
            .filter(|s| s.len() <= 80)
            .and_then(|id| {
                host.threads(None)
                    .ok()?
                    .into_iter()
                    .find(|t| {
                        t.id == id
                            && !t.archived
                            && !t.team_member
                            && host.project_path(&project).ok().as_ref() == Some(&t.root)
                    })
                    .map(|t| t.id)
            })
    };
    let mut runtime = Runtime {
        host,
        dir,
        project,
        smoke,
        selected,
        codex,
        terminals: Default::default(),
    };
    let ready = runtime.dir.join(READY);
    if !smoke {
        if runtime.dir.join(WAKE).is_file() {
            acknowledge(&runtime.dir)?;
        }
        if !ready.try_exists()? {
            fs::File::create_new(&ready)?;
        }
    }
    let result = runtime.run(&resume).await;
    if !smoke {
        fs::remove_file(&ready)?;
    }
    result
}

impl Runtime {
    fn save_selection(&self, resume: &Path) -> Result<()> {
        if let Some(sid) = self.selected.as_deref() {
            let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
            tmp.write_all(sid.as_bytes())?;
            tmp.persist(resume)?;
        } else if resume.is_file() {
            fs::remove_file(resume)?;
        }
        Ok(())
    }

    async fn run(&mut self, resume: &Path) -> Result<()> {
        loop {
            let result = self.window().await;
            if self.smoke {
                return result;
            }
            if let Err(err) = self.save_selection(resume) {
                eprintln!("保存窗口位置失败 · {err}");
            }
            // Keep the owner alive even if the renderer was terminated unexpectedly.
            while !self.dir.join(WAKE).is_file() {
                if !self.terminals.alive() && !self.host.has_active_requests() {
                    return result;
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            if let Err(e) = result {
                eprintln!("上次窗口异常退出 · {e}");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }

    async fn window(&mut self) -> Result<()> {
        let mut child = tokio::process::Command::new(std::env::current_exe()?)
            .arg("--native-window")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = BufReader::new(child.stdout.take().context("窗口输出不可用")?);
        let mut output = child.stdin.take().context("窗口输入不可用")?;
        let (out, mut replies) = tokio::sync::mpsc::channel::<Reply>(32);
        let writer = tokio::spawn(async move {
            while let Some(reply) = replies.recv().await {
                let mut bytes = serde_json::to_vec(&reply)?;
                if bytes.len() >= MAX_FRAME as usize {
                    bytes = serde_json::to_vec(&(reply.0, Answer::Err("会话数据过大".into())))?;
                }
                bytes.push(b'\n');
                if output.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            Ok::<_, anyhow::Error>(())
        });
        let mut calls = tokio::task::JoinSet::new();
        let mut timer = tokio::time::interval(Duration::from_millis(150));
        let mut line = Vec::new();
        let mut attached = false;
        loop {
            let mut frame = (&mut input).take(MAX_FRAME - line.len() as u64);
            tokio::select! {
                n = frame.read_until(b'\n', &mut line) => {
                    if n? == 0 { break }
                    ensure!(line.last() == Some(&b'\n'), "窗口请求过长");
                    let parsed = serde_json::from_slice::<Request>(&line);
                    line.clear();
                    // Native libraries may also write diagnostics to stdout.
                    let Ok((id, method, args)) = parsed else { continue };
                    if method == "attach" {
                        attached = true;
                        let terminal = self.selected.as_deref().is_some_and(|sid| self.terminals.has(sid));
                        let state = (&self.dir, &self.project, self.smoke, &self.selected, terminal);
                        out.send((id, Ok(serde_json::to_value(state)?))).await?;
                        continue;
                    }
                    if method == "threads" && let Some(sid) = args.get(0) {
                        self.selected = sid.as_str().map(str::to_owned);
                    }
                    let host = self.host.clone();
                    let tx = out.clone();
                    let terminals = self.terminals.clone();
                    let dir = self.dir.clone();
                    let codex = self.codex.clone();
                    calls.spawn(async move {
                        let answer = if method.starts_with("pty.") {
                            terminals.dispatch(&host, &dir, &codex, &method, args).await
                        } else {
                            remote::dispatch(&host, &method, args, &dir).await
                        }.map_err(|e| format!("{e:#}"));
                        let _ = tx.send((id, answer)).await;
                    });
                }
                Some(done) = calls.join_next() => { done?; }
                _ = timer.tick() => {
                    if !self.smoke && self.dir.join(WAKE).is_file() {
                        let _ = out.send((0, Ok(Value::Null))).await;
                    }
                }
            }
        }
        drop(out);
        while let Some(done) = calls.join_next().await {
            done?;
        }
        writer.await??;
        let status = child.wait().await?;
        if !attached || !status.success() {
            bail!("原生窗口已退出 · {status}")
        }
        Ok(())
    }
}
