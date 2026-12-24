use crate::{Emit, Event, Outcome, app_server::Notification, rpc::required};
use anyhow::{Result, ensure};
use serde_json::Value;

/// Keep progress visible without accepting it as the result of a completed turn.
#[derive(Default)]
pub(super) struct Reply {
    item: String,
    has_text: bool,
    progress: bool,
}

impl Reply {
    fn select(&mut self, item: &str) {
        if self.item != item {
            item.clone_into(&mut self.item);
            self.has_text = false;
            self.progress = false;
        }
    }

    pub(super) fn dispatch(&mut self, event: Notification, emit: Emit<'_>) -> Result<()> {
        match &event {
            Notification::Text { params } => {
                self.select(&params.item_id);
                self.has_text |= !params.delta.trim().is_empty();
            }
            Notification::Started { params } | Notification::Completed { params }
                if params.item["type"] == "agentMessage" =>
            {
                let item = &params.item;
                self.select(required(&item["id"])?);
                match item["phase"].as_str() {
                    Some("commentary" | "partial_answer") => self.progress = true,
                    Some("final_answer") => self.progress = false,
                    _ => {}
                }
                if matches!(event, Notification::Completed { .. }) {
                    self.has_text |= snapshot(item).is_some();
                }
            }
            _ => {}
        }
        dispatch(event, emit)
    }

    pub(super) fn finish(self, outcome: Outcome) -> Result<Outcome> {
        ensure!(
            outcome != Outcome::Completed || (self.has_text && !self.progress),
            "Codex 回合结束时未收到有效的最终答复，请重试"
        );
        Ok(outcome)
    }
}

fn snapshot(item: &Value) -> Option<&str> {
    item["text"].as_str().filter(|s| !s.trim().is_empty())
}

fn dispatch(event: Notification, emit: Emit<'_>) -> Result<()> {
    match event {
        Notification::Text { params } => emit(Event::Text {
            item: params.item_id,
            text: params.delta,
            replace: false,
        }),
        Notification::Output { params } | Notification::PlanDelta { params } => {
            emit(Event::ActivityDelta {
                item: params.item_id,
                detail: params.delta,
            })
        }
        Notification::ToolProgress { params } => emit(Event::Activity {
            item: params.item_id,
            title: String::new(),
            detail: params.message,
            status: "inProgress".into(),
        }),
        Notification::PatchUpdate { params } => emit(Event::Activity {
            item: params.item_id,
            title: "修改文件".into(),
            detail: params
                .changes
                .into_iter()
                .map(|c| c.path)
                .collect::<Vec<_>>()
                .join("\n"),
            status: "inProgress".into(),
        }),
        Notification::Started { params } => render_item(&params.item, false, emit),
        Notification::Completed { params } => render_item(&params.item, true, emit),
        Notification::Plan { params } => {
            let complete = params.plan.iter().all(|s| s.status == "completed");
            let detail = params
                .explanation
                .into_iter()
                .chain(params.plan.into_iter().map(|s| {
                    let state = match s.status.as_str() {
                        "completed" => "已完成",
                        "inProgress" => "进行中",
                        _ => "待处理",
                    };
                    format!("{state} · {}", s.step)
                }))
                .collect::<Vec<_>>()
                .join("\n");
            emit(Event::Activity {
                item: "turn/plan".into(),
                title: "执行计划".into(),
                detail,
                status: if complete { "completed" } else { "inProgress" }.into(),
            })
        }
        Notification::Diff { params } => {
            let files = params
                .diff
                .lines()
                .filter(|s| s.starts_with("diff --git "))
                .count();
            let detail = if files > 0 {
                format!("{files} 个文件")
            } else {
                format!("{} 行差异", params.diff.lines().count())
            };
            emit(Event::Activity {
                item: "turn/diff".into(),
                title: "本轮变更".into(),
                detail,
                status: "updated".into(),
            })
        }
        Notification::Other => Ok(()),
    }
}

fn command_title(item: &Value) -> &str {
    match item["commandActions"][0]["type"].as_str() {
        Some("read") => "读取文件",
        Some("listFiles") => "查看目录",
        Some("search") => "搜索文件",
        _ => item["command"]
            .as_str()
            .and_then(|cmd| cmd.split_whitespace().next())
            .and_then(|name| name.rsplit(['/', '\\']).next())
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            })
            .unwrap_or("执行命令"),
    }
}

fn render_item(item: &Value, done: bool, emit: Emit<'_>) -> Result<()> {
    let id = required(&item["id"])?.to_owned();
    let (title, detail) = match item["type"].as_str() {
        Some("agentMessage") if done => {
            let Some(text) = snapshot(item) else {
                return Ok(());
            };
            return emit(Event::Text {
                item: id,
                text: text.into(),
                replace: true,
            });
        }
        Some("commandExecution") => (
            command_title(item).to_owned(),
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
            format!(
                "{} / {}",
                item["server"].as_str().unwrap_or("MCP"),
                item["tool"].as_str().unwrap_or("工具")
            ),
            String::new(),
        ),
        Some("dynamicToolCall") => (
            format!("调用工具 · {}", item["tool"].as_str().unwrap_or("动态工具")),
            String::new(),
        ),
        Some("collabAgentToolCall") => ("协调子任务".into(), String::new()),
        Some("subAgentActivity") => ("子任务进度".into(), String::new()),
        Some("webSearch") => ("搜索网页".into(), String::new()),
        Some("imageView") => ("查看图片".into(), String::new()),
        Some("imageGeneration") => ("生成图片".into(), String::new()),
        Some("contextCompaction") => ("整理上下文".into(), String::new()),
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn collect(messages: Vec<Value>) -> Result<Vec<Event>> {
        let events = Mutex::new(Vec::new());
        let mut reply = Reply::default();
        for message in messages {
            reply.dispatch(serde_json::from_value(message)?, &|event| {
                events.lock().unwrap().push(event);
                Ok(())
            })?;
        }
        Ok(events.into_inner().unwrap())
    }

    fn reply(messages: Vec<Value>) -> Result<Reply> {
        let mut reply = Reply::default();
        for message in messages {
            reply.dispatch(serde_json::from_value(message)?, &|_| Ok(()))?;
        }
        Ok(reply)
    }

    #[test]
    fn progress_alone_cannot_complete_a_turn() -> Result<()> {
        for phase in ["commentary", "partial_answer"] {
            let progress = json!({"method":"item/completed","params":{"item":{"id":"p","type":"agentMessage","phase":phase,"text":"正在检查"}}});
            assert!(
                reply(vec![progress.clone()])?
                    .finish(Outcome::Completed)
                    .is_err()
            );
            assert_eq!(
                reply(vec![progress])?.finish(Outcome::Cancelled)?,
                Outcome::Cancelled
            );
            let streamed = reply(vec![
                json!({"method":"item/started","params":{"item":{"id":"p","type":"agentMessage","phase":phase}}}),
                json!({"method":"item/agentMessage/delta","params":{"itemId":"p","delta":"仍在检查"}}),
                json!({"method":"item/completed","params":{"item":{"id":"p","type":"agentMessage","text":"仍在检查"}}}),
            ])?;
            assert!(streamed.finish(Outcome::Completed).is_err());
        }
        Ok(())
    }

    #[test]
    fn empty_answer_only_uses_its_own_deltas() -> Result<()> {
        let progress = json!({"method":"item/completed","params":{"item":{"id":"p","type":"agentMessage","phase":"commentary","text":"正在检查"}}});
        let blank = json!({"method":"item/completed","params":{"item":{"id":"a","type":"agentMessage","phase":"final_answer","text":"  "}}});
        let delta =
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"检查完毕"}});
        assert!(
            reply(vec![progress.clone(), blank.clone()])?
                .finish(Outcome::Completed)
                .is_err()
        );
        assert!(
            reply(vec![blank.clone()])?
                .finish(Outcome::Completed)
                .is_err()
        );
        for messages in [
            vec![progress.clone(), delta.clone(), blank],
            vec![delta],
            vec![
                progress,
                json!({"method":"item/completed","params":{"item":{"id":"a","type":"agentMessage","text":"检查完毕"}}}),
            ],
        ] {
            assert_eq!(
                reply(messages)?.finish(Outcome::Completed)?,
                Outcome::Completed
            );
        }
        Ok(())
    }

    #[test]
    fn blank_snapshots_do_not_erase_streamed_text() -> Result<()> {
        let events = collect(vec![
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"已收到"}}),
            json!({"method":"item/completed","params":{"item":{"id":"a","type":"agentMessage"}}}),
            json!({"method":"item/completed","params":{"item":{"id":"a","type":"agentMessage","text":"  \n"}}}),
            json!({"method":"item/completed","params":{"item":{"id":"b","type":"agentMessage","text":"答案"}}}),
        ])?;
        assert_eq!(
            events,
            vec![
                Event::Text {
                    item: "a".into(),
                    text: "已收到".into(),
                    replace: false
                },
                Event::Text {
                    item: "b".into(),
                    text: "答案".into(),
                    replace: true
                }
            ]
        );
        Ok(())
    }

    #[test]
    fn stream_tool_progress_with_the_original_item_id_without_payloads() -> Result<()> {
        let events = collect(vec![
            json!({"method":"item/started","params":{"item":{"id":"m","type":"mcpToolCall","server":"docs","tool":"lookup","arguments":{"token":"private"}}}}),
            json!({"method":"item/mcpToolCall/progress","params":{"itemId":"m","message":"已完成 2/3"}}),
            json!({"method":"item/completed","params":{"item":{"id":"m","type":"mcpToolCall","server":"docs","tool":"lookup","arguments":{"token":"private"},"result":"private"}}}),
            json!({"method":"item/fileChange/patchUpdated","params":{"itemId":"f","changes":[{"path":"src/lib.rs","diff":"private"}]}}),
        ])?;
        assert_eq!(events.len(), 4);
        assert!(
            matches!(&events[0],Event::Activity{item,title,detail,..} if item=="m" && title=="docs / lookup" && detail.is_empty())
        );
        assert!(
            matches!(&events[1],Event::Activity{item,detail,..} if item=="m" && detail=="已完成 2/3")
        );
        assert!(
            matches!(&events[2],Event::Activity{item,status,detail,..} if item=="m" && status=="completed" && detail.is_empty())
        );
        assert!(
            matches!(&events[3],Event::Activity{item,detail,..} if item=="f" && detail=="src/lib.rs")
        );
        Ok(())
    }

    #[test]
    fn only_public_action_labels_are_exposed() -> Result<()> {
        let events = collect(vec![
            json!({"method":"item/started","params":{"item":{"id":"c","type":"commandExecution","command":"client --token private"}}}),
            json!({"method":"item/started","params":{"item":{"id":"w","type":"webSearch","query":"private"}}}),
            json!({"method":"item/started","params":{"item":{"id":"d","type":"dynamicToolCall","tool":"lookup","arguments":"private"}}}),
            json!({"method":"item/completed","params":{"item":{"id":"a","type":"collabAgentToolCall","tool":"wait","prompt":"private"}}}),
            json!({"method":"item/completed","params":{"item":{"id":"r","type":"reasoning","content":["private"],"summary":["private"]}}}),
            json!({"method":"item/reasoning/textDelta","params":{"itemId":"r","delta":"private"}}),
        ])?;
        assert_eq!(events.len(), 4);
        assert!(events.iter().all(|event| matches!(event,
            Event::Activity{title,detail,..} if !title.is_empty() && !title.contains("private") && detail.is_empty()
        )));
        Ok(())
    }
}
