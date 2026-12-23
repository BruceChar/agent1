//! Client for the stable Codex App Server v2 protocol over local JSONL.
//! The CLI owns authentication, execution and thread persistence.
mod approvals;
mod turn;
pub(crate) use turn::{Notification, Update};

use std::{path::Path, time::Duration};

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{OpenSession, rpc::Rpc};

const STDIO_ARGS: [&str; 3] = ["app-server", "--listen", "stdio://"];

/// Run the official stdio service for a local client. The client owns the
/// handshake and all approvals. No workbench storage or network listener.
pub fn serve_stdio(program: &Path, cwd: &Path) -> Result<()> {
    ensure!(
        program.is_absolute() && program.is_file(),
        "请指定 Codex 可执行文件的绝对路径"
    );
    let mut command = std::process::Command::new(program);
    command.args(STDIO_ARGS).current_dir(cwd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec().into())
    }
    #[cfg(not(unix))]
    {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let status = command.status()?;
        ensure!(status.success(), "Codex App Server 已退出 ({status})");
        Ok(())
    }
}

pub(crate) struct Client {
    rpc: Rpc,
}

pub(crate) struct Thread {
    rpc: Rpc,
    id: String,
    read_only: bool,
}

#[derive(Deserialize)]
struct Opened {
    thread: ThreadId,
    sandbox: Sandbox,
}
#[derive(Deserialize)]
struct ThreadId {
    id: String,
}
#[derive(Deserialize)]
struct Sandbox {
    #[serde(rename = "type")]
    kind: String,
}

impl Client {
    pub(crate) async fn connect(program: &Path, cwd: &Path) -> Result<Self> {
        let args = STDIO_ARGS.map(str::to_owned);
        let mut rpc = Rpc::spawn(program, &args, cwd, false)?;
        let hello = rpc.call("initialize", json!({
            "clientInfo":{"name":"agent_one","title":"Agent One","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":false}
        })).await?;
        ensure!(hello.is_object(), "Codex 初始化响应无效");
        rpc.notify("initialized", json!({})).await?;
        Ok(Self { rpc })
    }

    pub(crate) async fn models(
        &mut self,
        provider: Option<&str>,
        cursor: Option<&str>,
    ) -> Result<Value> {
        let mut params = json!({"limit":100, "includeHidden":false});
        if let Some(provider) = provider {
            params["modelProvider"] = json!(provider);
        }
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        self.rpc.call("model/list", params).await
    }

    pub(crate) async fn config(&mut self, cwd: &Path) -> Result<Value> {
        self.rpc
            .call("config/read", json!({"includeLayers":false,"cwd":cwd}))
            .await
    }

    pub(crate) async fn providers(&mut self) -> Result<Value> {
        self.rpc.call("modelProvider/list", json!({})).await
    }

    pub(crate) async fn login_required(&mut self) -> bool {
        // Keep only the signed-out bit. Older CLIs may not implement account/read.
        let status = timeout(
            Duration::from_secs(2),
            self.rpc.call("account/read", json!({"refreshToken":false})),
        )
        .await;
        matches!(status, Ok(Ok(account)) if account["requiresOpenaiAuth"] == true
            && account.get("account").is_some_and(Value::is_null))
    }

    pub(crate) async fn open(mut self, options: OpenSession, read_only: bool) -> Result<Thread> {
        let mut params = if read_only {
            json!({"cwd":options.cwd,"approvalPolicy":"never","sandbox":"read-only"})
        } else {
            json!({"cwd":options.cwd,"approvalPolicy":"on-request","sandbox":"workspace-write"})
        };
        if let Some(provider) = options.provider {
            params["modelProvider"] = json!(provider);
        }
        if let Some(model) = options.model {
            params["model"] = json!(model);
        }
        let method = if let Some(thread) = &options.resume {
            params["threadId"] = json!(thread);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            "thread/start"
        };
        let response: Opened = serde_json::from_value(self.rpc.call(method, params).await?)?;
        let id = response.thread.id;
        ensure!(
            !id.trim().is_empty() && options.resume.is_none_or(|original| original == id),
            "Codex 返回的线程 ID 与请求不符"
        );
        let read_only = match response.sandbox.kind.as_str() {
            "readOnly" => true,
            "workspaceWrite" if !read_only => false,
            _ => anyhow::bail!("Codex 返回的沙箱权限超出请求范围"),
        };
        Ok(Thread {
            rpc: self.rpc,
            id,
            read_only,
        })
    }
}

impl Thread {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
}
