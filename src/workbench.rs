use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_adapter::{Adapter, AgentSession, Control, OpenSession, Outcome};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};

use crate::{
    agent,
    domain::{Engine, Inference, Profile, Thread, Workspace},
    engines::Extra,
    files,
    store::{Store, id},
};

struct Input {
    text: String,
    model: Option<String>,
    effort: Option<String>,
    images: Vec<std::path::PathBuf>,
    read_only: bool,
}

pub struct Workbench {
    adapters: Vec<Arc<dyn Adapter>>,
    inner: Mutex<Inner>,
    revision: watch::Sender<u64>,
}

struct Inner {
    store: Store,
    running: HashMap<String, mpsc::Sender<Control>>,
    idle: HashMap<String, Box<dyn AgentSession>>,
}

impl Workbench {
    pub fn new(store: Store, adapters: Vec<Arc<dyn Adapter>>) -> Arc<Self> {
        Arc::new(Self {
            adapters,
            inner: Mutex::new(Inner {
                store,
                running: HashMap::new(),
                idle: HashMap::new(),
            }),
            revision: watch::channel(1).0,
        })
    }

    fn adapter(&self, name: &str) -> Result<Arc<dyn Adapter>> {
        self.adapters
            .iter()
            .find(|a| a.descriptor().id == name)
            .cloned()
            .context("此 Agent 未配置，请检查启动参数")
    }

    fn notify(&self) {
        self.revision.send_modify(|n| *n += 1);
    }

    pub async fn snapshot(&self, sid: Option<&str>, since: Option<u64>) -> Result<Value> {
        let mut rx = self.revision.subscribe();
        if Some(*rx.borrow_and_update()) == since {
            if timeout(Duration::from_secs(20), rx.changed())
                .await
                .is_err()
            {
                return Ok(Value::Null);
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        let inner = self.inner.lock().unwrap();
        let mut state = inner
            .store
            .snapshot(sid, |s| inner.running.contains_key(s))?;
        state["revision"] = json!(*rx.borrow());
        let adapters: Vec<_> = self.adapters.iter().map(|a| a.descriptor()).collect();
        state["adapters"] = json!(adapters);
        Ok(state)
    }

    pub fn add_project(&self, path: &std::path::Path) -> Result<String> {
        let pid = self.inner.lock().unwrap().store.project(path)?;
        self.notify();
        Ok(pid)
    }

    pub fn projects(&self) -> Result<Vec<std::path::PathBuf>> {
        self.inner.lock().unwrap().store.projects()
    }

    pub fn project_path(&self, project: &str) -> Result<std::path::PathBuf> {
        self.inner.lock().unwrap().store.path(project)
    }

    pub fn create(&self, project: &str, adapter: &str, model: Option<&str>) -> Result<String> {
        let desc = self.adapter(adapter)?.descriptor();
        ensure!(
            model.is_none_or(|m| desc.model_selection && m.len() <= 128),
            "该 Agent 不支持此模型设置"
        );
        let id = self
            .inner
            .lock()
            .unwrap()
            .store
            .create(project, adapter, model)?;
        self.notify();
        Ok(id)
    }

    pub fn archive(&self, sid: &str, archived: bool) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        ensure!(!inner.running.contains_key(sid), "请先停止会话");
        inner.store.archive(sid, archived)?;
        inner.idle.remove(sid);
        self.notify();
        Ok(())
    }

    pub fn control(&self, sid: &str, cmd: Control) -> Result<()> {
        let inner = self.inner.lock().unwrap();
        let sender = inner.running.get(sid).context("本轮已结束")?;
        let permit = sender.try_reserve().context("Agent 控制通道暂不可用")?;
        if let Control::Decide { request, allow } = &cmd {
            inner.store.decide(sid, request, *allow)?;
        }
        permit.send(cmd);
        self.notify();
        Ok(())
    }

    pub fn revision(&self) -> u64 {
        *self.revision.borrow()
    }
    pub fn settings(&self) -> Result<Workspace> {
        self.inner.lock().unwrap().store.settings()
    }
    fn codex(&self, bin: &str) -> Result<Arc<dyn Adapter>> {
        if bin.is_empty() {
            return self.adapter("codex");
        }
        Ok(Arc::new(agent_adapter::Codex(agent::executable(
            bin, "codex",
        )?)))
    }
    pub async fn codex_models(
        &self,
        root: &std::path::Path,
        bin: &str,
        provider: Option<&str>,
    ) -> Result<agent_adapter::ModelCatalog> {
        timeout(
            Duration::from_secs(15),
            self.codex(bin)?.models(root, provider),
        )
        .await
        .context("读取模型列表超时")?
    }
    pub fn set_inference(&self, sid: &str, choice: Inference) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        ensure!(
            !inner.running.contains_key(sid),
            "请在本轮完成后调整模型或推理深度"
        );
        let previous = inner.store.profile(sid)?.and_then(|p| p.model.provider);
        let reset =
            previous != choice.provider || choice.model.is_empty() || choice.effort.is_none();
        inner.store.set_inference(sid, choice)?;
        // Discard the live session's overrides for custom models without a known effort.
        if reset {
            inner.idle.remove(sid);
        }
        self.notify();
        Ok(())
    }
    pub fn save_settings(&self, w: &Workspace) -> Result<()> {
        self.inner.lock().unwrap().store.save_settings(w)
    }
    pub fn threads(&self, sid: Option<&str>) -> Result<Vec<Thread>> {
        let inner = self.inner.lock().unwrap();
        inner
            .store
            .threads(sid, |id| inner.running.contains_key(id))
    }
    pub fn add_outputs(&self, sid: &str, item: &str, paths: &[String]) -> Result<()> {
        self.inner
            .lock()
            .unwrap()
            .store
            .add_outputs(sid, item, paths)?;
        self.notify();
        Ok(())
    }
    pub fn create_native(&self, project: &str, p: &Profile) -> Result<String> {
        if p.model.engine == Engine::Acp {
            self.adapter("acp")?;
            ensure!(p.model.writable, "请确认 ACP 的权限模式");
        }
        ensure!(
            p.model.configured() && p.model.model.len() <= 128,
            "请检查引擎及模型名称"
        );
        let mut inner = self.inner.lock().unwrap();
        inner.store.settings()?.instructions(p.bot)?;
        let sid = inner.store.create_native(project, p)?;
        self.notify();
        Ok(sid)
    }

    pub fn submit(self: &Arc<Self>, sid: String, text: String) -> Result<()> {
        self.submit_input(sid, text, vec![])
    }
    pub fn submit_input(
        self: &Arc<Self>,
        sid: String,
        text: String,
        refs: Vec<String>,
    ) -> Result<()> {
        self.submit_turn(sid, text, refs, None)
    }
    pub fn submit_composed(
        self: &Arc<Self>,
        sid: String,
        text: String,
        refs: Vec<String>,
        picked: Vec<std::path::PathBuf>,
    ) -> Result<()> {
        self.submit_turn(sid, text, refs, Some(picked))
    }
    fn submit_turn(
        self: &Arc<Self>,
        sid: String,
        text: String,
        mut refs: Vec<String>,
        picked: Option<Vec<std::path::PathBuf>>,
    ) -> Result<()> {
        ensure!(
            !text.trim().is_empty() && text.len() <= 128 * 1024,
            "请输入有效任务（最多 128 KiB）"
        );
        let (tx, mut rx) = mpsc::channel(16);
        let mut inner = self.inner.lock().unwrap();
        ensure!(!inner.running.contains_key(&sid), "会话正在执行");
        let (adapter, mut opts) = inner.store.session(&sid)?;
        let profile = inner.store.profile(&sid)?;
        opts.provider = profile.as_ref().and_then(|p| p.model.provider.clone());
        let effort = profile.as_ref().and_then(|p| p.model.effort.clone());
        let mut prefix = String::new();
        let settings = inner.store.settings()?;
        let controls = if picked.is_some() {
            crate::directives::Directives::parse(&settings, &text)?
        } else {
            Default::default()
        };
        let prompt = if picked.is_some() {
            &controls.prompt
        } else {
            &text
        };
        let picked = picked.unwrap_or_default();
        let narrow = controls.read_only() && profile.as_ref().is_none_or(|p| p.model.writable);
        let mut reusable = true;
        let mut read_only = false;
        let track = adapter != "http" && (profile.is_some() || !refs.is_empty());
        let root = opts.cwd.clone();
        let data = files::prepare_picked(&root, &refs, &picked, adapter == "codex")?;
        refs.extend(
            picked
                .iter()
                .filter_map(|f| f.file_name())
                .map(|n| format!("外部文件:{}", n.to_string_lossy())),
        );
        let adapter: Arc<dyn Adapter> = if let Some(mut p) = profile {
            ensure!(p.model.adapter() == adapter, "会话配置与引擎不匹配");
            if narrow {
                ensure!(
                    p.model.engine != Engine::Acp,
                    "ACP 无法保证只读模式，请切换到 Codex"
                );
                p.model.writable = false;
            }
            read_only = !p.model.writable;
            let instructions = controls.instructions(&settings, p.bot)?;
            if matches!(p.model.engine, Engine::Dsh | Engine::Http) {
                reusable = false;
                let mut history = vec![json!({"role":"system","content":instructions})];
                history.extend(inner.store.history(&sid)?);
                Arc::new(Extra {
                    model: p.model,
                    history,
                })
            } else {
                prefix = format!("{instructions}\n\n用户请求\n");
                if p.model.engine == Engine::Codex {
                    self.codex(&p.model.bin)?
                } else {
                    self.adapter(&adapter)?
                }
            }
        } else {
            if controls.bot.is_some() || controls.mode.is_some() || !controls.skills.is_empty() {
                prefix = format!("{}\n\n用户请求\n", controls.instructions(&settings, 0)?);
                read_only = controls.read_only();
            }
            self.adapter(&adapter)?
        };
        let input = Input {
            model: opts.model.clone(),
            effort,
            text: format!("{prefix}{prompt}{}", data.text),
            images: data.images,
            read_only,
        };
        let item = inner.store.begin(&sid, &text, &refs)?;
        inner.running.insert(sid.clone(), tx);
        // A live writable Codex session cannot be narrowed by just changing
        // its prompt. Resume in a fresh sandbox for this single read-only turn.
        let mut session = inner.idle.remove(&sid);
        if narrow {
            session = None;
            reusable = false;
        }
        self.notify();
        drop(inner);

        let host = self.clone();
        tokio::spawn(async move {
            let before = if track {
                let dir = root.clone();
                tokio::task::spawn_blocking(move || files::snapshot(&dir))
                    .await
                    .ok()
            } else {
                None
            };
            let result = host
                .run(&sid, input, adapter, opts, &mut session, &mut rx)
                .await;
            if let Some(before) = before
                && let Ok(paths) = tokio::task::spawn_blocking(move || {
                    files::changes(&before, files::snapshot(&root))
                })
                .await
                && !paths.is_empty()
                && let Err(e) = host.add_outputs(&sid, &item, &paths)
            {
                eprintln!("记录文件变更失败 {e}");
            }
            let mut inner = host.inner.lock().unwrap();
            if let Err(e) = inner.store.finish(&sid, &result) {
                eprintln!("保存回合失败 {e}");
            }
            inner.running.remove(&sid);
            if reusable
                && result.is_ok()
                && let Some(conn) = session
            {
                inner.idle.insert(sid, conn);
            }
            host.notify();
        });
        Ok(())
    }

    async fn run(
        &self,
        sid: &str,
        input: Input,
        adapter: Arc<dyn Adapter>,
        opts: OpenSession,
        session: &mut Option<Box<dyn AgentSession>>,
        rx: &mut mpsc::Receiver<Control>,
    ) -> Result<Outcome> {
        if session.is_none() {
            let agent = tokio::select! {
                _ = rx.recv() => return Ok(Outcome::Cancelled),
                open = timeout(Duration::from_secs(45),adapter.open_configured(opts,input.read_only)) => open.context("Agent 初始化超时")??,
            };
            self.inner
                .lock()
                .unwrap()
                .store
                .remote(sid, agent.remote_id())?;
            *session = Some(agent);
        }
        let turn = id();
        let session = session.as_mut().unwrap();
        session.set_inference(input.model, input.effort)?;
        session
            .prompt_with_images(input.text, input.images, rx, &|event| {
                self.inner.lock().unwrap().store.event(sid, &turn, event)?;
                self.notify();
                Ok(())
            })
            .await
    }
}
