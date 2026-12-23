use crate::{Emit, Event, app_server::Notification, rpc::required};
use anyhow::Result;
use serde_json::Value;

pub(super) fn dispatch(event: Notification, emit: Emit<'_>) -> Result<()> {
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
            format!(
                "{} / {}",
                item["server"].as_str().unwrap_or("MCP"),
                item["tool"].as_str().unwrap_or("工具")
            ),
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
