use std::path::PathBuf;

use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{
    Adapter, AgentSession, Control, Descriptor, Emit, Event, OpenSession, Outcome,
    rpc::{Incoming, Rpc, required},
};

pub struct Acp {
    pub program: PathBuf,
    pub args: Vec<String>,
}

#[async_trait]
impl Adapter for Acp {
    fn descriptor(&self) -> Descriptor {
        Descriptor {
            id: "acp",
            name: "ACP",
            model_selection: false,
            access: "权限由外部 Agent 管理",
        }
    }

    async fn open(&self, options: OpenSession) -> Result<Box<dyn AgentSession>> {
        let mut rpc = Rpc::spawn(&self.program, &self.args, &options.cwd, true)?;
        let init = rpc
            .call(
                "initialize",
                json!({
                    "protocolVersion":1, "clientCapabilities":{},
                    "clientInfo":{"name":"agent-one","version":env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        ensure!(init["protocolVersion"] == 1, "需要 ACP v1");
        let mut params = json!({"cwd":options.cwd, "mcpServers":[]});
        let session = if let Some(id) = options.resume {
            ensure!(
                init["agentCapabilities"]["loadSession"] == true,
                "该 Agent 不支持恢复会话，请新建会话"
            );
            params["sessionId"] = json!(id);
            rpc.call("session/load", params).await?;
            id
        } else {
            let result = rpc.call("session/new", params).await?;
            required(&result["sessionId"])?.into()
        };
        Ok(Box::new(Session { rpc, session }))
    }
}

struct Session {
    rpc: Rpc,
    session: String,
}

#[async_trait]
impl AgentSession for Session {
    fn remote_id(&self) -> &str {
        &self.session
    }

    async fn prompt(
        &mut self,
        text: String,
        controls: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        let rpc = &mut self.rpc;
        let request = rpc
            .request(
                "session/prompt",
                json!({"sessionId":self.session, "prompt":[{"type":"text","text":text}]}),
            )
            .await?;
        let mut message = Uuid::new_v4().to_string();
        loop {
            let msg = match rpc.next(controls).await? {
                Incoming::Cancel => {
                    rpc.notify("session/cancel", json!({"sessionId": self.session}))
                        .await?;
                    continue;
                }
                Incoming::Message(msg) => msg,
            };
            let p = &msg["params"];
            if msg.get("method").is_none() && msg["id"] == request {
                let reason = required(&msg["result"]["stopReason"])?;
                if rpc.end_turn() || reason == "cancelled" {
                    return Ok(Outcome::Cancelled);
                }
                ensure!(reason == "end_turn", "Agent 提前停止 ({reason})");
                return Ok(Outcome::Completed);
            }
            if p["sessionId"] != self.session {
                rpc.unsupported(&msg).await?;
                continue;
            }
            match msg["method"].as_str() {
                Some("session/update") => {
                    let u = &p["update"];
                    match u["sessionUpdate"].as_str() {
                        Some("agent_message_chunk") if u["content"]["type"] == "text" => {
                            if let Some(text) = u["content"]["text"].as_str() {
                                emit(Event::Text {
                                    item: message.clone(),
                                    text: text.into(),
                                    replace: false,
                                })?;
                            }
                        }
                        Some("tool_call" | "tool_call_update") => {
                            message = Uuid::new_v4().to_string();
                            let detail = u["content"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|c| {
                                    c["content"]["text"].as_str().or_else(|| c["path"].as_str())
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            emit(Event::Activity {
                                item: required(&u["toolCallId"])?.into(),
                                title: u["title"].as_str().unwrap_or_default().into(),
                                detail,
                                status: u["status"].as_str().unwrap_or_default().into(),
                            })?;
                        }
                        Some("plan") => {
                            let steps = u["entries"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|e| e["content"].as_str())
                                .collect::<Vec<_>>()
                                .join("\n");
                            emit(Event::Activity {
                                item: "plan".into(),
                                title: "执行计划".into(),
                                detail: steps,
                                status: "".into(),
                            })?;
                        }
                        _ => {}
                    }
                }
                Some("session/request_permission") => {
                    let choice = |kind: &str| {
                        let o = p["options"]
                            .as_array()?
                            .iter()
                            .find(|o| o["kind"] == kind)?;
                        Some(
                            json!({"outcome":{"outcome":"selected","optionId":o["optionId"].as_str()?}}),
                        )
                    };
                    let tool = &p["toolCall"];
                    rpc.permission(
                        &msg["id"],
                        tool["title"].as_str().unwrap_or("工具授权").into(),
                        serde_json::to_string_pretty(tool)?,
                        choice("allow_once"),
                        choice("reject_once")
                            .unwrap_or_else(|| json!({"outcome":{"outcome":"cancelled"}})),
                        emit,
                    )?;
                }
                _ => rpc.unsupported(&msg).await?,
            }
        }
    }
}
