use std::{collections::VecDeque, path::PathBuf, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::timeout};

use super::Thread;
use crate::{
    Control, Emit, Event, Outcome,
    rpc::{Incoming, Rpc, required},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Delta {
    pub item_id: String,
    pub delta: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolProgress {
    pub item_id: String,
    pub message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PatchUpdate {
    pub item_id: String,
    pub changes: Vec<FileChange>,
}

#[derive(Deserialize)]
pub(crate) struct FileChange {
    pub path: String,
}

#[derive(Deserialize)]
pub(crate) struct Step {
    pub step: String,
    pub status: String,
}

#[derive(Deserialize)]
pub(crate) struct Plan {
    pub explanation: Option<String>,
    pub plan: Vec<Step>,
}

#[derive(Deserialize)]
pub(crate) struct Item {
    pub item: Value,
}

#[derive(Deserialize)]
pub(crate) struct Diff {
    pub diff: String,
}

#[derive(Deserialize)]
#[serde(tag = "method")]
pub(crate) enum Notification {
    #[serde(rename = "item/agentMessage/delta")]
    Text { params: Delta },
    #[serde(rename = "item/commandExecution/outputDelta")]
    Output { params: Delta },
    #[serde(rename = "item/mcpToolCall/progress")]
    ToolProgress { params: ToolProgress },
    #[serde(rename = "item/fileChange/patchUpdated")]
    PatchUpdate { params: PatchUpdate },
    #[serde(rename = "item/plan/delta")]
    PlanDelta { params: Delta },
    #[serde(rename = "item/started")]
    Started { params: Item },
    #[serde(rename = "item/completed")]
    Completed { params: Item },
    #[serde(rename = "turn/plan/updated")]
    Plan { params: Plan },
    #[serde(rename = "turn/diff/updated")]
    Diff { params: Diff },
    #[serde(other)]
    Other,
}

pub(crate) enum Update {
    Notice(Notification),
    Done(Outcome),
}

pub(crate) struct Turn<'a> {
    thread: &'a mut Thread,
    id: String,
    early: VecDeque<Value>,
    interrupt: Option<u64>,
    failure: Option<String>,
}

impl Thread {
    pub(crate) async fn start_turn<'a>(
        &'a mut self,
        text: String,
        images: Vec<PathBuf>,
        model: Option<&str>,
        effort: Option<&str>,
        controls: &mut mpsc::Receiver<Control>,
    ) -> Result<Turn<'a>> {
        let mut input = vec![json!({"type":"text","text":text})];
        for path in images {
            ensure!(path.is_absolute() && path.is_file(), "图片已失效");
            input.push(json!({"type":"localImage","path":path}));
        }
        let mut params = json!({"threadId":self.id,"input":input});
        if let Some(model) = model {
            params["model"] = json!(model);
        }
        if let Some(effort) = effort {
            params["effort"] = json!(effort);
        }
        let start = self.rpc.request("turn/start", params).await?;
        let mut early = VecDeque::new();
        let mut cancel = false;
        // Only the response to our own request establishes the turn. Other
        // turns can still have notifications queued on a reused connection.
        let id = timeout(Duration::from_secs(45), async {
            let mut bytes = 0;
            loop {
                match self.rpc.next(controls).await? {
                    Incoming::Cancel => cancel = true,
                    Incoming::Message(msg) => {
                        if let Some(result) = Rpc::response(&msg, start)? {
                            return Ok::<_, anyhow::Error>(
                                required(&result["turn"]["id"])?.to_owned(),
                            );
                        }
                        if msg.get("method").is_none() {
                            continue;
                        }
                        if msg["params"]["threadId"] != self.id {
                            self.rpc.unsupported(&msg).await?;
                            continue;
                        }
                        bytes += serde_json::to_vec(&msg)?.len();
                        ensure!(
                            early.len() < 256 && bytes <= 2 * 1024 * 1024,
                            "Codex 回合启动前的消息超限"
                        );
                        early.push_back(msg);
                    }
                }
            }
        })
        .await
        .context("Codex 启动回合超时")??;
        let mut turn = Turn {
            thread: self,
            id,
            early,
            interrupt: None,
            failure: None,
        };
        if cancel {
            turn.interrupt().await?;
        }
        Ok(turn)
    }
}

impl Turn<'_> {
    async fn interrupt(&mut self) -> Result<()> {
        if self.interrupt.is_none() {
            self.interrupt = Some(
                self.thread
                    .rpc
                    .request(
                        "turn/interrupt",
                        json!({"threadId":self.thread.id,"turnId":self.id}),
                    )
                    .await?,
            );
        }
        Ok(())
    }

    pub(crate) async fn next(
        &mut self,
        controls: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Update> {
        loop {
            let msg = if let Some(msg) = self.early.pop_front() {
                msg
            } else {
                match self.thread.rpc.next(controls).await? {
                    Incoming::Cancel => {
                        self.interrupt().await?;
                        continue;
                    }
                    Incoming::Message(msg) => msg,
                }
            };
            let Some(method) = msg["method"].as_str() else {
                if let Some(id) = self.interrupt {
                    Rpc::response(&msg, id)?;
                }
                continue;
            };
            let p = &msg["params"];
            let rpc = &mut self.thread.rpc;
            if p["threadId"] != self.thread.id {
                rpc.unsupported(&msg).await?;
                continue;
            }
            if method == "serverRequest/resolved" && msg.get("id").is_none() {
                if let Some(request) = rpc.resolve(&p["requestId"]) {
                    emit(Event::PermissionResolved { request })?;
                }
                continue;
            }
            let turn_id = match method {
                "turn/started" | "turn/completed" => &p["turn"]["id"],
                _ => &p["turnId"],
            };
            if turn_id != &self.id {
                rpc.unsupported(&msg).await?;
                continue;
            }
            if msg.get("id").is_some() {
                super::approvals::handle(
                    rpc,
                    &msg,
                    self.thread.read_only || self.interrupt.is_some(),
                    emit,
                )
                .await?;
                continue;
            }
            match method {
                "turn/completed" => {
                    let turn = &p["turn"];
                    let cancelled = rpc.end_turn();
                    return Ok(Update::Done(match turn["status"].as_str() {
                        Some("interrupted") => Outcome::Cancelled,
                        Some("completed") if cancelled => Outcome::Cancelled,
                        Some("completed") => Outcome::Completed,
                        Some("failed") => bail!(
                            "{}",
                            turn["error"]["message"]
                                .as_str()
                                .or(self.failure.as_deref())
                                .unwrap_or("Codex 回合失败")
                        ),
                        _ => bail!("Codex 回合终态无效"),
                    }));
                }
                "error" => {
                    if p["willRetry"] == false {
                        self.failure = p["error"]["message"].as_str().map(str::to_owned);
                    }
                }
                _ => {
                    let notice = serde_json::from_value(msg).context("Codex 回合事件格式无效")?;
                    if !matches!(notice, Notification::Other) {
                        return Ok(Update::Notice(notice));
                    }
                }
            }
        }
    }
}
