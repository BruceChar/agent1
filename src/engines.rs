//! Short-lived adapters reconstruct history from SQLite for each turn.
use crate::{
    agent::Update,
    domain::{Engine, Model},
    dsh,
    store::id,
    wire,
};
use agent_adapter::{
    Adapter, AgentSession, Control, Descriptor, Emit, Event, OpenSession, Outcome,
};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::mpsc;

pub struct Extra {
    pub model: Model,
    pub history: Vec<Value>,
}
struct Session {
    id: String,
    model: Model,
    root: PathBuf,
    history: Vec<Value>,
}
#[async_trait]
impl Adapter for Extra {
    fn descriptor(&self) -> Descriptor {
        Descriptor {
            id: self.model.adapter(),
            name: if self.model.engine == Engine::Dsh {
                "DeepSeek Harness"
            } else {
                "Chat Completions"
            },
            model_selection: false,
            access: "configured",
        }
    }
    async fn open(&self, opts: OpenSession) -> Result<Box<dyn AgentSession>> {
        Ok(Box::new(Session {
            id: opts.resume.unwrap_or_else(id),
            model: self.model.clone(),
            root: opts.cwd,
            history: self.history.clone(),
        }))
    }
    async fn open_configured(
        &self,
        opts: OpenSession,
        read_only: bool,
    ) -> Result<Box<dyn AgentSession>> {
        anyhow::ensure!(
            !read_only || !self.model.writable,
            "只读任务不能使用可写配置"
        );
        self.open(opts).await
    }
}
struct Stop(Arc<AtomicBool>);
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
#[async_trait]
impl AgentSession for Session {
    fn remote_id(&self) -> &str {
        &self.id
    }
    async fn prompt(
        &mut self,
        text: String,
        control: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        let mut messages = std::mem::take(&mut self.history);
        messages.push(json!({"role":"user","content":text}));
        let model = self.model.clone();
        let root = self.root.clone();
        let stop = Stop(Arc::default());
        let cancel = stop.0.clone();
        let (tx, mut rx) = mpsc::channel(32);
        let task = tokio::task::spawn_blocking(move || {
            let send = |update| {
                let _ = tx.blocking_send(update);
            };
            if model.engine == Engine::Dsh {
                dsh::run(&model, &root, messages, cancel, send)
            } else {
                wire::chat(
                    &model.endpoint,
                    &model.model,
                    &model.key_env,
                    messages,
                    &cancel,
                    |s| send(Update::Text(s)),
                )
            }
        });
        loop {
            tokio::select! {
                cmd=control.recv()=>if !matches!(cmd,Some(Control::Decide{..})){
                    return Ok(Outcome::Cancelled)
                },
                update=rx.recv()=>match update {
                    Some(Update::Text(text))=>emit(Event::Text{item:"answer".into(),text,replace:false})?,
                    Some(Update::Activity(title))=>emit(Event::Activity{item:"dsh".into(),title,detail:String::new(),status:String::new()})?,
                    None=>break
                }
            }
        }
        task.await??;
        Ok(Outcome::Completed)
    }
}
