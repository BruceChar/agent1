//! Protocol-neutral boundary between the workbench and local coding agents.
mod acp;
mod codex;
mod rpc;

use std::path::PathBuf;

use anyhow::Result;
use async_trait::async_trait;
use serde::Serialize;
use tokio::sync::mpsc;

pub use acp::Acp;
pub use codex::Codex;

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
    pub model: Option<String>,
}

#[derive(Debug, PartialEq)]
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
}

/// A live protocol connection. The host serializes prompts for a given session.
/// Dropping a session must also close its subprocess. Errors invalidate the connection.
#[async_trait]
pub trait AgentSession: Send {
    fn remote_id(&self) -> &str;
    async fn prompt(
        &mut self,
        text: String,
        control: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome>;
}
