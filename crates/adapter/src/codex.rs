use std::path::PathBuf;

use anyhow::{Result, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::{
    Adapter, AgentSession, Control, Descriptor, Emit, Event, OpenSession, Outcome,
    rpc::{Incoming, Rpc, required},
};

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

    async fn open_configured(
        &self,
        options: OpenSession,
        read_only: bool,
    ) -> Result<Box<dyn AgentSession>> {
        let mut rpc = Rpc::spawn(
            &self.0,
            &["app-server".into(), "--stdio".into()],
            &options.cwd,
            false,
        )?;
        rpc.call("initialize", json!({"clientInfo":{"name":"agent_one","title":"Agent One","version":env!("CARGO_PKG_VERSION")}})).await?;
        rpc.notify("initialized", json!({})).await?;
        let mut params = if read_only {
            json!({"cwd":options.cwd,"approvalPolicy":"never","sandbox":"read-only"})
        } else {
            json!({"cwd":options.cwd,"approvalPolicy":"on-request","sandbox":"workspace-write"})
        };
        if let Some(model) = options.model {
            params["model"] = json!(model);
        }
        let method = if let Some(thread) = options.resume {
            params["threadId"] = json!(thread);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            "thread/start"
        };
        let r = rpc.call(method, params).await?;
        let thread = required(&r["thread"]["id"])?.to_owned();
        Ok(Box::new(Session {
            rpc,
            thread,
            read_only,
        }))
    }
}

struct Session {
    read_only: bool,
    rpc: Rpc,
    thread: String,
}

#[async_trait]
impl AgentSession for Session {
    fn remote_id(&self) -> &str {
        &self.thread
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
        let rpc = &mut self.rpc;
        let mut input = vec![json!({"type":"text","text":text})];
        for path in images {
            anyhow::ensure!(path.is_absolute() && path.is_file(), "图片已失效");
            input.push(json!({"type":"localImage","path":path}));
        }
        let start = rpc
            .request("turn/start", json!({"threadId":self.thread,"input":input}))
            .await?;
        let mut turn = None;
        let mut interrupt = false;
        loop {
            if interrupt && let Some(id) = &turn {
                rpc.request(
                    "turn/interrupt",
                    json!({"threadId":self.thread,"turnId":id}),
                )
                .await?;
                interrupt = false;
            }
            let msg = match rpc.next(controls).await? {
                Incoming::Cancel => {
                    interrupt = true;
                    continue;
                }
                Incoming::Message(msg) => msg,
            };
            let Some(method) = msg["method"].as_str() else {
                if msg["id"] == start {
                    turn = Some(required(&msg["result"]["turn"]["id"])?.to_owned());
                }
                continue;
            };
            let p = &msg["params"];
            if p.get("threadId").is_some_and(|id| id != &self.thread)
                || turn
                    .as_ref()
                    .is_some_and(|id| p.get("turnId").is_some_and(|t| t != id))
            {
                rpc.unsupported(&msg).await?;
                continue;
            }
            match method {
                "turn/started" => turn = Some(required(&p["turn"]["id"])?.to_owned()),
                "item/agentMessage/delta" => emit(Event::Text {
                    item: required(&p["itemId"])?.to_owned(),
                    text: p["delta"].as_str().unwrap_or_default().to_owned(),
                    replace: false,
                })?,
                "item/started" | "item/completed" => {
                    render_item(&p["item"], method == "item/completed", emit)?
                }
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                    if self.read_only {
                        rpc.reply(&msg["id"], json!({"decision":"decline"})).await?;
                        continue;
                    }
                    let title = if method.contains("commandExecution") {
                        "执行命令"
                    } else {
                        "修改文件"
                    };
                    let mut detail = ["command", "cwd", "grantRoot", "reason"]
                        .iter()
                        .filter_map(|k| p[k].as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(network) = p.get("networkApprovalContext").filter(|v| !v.is_null())
                    {
                        detail.push_str(&format!("\n{}", serde_json::to_string_pretty(network)?));
                    }
                    if detail.is_empty() {
                        detail = serde_json::to_string_pretty(p)?;
                    }
                    rpc.permission(
                        &msg["id"],
                        title.into(),
                        detail,
                        Some(json!({"decision":"accept"})),
                        json!({"decision":"decline"}),
                        emit,
                    )?;
                }
                "item/permissions/requestApproval" => {
                    rpc.reply(&msg["id"], json!({"permissions":{}})).await?
                }
                "turn/completed" => {
                    let t = &p["turn"];
                    if turn.as_ref().is_some_and(|id| t["id"] != *id) {
                        continue;
                    }
                    let cancelled = rpc.end_turn();
                    return match t["status"].as_str() {
                        Some("interrupted") => Ok(Outcome::Cancelled),
                        Some("completed") if cancelled => Ok(Outcome::Cancelled),
                        Some("completed") => Ok(Outcome::Completed),
                        _ => bail!(
                            "{}",
                            t["error"]["message"].as_str().unwrap_or("Codex 回合失败")
                        ),
                    };
                }
                _ => rpc.unsupported(&msg).await?,
            }
        }
    }
}

fn render_item(item: &Value, done: bool, emit: Emit<'_>) -> Result<()> {
    let id = required(&item["id"])?.to_owned();
    let (title, detail) = match item["type"].as_str() {
        Some("agentMessage") if done => {
            return emit(Event::Text {
                item: id,
                text: item["text"].as_str().unwrap_or_default().into(),
                replace: true,
            });
        }
        Some("commandExecution") => (
            item["command"].as_str().unwrap_or("执行命令").to_owned(),
            item["aggregatedOutput"].as_str().unwrap_or_default().into(),
        ),
        Some("fileChange") => (
            "修改文件".into(),
            item["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["path"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Some("mcpToolCall") => (
            format!("{} / {}", item["server"], item["tool"]),
            item["arguments"].to_string(),
        ),
        Some("plan") => (
            "执行计划".into(),
            item["text"].as_str().unwrap_or_default().into(),
        ),
        _ => return Ok(()),
    };
    let status = item["status"]
        .as_str()
        .unwrap_or(if done { "completed" } else { "running" })
        .to_owned();
    emit(Event::Activity {
        item: id,
        title,
        detail,
        status,
    })
}
