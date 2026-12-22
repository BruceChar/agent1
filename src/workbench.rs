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

use crate::store::{Store, id};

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

    pub fn submit(self: &Arc<Self>, sid: String, text: String) -> Result<()> {
        ensure!(
            !text.trim().is_empty() && text.len() <= 128 * 1024,
            "请输入有效任务（最多 128 KiB）"
        );
        let (tx, mut rx) = mpsc::channel(16);
        let mut inner = self.inner.lock().unwrap();
        ensure!(!inner.running.contains_key(&sid), "会话正在执行");
        let (adapter, opts) = inner.store.session(&sid)?;
        let adapter = self.adapter(&adapter)?;
        inner.store.begin(&sid, &text)?;
        inner.running.insert(sid.clone(), tx);
        let mut session = inner.idle.remove(&sid);
        self.notify();
        drop(inner);

        let host = self.clone();
        tokio::spawn(async move {
            let result = host
                .run(&sid, text, adapter, opts, &mut session, &mut rx)
                .await;
            let mut inner = host.inner.lock().unwrap();
            if let Err(e) = inner.store.finish(&sid, &result) {
                eprintln!("保存回合失败 {e}");
            }
            inner.running.remove(&sid);
            if result.is_ok()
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
        text: String,
        adapter: Arc<dyn Adapter>,
        opts: OpenSession,
        session: &mut Option<Box<dyn AgentSession>>,
        rx: &mut mpsc::Receiver<Control>,
    ) -> Result<Outcome> {
        if session.is_none() {
            let agent = tokio::select! {
                _ = rx.recv() => return Ok(Outcome::Cancelled),
                open = timeout(Duration::from_secs(45),adapter.open(opts)) => open.context("Agent 初始化超时")??,
            };
            self.inner
                .lock()
                .unwrap()
                .store
                .remote(sid, agent.remote_id())?;
            *session = Some(agent);
        }
        let turn = id();
        session
            .as_mut()
            .unwrap()
            .prompt(text, rx, &|event| {
                self.inner.lock().unwrap().store.event(sid, &turn, event)?;
                self.notify();
                Ok(())
            })
            .await
    }
}
