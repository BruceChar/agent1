use super::*;

impl Desk {
    pub(super) fn task_queue(&self, cx: &Context<Self>) -> Option<Div> {
        let thread = &self.state.threads[self.current?];
        let first = thread.pending.first()?;
        let mut panel = col()
            .flex_none()
            .mb_1()
            .rounded(px(10.))
            .bg(rgb(FAINT))
            .px_2()
            .py_1();
        if first.paused {
            let sid = thread.id.clone();
            let key = first.request_id.clone();
            panel = panel.child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .child(first.reason.clone().unwrap_or_else(|| "队列已暂停".into())),
                    )
                    .child(btn(
                        "queue-resume",
                        "继续队列",
                        None,
                        false,
                        cx,
                        move |s, _, cx| {
                            let result = s.host.resume_queue(&sid, &key);
                            s.after_queue_change(result, cx);
                        },
                    )),
            );
        }
        let mut items = col().id("pending-tasks").max_h(px(72.)).overflow_y_scroll();
        for (index, task) in thread.pending.iter().enumerate() {
            let sid = thread.id.clone();
            let key = task.request_id.clone();
            let preview = task
                .text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(140)
                .collect::<String>();
            items = items.child(
                row()
                    .flex_none()
                    .gap_2()
                    .child(label(format!(
                        "排队 {}/{}",
                        index + 1,
                        thread.pending.len()
                    )))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(13.))
                            .child(preview),
                    )
                    .child(btn(
                        format!("queue-remove-{index}"),
                        "移除",
                        None,
                        false,
                        cx,
                        move |s, _, cx| {
                            let result = s.host.remove_queued(&sid, &key);
                            s.after_queue_change(result, cx);
                        },
                    )),
            );
        }
        Some(panel.child(items))
    }

    fn after_queue_change(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        if let Err(e) = result {
            self.notice = format!("{e:#}");
        }
        self.refresh(cx);
    }
}
