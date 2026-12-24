//! Protocol-neutral boundary between the workbench and local coding agents.
mod acp;
mod app_server;
mod codex;
mod rpc;

use std::path::PathBuf;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

pub use acp::Acp;
pub use codex::{Codex, ModelCatalog, ModelOption, TerminalControl};

#[derive(Clone, Serialize)]
pub struct Descriptor {
    pub id: &'static str,
    pub name: &'static str,
    pub model_selection: bool,
    pub access: &'static str,
}

pub struct OpenSession {
    pub cwd: PathBuf,
    pub resume: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Control {
    Cancel,
    Decide { request: String, allow: bool },
}

#[derive(Debug, PartialEq)]
pub enum Event {
    /// Append a token, or replace the partial message with a final snapshot.
    Text {
        item: String,
        text: String,
        replace: bool,
    },
    Activity {
        item: String,
        title: String,
        detail: String,
        status: String,
    },
    /// Append output to one tool or plan without replaying its entire history.
    ActivityDelta { item: String, detail: String },
    /// A server withdrew a pending request before the user answered.
    PermissionResolved { request: String },
    Permission {
        request: String,
        title: String,
        detail: String,
        can_allow: bool,
    },
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Completed,
    Cancelled,
}

pub type Emit<'a> = &'a (dyn Fn(Event) -> Result<()> + Sync);

#[async_trait]
pub trait Adapter: Send + Sync {
    fn descriptor(&self) -> Descriptor;
    async fn open(&self, options: OpenSession) -> Result<Box<dyn AgentSession>>;
    async fn models(
        &self,
        _cwd: &std::path::Path,
        _provider: Option<&str>,
    ) -> Result<ModelCatalog> {
        anyhow::bail!("该引擎自行管理模型")
    }
    /// A client can narrow the sandbox for unattended work. Unsupported adapters fail closed.
    async fn open_configured(
        &self,
        options: OpenSession,
        read_only: bool,
    ) -> Result<Box<dyn AgentSession>> {
        anyhow::ensure!(!read_only, "此 Agent 不支持只读执行");
        self.open(options).await
    }
}

/// A live protocol connection. The host serializes prompts for a given session.
/// Dropping a session must also close its subprocess. Errors invalidate the connection.
#[async_trait]
pub trait AgentSession: Send {
    fn remote_id(&self) -> &str;
    /// Called before each prompt, including on a reused conversation.
    fn set_inference(&mut self, _model: Option<String>, effort: Option<String>) -> Result<()> {
        anyhow::ensure!(effort.is_none(), "当前引擎不支持设置推理深度");
        Ok(())
    }
    async fn prompt_with_images(
        &mut self,
        text: String,
        images: Vec<PathBuf>,
        control: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        anyhow::ensure!(images.is_empty(), "此 Agent 不支持图片输入");
        self.prompt(text, control, emit).await
    }
    async fn prompt(
        &mut self,
        text: String,
        control: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome>;
}
