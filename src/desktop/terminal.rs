//! A user-operated terminal remains attached to its member, never to the chat input.
use super::*;

pub(super) struct Panel {
    sid: String,
    command: Entity<InputState>,
    snapshot: pty::Snapshot,
    scroll: ScrollHandle,
    updated: Instant,
}

impl Desk {
    #[cfg(not(test))]
    fn request_terminal(&self, method: &str, sid: &str, input: &str) -> Result<pty::Snapshot> {
        self.host.0.call(method, (sid, input))
    }

    #[cfg(test)]
    fn request_terminal(&self, _: &str, _: &str, _: &str) -> Result<pty::Snapshot> {
        anyhow::bail!("测试窗口未连接终端")
    }

    pub(super) fn view_terminal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.connect_terminal("pty.open", w, cx);
    }

    pub(super) fn connect_terminal(
        &mut self,
        action: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sid) = self.selected_id() else {
            return;
        };
        match self.request_terminal(action, &sid, "") {
            Ok(snapshot) => {
                self.show_terminal(sid, snapshot, w, cx);
            }
            Err(e) => self.notice = format!("打开工作树终端失败 · {e:#}"),
        }
    }

    fn show_terminal(
        &mut self,
        sid: String,
        snapshot: pty::Snapshot,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let command = field("", "输入一条本地命令", 1, w, cx);
        command.update(cx, |v, cx| v.focus(w, cx));
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        self.terminal = Some(Panel {
            sid,
            command,
            snapshot,
            scroll,
            updated: Instant::now(),
        });
    }

    fn terminal_action(&mut self, stop: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &self.terminal else { return };
        if self.selected_id().as_ref() != Some(&panel.sid) {
            return;
        }
        let input = if stop {
            String::new()
        } else {
            panel.command.read(cx).value().to_string()
        };
        if !stop && input.trim().is_empty() {
            return;
        }
        match self.request_terminal(
            if stop { "pty.stop" } else { "pty.write" },
            &panel.sid,
            &input,
        ) {
            Ok(snapshot) => {
                let panel = self.terminal.as_mut().unwrap();
                panel.snapshot = snapshot;
                panel.command.update(cx, |v, cx| v.set_value("", w, cx));
                panel.scroll.scroll_to_bottom();
            }
            Err(e) => self.notice = format!("终端操作失败 · {e:#}"),
        }
    }

    pub(super) fn poll_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &self.terminal else { return };
        if self.selected_id().as_ref() != Some(&panel.sid) {
            self.terminal = None;
            return;
        }
        if self.view != Page::Chat
            || panel.snapshot.exit.is_some()
            || panel.updated.elapsed() < Duration::from_millis(150)
        {
            return;
        }
        let result = self.request_terminal("pty.read", &panel.sid, "");
        let panel = self.terminal.as_mut().unwrap();
        panel.updated = Instant::now();
        match result {
            Ok(snapshot)
                if snapshot.revision != panel.snapshot.revision
                    || snapshot.exit != panel.snapshot.exit =>
            {
                if panel.scroll.max_offset().height + panel.scroll.offset().y <= px(2.) {
                    panel.scroll.scroll_to_bottom();
                }
                panel.snapshot = snapshot;
                cx.notify();
            }
            Ok(_) => (),
            Err(e) => {
                panel.snapshot.exit = Some(e.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn terminal_panel(&self, width: Pixels, cx: &Context<Self>) -> Option<Div> {
        let p = self.terminal.as_ref().filter(|p| {
            self.current
                .is_some_and(|i| self.state.threads[i].id == p.sid)
        })?;
        let mut body = col()
            .debug_selector(|| "terminal-panel".into())
            .w(width)
            .min_w_0()
            .flex_none()
            .mb_2()
            .rounded_lg()
            .border_1()
            .border_color(rgb(RULE))
            .p_2()
            .gap_1()
            .child(
                row()
                    .child(
                        label(if p.snapshot.exit.is_some() {
                            "工作树终端"
                        } else {
                            "工作树终端   ·   收起后继续运行"
                        })
                        .min_w_0()
                        .truncate(),
                    )
                    .child(gap())
                    .when(p.snapshot.exit.is_none(), |r| {
                        r.child(btn(
                            "pty-stop",
                            "停止终端",
                            None,
                            false,
                            cx,
                            |s, w, cx| s.terminal_action(true, w, cx),
                        ))
                    })
                    .child(icon_button(
                        "pty-detach",
                        "收起终端",
                        I::Close,
                        cx,
                        |s, _, _| s.terminal = None,
                    )),
            )
            .child(
                div()
                    .id("pty-output")
                    .track_scroll(&p.scroll)
                    .h(px(119.))
                    .w(width - px(18.))
                    .min_w_0()
                    .overflow_x_hidden()
                    .overflow_y_scroll()
                    .bg(rgb(0x20232a))
                    .text_color(rgb(0xf4f4f5))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .p_2()
                    .child(p.snapshot.text.clone()),
            );
        if let Some(exit) = &p.snapshot.exit {
            body = body.child(label(exit.clone()));
        } else {
            body = body.child(
                row()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&p.command)))
                    .child(btn(
                        "pty-write",
                        "执行命令",
                        None,
                        false,
                        cx,
                        |s, w, cx| s.terminal_action(false, w, cx),
                    )),
            );
        }
        Some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Profile, Result, Workbench, pty};
    #[test]
    fn terminal_long_lines_cannot_move_the_command_button_or_resize_chat() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let host = Workbench::new(
            agent_one::store::Store::new(rusqlite::Connection::open_in_memory()?)?,
            vec![],
        );
        let sid = host.create_native(&host.add_project(temp.path())?, &Profile::default())?;
        crate::desktop::tests::with_session(&temp, host, sid.clone(), |ui, desk| {
            let before = ui.debug_bounds("composer").unwrap();
            ui.update(|w, app| {
                desk.update(app, |d, cx| {
                    d.show_terminal(
                        sid,
                        pty::Snapshot {
                            text: "x".repeat(2000),
                            ..Default::default()
                        },
                        w,
                        cx,
                    );
                    cx.notify();
                });
                w.draw(app).clear();
            });
            let after = ui.debug_bounds("composer").unwrap();
            let terminal = ui.debug_bounds("terminal-panel").unwrap();
            assert_eq!(before.size.width, after.size.width);
            assert_eq!(terminal.size.width, after.size.width);
            for id in ["pty-detach", "pty-write"] {
                assert!(ui.debug_bounds(id).unwrap().right() <= terminal.right());
            }
        })
    }
}
