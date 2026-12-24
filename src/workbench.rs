use std::{
    collections::{HashMap, HashSet},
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

mod dispatch;
mod review;
mod runs;
mod teams;

struct Active {
    key: String,
    control: mpsc::Sender<Control>,
}

struct Input {
    request_id: String,
    text: String,
    model: Option<String>,
    effort: Option<String>,
    images: Vec<std::path::PathBuf>,
    read_only: bool,
}

pub struct Workbench {
    reviews: tokio::sync::Mutex<review::Cache>,
    adapters: Vec<Arc<dyn Adapter>>,
    inner: Mutex<Inner>,
    revision: watch::Sender<u64>,
}

struct Inner {
    store: Store,
    running: HashMap<String, Active>,
    pending_gates: HashSet<String>,
    idle: HashMap<String, Box<dyn AgentSession>>,
}

impl Workbench {
    pub fn new(store: Store, adapters: Vec<Arc<dyn Adapter>>) -> Arc<Self> {
        Arc::new(Self {
            reviews: Default::default(),
            adapters,
            inner: Mutex::new(Inner {
                store,
                running: HashMap::new(),
                pending_gates: HashSet::new(),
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

    pub async fn create_worktree(
        &self,
        root: &std::path::Path,
        data: &std::path::Path,
        branch: &str,
    ) -> Result<(String, std::path::PathBuf)> {
        let target = data.join("worktrees").join(id());
        crate::git::worktree(root, &target, branch.trim()).await?;
        let pid = self.add_project(&target)?;
        Ok((pid, target))
    }

    pub fn projects(&self) -> Result<Vec<std::path::PathBuf>> {
        self.inner.lock().unwrap().store.projects()
    }

    pub fn project_path(&self, project: &str) -> Result<std::path::PathBuf> {
        self.inner.lock().unwrap().store.path(project)
    }

    pub fn create(&self, project: &str, adapter: &str, model: Option<&str>) -> Result<String> {
        self.launch(project, adapter, model, None)
    }
    pub fn launch(
        &self,
        project: &str,
        adapter: &str,
        model: Option<&str>,
        session_id: Option<String>,
    ) -> Result<String> {
        let desc = self.adapter(adapter)?.descriptor();
        ensure!(
            model.is_none_or(|m| desc.model_selection && m.len() <= 128),
            "该 Agent 不支持此模型设置"
        );
        let id = self.inner.lock().unwrap().store.launch(
            project,
            adapter,
            model,
            session_id.unwrap_or_else(id),
        )?;
        self.notify();
        Ok(id)
    }

    pub fn archive(&self, sid: &str, archived: bool) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        inner.store.check_team_idle(sid)?;
        ensure!(!inner.running.contains_key(sid), "请先停止会话");
        ensure!(!inner.store.has_queue(sid)?, "请先处理排队任务");
        inner.store.archive(sid, archived)?;
        inner.idle.remove(sid);
        self.notify();
        Ok(())
    }

    pub fn control(&self, sid: &str, cmd: Control) -> Result<()> {
        self.control_request(sid, None, cmd)
    }
    pub fn control_request(&self, sid: &str, key: Option<&str>, cmd: Control) -> Result<()> {
        let inner = self.inner.lock().unwrap();
        let sender = inner.running.get(sid).context("本轮已结束")?;
        ensure!(
            key.is_none_or(|id| id == sender.key),
            "当前任务已变更，请刷新"
        );
        let permit = sender
            .control
            .try_reserve()
            .context("Agent 控制通道暂不可用")?;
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
    /// Tool approvals suspend a turn. A task gate can precede the first turn entirely.
    pub fn has_active_requests(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        !inner.running.is_empty() || !inner.pending_gates.is_empty()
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
        inner.store.check_team_idle(sid)?;
        ensure!(
            !inner.running.contains_key(sid) && !inner.store.has_queue(sid)?,
            "请在队列结束后调整模型或推理深度"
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
        let turn = input.request_id;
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
