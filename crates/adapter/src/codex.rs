//! Map the local Codex app-server client to the shared workbench contracts.
mod catalog;
mod events;
pub use catalog::{ModelCatalog, ModelOption};

use crate::{
    Adapter, AgentSession, Control, Descriptor, Emit, OpenSession, Outcome,
    app_server::{Client, Thread, Update},
};
use anyhow::Result;
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

pub struct Codex(pub PathBuf);

#[async_trait]
impl Adapter for Codex {
    fn descriptor(&self) -> Descriptor {
        Descriptor {
            id: "codex",
            name: "Codex",
            model_selection: true,
            access: "工作区写入 · 按需审批",
        }
    }

    async fn open(&self, options: OpenSession) -> Result<Box<dyn AgentSession>> {
        self.open_configured(options, false).await
    }

    async fn models(&self, cwd: &Path, provider: Option<&str>) -> Result<ModelCatalog> {
        catalog::load(Client::connect(&self.0, cwd).await?, cwd, provider).await
    }

    async fn open_configured(
        &self,
        options: OpenSession,
        read_only: bool,
    ) -> Result<Box<dyn AgentSession>> {
        let server = Client::connect(&self.0, &options.cwd).await?;
        let thread = server.open(options, read_only).await?;
        Ok(Box::new(Session {
            thread,
            model: None,
            effort: None,
        }))
    }
}

struct Session {
    thread: Thread,
    model: Option<String>,
    effort: Option<String>,
}

#[async_trait]
impl AgentSession for Session {
    fn remote_id(&self) -> &str {
        self.thread.id()
    }
    fn set_inference(&mut self, model: Option<String>, effort: Option<String>) -> Result<()> {
        self.model = model;
        self.effort = effort;
        Ok(())
    }

    async fn prompt(
        &mut self,
        text: String,
        controls: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        self.prompt_with_images(text, Vec::new(), controls, emit)
            .await
    }

    async fn prompt_with_images(
        &mut self,
        text: String,
        images: Vec<PathBuf>,
        controls: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        let mut turn = self
            .thread
            .start_turn(
                text,
                images,
                self.model.as_deref(),
                self.effort.as_deref(),
                controls,
            )
            .await?;
        loop {
            match turn.next(controls, emit).await? {
                Update::Notice(event) => events::dispatch(event, emit)?,
                Update::Done(result) => return Ok(result),
            }
        }
    }
}
