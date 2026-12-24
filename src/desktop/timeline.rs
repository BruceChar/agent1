//! Render public activity and assistant text in message order.
use super::*;

pub(super) fn activity_status(status: &str) -> &str {
    match status {
        "inProgress" | "in_progress" | "running" => "执行中",
        "pending" => "等待中",
        "completed" | "success" => "已完成",
        "updated" => "已更新",
        "failed" | "error" => "失败",
        "cancelled" | "canceled" => "已取消",
        "declined" | "denied" => "已拒绝",
        "allowed" => "已允许",
        "expired" => "已失效",
        other => other,
    }
}

pub(super) fn output_tail(text: &str) -> &str {
    let text = text.trim_end();
    let start = text.char_indices().rev().nth(319).map_or(0, |(i, _)| i);
    let tail = &text[start..];
    let start = tail.rmatch_indices('\n').nth(4).map_or(0, |(i, _)| i + 1);
    &tail[start..]
}

impl answers::Cache {
    pub(super) fn timeline(&mut self, sid: &str, idx: usize, t: &Turn, cx: &Context<Desk>) -> Div {
        let mut stack = col().w_full().min_w_0().gap(px(10.));
        let mut start = 0;
        for n in 0..=t.events.len() {
            let event = t.events.get(n);
            // Legacy turns without an offset show their events after the answer.
            let end = event
                .and_then(|e| e["offset"].as_u64())
                .and_then(|i| usize::try_from(i).ok())
                .filter(|&i| i >= start && t.answer.is_char_boundary(i))
                .unwrap_or(t.answer.len());
            if end > start {
                let text = &t.answer[start..end];
                let text = if start == 0 {
                    text
                } else {
                    text.strip_prefix("\n\n").unwrap_or(text)
                };
                if !text.trim().is_empty() {
                    stack = stack.child(
                        self.render(idx, n, text, t, cx)
                            .debug_selector(|| format!("answer-{idx}-{n}")),
                    );
                }
                start = end;
            }
            if event.is_some() {
                stack = stack.child(self.event(sid, idx, t, n, cx));
            }
        }
        stack
    }

    fn event(&self, sid: &str, idx: usize, t: &Turn, n: usize, cx: &Context<Desk>) -> Div {
        let e = &t.events[n];
        let title = e["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("工具输出");
        let detail = e["text"].as_str().unwrap_or_default();
        let status = e["status"].as_str().unwrap_or_default();
        let pending = e["kind"] == "permission" && status == "pending";
        let state = match activity_status(status) {
            _ if pending => "待审批",
            "执行中" if t.status != "执行中" => "未返回结果",
            state => state,
        };
        let mut header = row()
            .gap_2()
            .child(
                label(title.to_owned())
                    .flex_1()
                    .min_w_0()
                    .text_color(rgb(INK)),
            )
            .child(label(state.to_owned()).flex_none());
        let mut display = if pending { detail } else { output_tail(detail) };
        if !pending && display.len() < detail.trim_end().len() {
            let id = e["id"].as_str().unwrap_or_default().to_string();
            let open = self.expanded.contains(&id);
            if open {
                display = detail.trim_end();
            }
            header = header.child(
                btn(
                    format!("event-toggle-{idx}-{n}"),
                    if open { "收起" } else { "展开" },
                    Some(if open {
                        I::ChevronDown
                    } else {
                        I::ChevronRight
                    }),
                    false,
                    cx,
                    move |s, _, _| switch(&mut s.answers.expanded, &id),
                )
                .h(px(24.))
                .text_size(px(12.)),
            );
        }
        col()
            .debug_selector(|| format!("event-{idx}-{n}"))
            .w_full()
            .gap_1()
            .px_3()
            .py_2()
            .bg(rgb(FAINT))
            .rounded(px(9.))
            .child(header)
            .when(!display.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .whitespace_normal()
                        .child(display.to_owned()),
                )
            })
            .when(pending, |d| {
                d.child(Desk::approval_controls(
                    format!("approval-{idx}-{n}"),
                    sid,
                    &t.id,
                    e,
                    cx,
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Profile, Result, Workbench, output_tail};
    use crate::desktop::tests::{click, with_session};
    use agent_adapter::{Event, Outcome};
    use agent_one::store::Store;

    #[test]
    fn activity_preview_keeps_latest_lines_and_multibyte_text() {
        assert_eq!(
            output_tail("一\n二\n三\n四\n五\n六\n"),
            "二\n三\n四\n五\n六"
        );
        let text = format!("{}完成", "数".repeat(350));
        assert_eq!(output_tail(&text).chars().count(), 320);
        assert!(output_tail(&text).ends_with("完成"));
    }

    #[test]
    fn tools_stay_between_code_blocks_and_expand_without_changing_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut store = Store::new(rusqlite::Connection::open_in_memory()?)?;
        let project = store.project(temp.path())?;
        let sid = store.create_native(&project, &Profile::default())?;
        let item = store.begin(&sid, "检查输出", &[])?;
        let before = "```text\n开始\n```";
        let after = "```text\n完成\n```";
        for event in [
            Event::Text {
                item: "start".into(),
                text: before.into(),
                replace: true,
            },
            Event::Activity {
                item: "cmd".into(),
                title: "检查".into(),
                detail: "一\n二\n三\n四\n五\n六\n七".into(),
                status: "completed".into(),
            },
            Event::Text {
                item: "finish".into(),
                text: after.into(),
                replace: true,
            },
        ] {
            store.event(&sid, &item, event)?;
        }
        store.finish(&sid, &Ok(Outcome::Completed))?;
        with_session(&temp, Workbench::new(store, vec![]), sid, |ui, _| {
            let first = ui.debug_bounds("copy-code-0-0").unwrap();
            let event = ui.debug_bounds("event-0-0").expect("tool in reply");
            let last = ui.debug_bounds("copy-code-0-1-0").unwrap();
            assert!(first.bottom() <= event.top() && event.bottom() <= last.top());
            click(ui, "event-toggle-0-0");
            assert!(ui.debug_bounds("event-0-0").unwrap().size.height > event.size.height);
            click(ui, "event-toggle-0-0");
            assert_eq!(
                ui.debug_bounds("event-0-0").unwrap().size.height,
                event.size.height
            );
            for (id, expected) in [
                ("copy-code-0-0", "开始".to_string()),
                ("copy-code-0-1-0", "完成".to_owned()),
                ("copy-0", format!("{before}\n\n{after}")),
            ] {
                click(ui, id);
                ui.update(|_, cx| {
                    assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), expected)
                });
            }
        })
    }
}
