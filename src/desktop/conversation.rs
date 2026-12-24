//! Conversation history, draft lifecycle, input toolbar and interactive send.
use super::*;
use gpui_component::input::RopeExt;

#[derive(Default)]
pub(super) struct Draft {
    text: String,
    cursor: usize,
    refs: Vec<String>,
    picked: Vec<PathBuf>,
}

impl Desk {
    fn clear(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.focus(w, cx)
        });
    }
    pub(super) fn stash_draft(&mut self, cx: &App) {
        let input = self.composer.read(cx);
        let text = input.value().to_string();
        let cursor = input.cursor();
        let refs = std::mem::take(&mut self.explorer.refs);
        let picked = std::mem::take(&mut self.picked);
        if !text.is_empty() || !refs.is_empty() || !picked.is_empty() {
            self.drafts.insert(
                (self.state.root.clone(), self.current),
                Draft {
                    text,
                    cursor,
                    refs,
                    picked,
                },
            );
        }
    }
    pub(super) fn restore_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Draft {
            text,
            cursor,
            refs,
            picked,
        } = self
            .drafts
            .remove(&(self.state.root.clone(), self.current))
            .unwrap_or_default();
        self.picked = picked;
        self.explorer.refs = refs;
        self.composer.update(cx, |s, cx| {
            s.set_value(text, w, cx);
            let position = s.text().offset_to_position(cursor);
            s.set_cursor_position(position, w, cx);
        });
    }
    pub(super) fn send(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.pending_choice = None;
        self.catalog.discard();
        self.completion = Default::default();
        if self.current.is_some_and(|i| self.state.threads[i].archived) {
            return;
        }
        if self.busy.is_some() {
            self.notice = "请等待当前任务完成".into();
            cx.notify();
            return;
        }
        let text = self.composer.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        if let Some(issue) = self
            .active_catalog()
            .and_then(|c| c.issue)
            .filter(|i| i.blocks_send())
        {
            self.notice = issue.hint().into();
        } else if !self.model().configured() {
            self.edit(Page::Model, None, w, cx);
        } else if let Some(result) = self.team_input(&text, cx) {
            match result {
                Ok(()) => self.clear(w, cx),
                Err(e) => self.notice = format!("{e:#}"),
            }
        } else if let Err(e) = agent_one::directives::Directives::parse(&self.state, &text) {
            self.notice = e.to_string();
        } else if let Err(e) = files::prepare_picked(
            &self.state.root,
            &self.explorer.refs,
            &self.picked,
            self.model().engine == Engine::Codex,
        ) {
            self.notice = format!("引用无效，已保留草稿 · {e:#}");
        } else {
            match self.start(text, self.bot, None) {
                Ok(()) => self.clear(w, cx),
                Err(e) => self.notice = format!("{e:#}"),
            }
        }
        cx.notify();
    }
    fn edit_question(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.current.map(|i| &self.state.threads[i]) else {
            return;
        };
        let Some(turn) = thread.turns.last() else {
            return;
        };
        if thread.archived
            || thread.running
            || turn.team_step.is_some()
            || matches!(turn.status.as_str(), "完成" | "执行中")
        {
            return;
        }
        if !self.composer.read(cx).value().is_empty()
            || !self.explorer.refs.is_empty()
            || !self.picked.is_empty()
        {
            self.notice = "已保留当前草稿和附件，清空后可重新编辑原问题".into();
            return;
        }
        self.composer.update(cx, |s, cx| {
            s.set_value(turn.question.clone(), w, cx);
            s.set_cursor_position(s.text().offset_to_position(s.text().len()), w, cx);
            s.focus(w, cx);
        });
        if !turn.references.is_empty() {
            self.notice = "已恢复原问题，请重新选择需要的附件".into();
        }
    }

    pub(super) fn chat(&mut self, width: Pixels, w: &Window, cx: &mut Context<Self>) -> Div {
        let configured = self.model().configured();
        let surface_width = width.min(px(822.));
        let content_width = surface_width - px(48.);
        let mut surface = col()
            .w(surface_width)
            .min_w_0()
            .mx_auto()
            .h_full()
            .px(px(24.))
            .pb(px(12.));
        self.answers.select(self.current);
        if let Some(i) = self.current {
            let mut log = col()
                .id("conversation")
                .w(content_width)
                .min_w_0()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.history)
                .py(px(26.))
                .gap(px(32.));
            let thread = &self.state.threads[i];
            if let Some(card) = self.team_card(&thread.id, cx) {
                log = log.child(card);
            }
            for (idx, t) in thread.turns.iter().enumerate() {
                let summary = self.collaboration.stage(t) == Some(agent_one::team::Stage::Final);
                if t.team_step.is_some() && !summary {
                    continue;
                }
                let waiting = t.status == "执行中" && t.answer.is_empty() && t.events.is_empty();
                let msg = col()
                    .w_full()
                    .flex_none()
                    .gap(px(13.))
                    .text_size(px(15.))
                    .line_height(px(25.))
                    .when(!summary, |d| {
                        d.child(
                            div()
                                .ml_auto()
                                .max_w(relative(0.82))
                                .bg(rgb(0xeaf3fc))
                                .rounded(px(19.))
                                .px(px(16.))
                                .py(px(9.))
                                .child(t.question.clone()),
                        )
                    })
                    .when(!t.references.is_empty(), |d| {
                        d.child(label(format!("引用 · {}", t.references.join("、"))).ml_auto())
                    })
                    .when(!t.answer.is_empty() || !t.events.is_empty(), |d| {
                        d.child(self.answers.timeline(&thread.id, idx, t, cx))
                    })
                    .when(t.status != "完成", |d| {
                        let can_edit = !summary
                            && !thread.archived
                            && !thread.running
                            && idx + 1 == thread.turns.len()
                            && t.status != "执行中";
                        d.child(
                            row()
                                .gap_2()
                                .child(
                                    label(if waiting {
                                        "已发送，等待引擎回复…".into()
                                    } else if t.status == "执行中" && thread.waiting {
                                        "等待工具审批".into()
                                    } else {
                                        t.status.clone()
                                    })
                                    .debug_selector(|| format!("turn-status-{idx}"))
                                    .min_w_0()
                                    .flex_1()
                                    .whitespace_normal(),
                                )
                                .when(can_edit, |r| {
                                    r.child(
                                        btn(
                                            format!("edit-question-{idx}"),
                                            "重新编辑",
                                            None,
                                            false,
                                            cx,
                                            Self::edit_question,
                                        )
                                        .text_size(px(13.))
                                        .bg(rgb(FAINT)),
                                    )
                                }),
                        )
                    })
                    .when(!t.answer.is_empty(), |d| {
                        d.child(
                            row()
                                .gap_1()
                                .text_color(rgb(MUTED))
                                .text_size(px(12.))
                                .child(icon_button(
                                    format!("copy-{idx}"),
                                    "复制回复",
                                    I::Copy,
                                    cx,
                                    move |s, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            s.state.threads[i].turns[idx].answer.clone(),
                                        ));
                                        s.notice = "已复制".into();
                                    },
                                ))
                                .when(t.status != "执行中", |d| {
                                    d.child(icon_button(
                                        format!("export-{idx}"),
                                        "保存为文件",
                                        I::File,
                                        cx,
                                        move |s, _, _| s.export_turn(i, idx),
                                    ))
                                })
                                .when(!t.outputs.is_empty(), |d| {
                                    d.child(btn(
                                        format!("outputs-{idx}"),
                                        format!("{} 个产物", t.outputs.len()),
                                        None,
                                        false,
                                        cx,
                                        |s, _, _| {
                                            s.explorer.tab = Tab::Outputs;
                                            s.explorer.visible = true;
                                            s.explorer.selected = None;
                                        },
                                    ))
                                }),
                        )
                    });
                log = log.child(msg)
            }
            surface = surface.child(log);
        } else {
            surface = surface.justify_center().child(
                col()
                    .items_center()
                    .gap(px(6.))
                    .mb(px(24.))
                    .child(
                        div()
                            .text_size(px(27.))
                            .line_height(px(38.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.state.bots[self.bot].name.clone()),
                    )
                    .when(self.bot == 0 && self.model().engine == Engine::Codex, |d| {
                        d.child(label(
                            "告诉我你的目标，我来安排助手执行并跟进验收。输入 @ 可直接选择助手。",
                        ))
                    })
                    .child(
                        btn(
                            "project",
                            shell::folder_name(&self.state.root),
                            Some(I::Folder),
                            false,
                            cx,
                            |s, w, cx| s.choose_root(w, cx),
                        )
                        .max_w(px(300.))
                        .text_size(px(16.))
                        .text_color(rgb(MUTED))
                        .child(symbol(I::ChevronDown)),
                    ),
            );
        }
        if self.current.is_some_and(|i| self.state.threads[i].archived) {
            return surface.child(label("该会话已归档，点击标题栏中的恢复按钮可继续对话。"));
        }
        let mut bar = row()
            .w_full()
            .flex_wrap()
            .gap(px(3.))
            .text_size(px(13.))
            .child(icon_button(
                "attach",
                "添加文件",
                I::Plus,
                cx,
                |s, w, cx| s.pick_files(cx, w),
            ));
        if !self.state.servers.is_empty()
            && let Ok(bot) = agent_one::directives::Directives::draft_bot(
                &self.state,
                &self.composer.read(cx).value(),
                self.bot,
            )
            && self
                .state
                .servers
                .iter()
                .any(|s| s.enabled && self.state.bots[bot].servers.contains(&s.name))
        {
            bar = bar.child(icon_button(
                "call",
                "调用 MCP 工具",
                I::Globe,
                cx,
                |s, w, cx| s.edit(Page::Tool, None, w, cx),
            ));
        }
        bar = self.inference_bar(bar, width < px(560.), cx);
        let mut right = row().gap(px(2.));
        let team = self
            .collaboration
            .active()
            .and_then(|r| Some((r, r.team.as_ref()?)));
        let leader = team.filter(|(_, t)| {
            self.current
                .is_some_and(|i| t.leader == self.state.threads[i].id)
        });
        let active = self.busy.is_some() || self.running() || leader.is_some();
        let empty = self.composer.read(cx).value().trim().is_empty();
        if let Some((_, t)) = leader
            && !empty
            && self.busy.is_none()
        {
            right = if t.verifying() || t.finalizing() {
                right.child(label("完成后可追问"))
            } else {
                right.child(btn(
                    "team-guide",
                    "补充要求",
                    None,
                    false,
                    cx,
                    |s, w, cx| s.send(w, cx),
                ))
            };
        } else if team.is_none() && self.running() && !empty && self.busy.is_none() {
            right = right.child(btn("queue-send", "排队", None, false, cx, |s, w, cx| {
                s.send(w, cx)
            }));
        }
        let send = if let Some((_, t)) = team
            && leader.is_none()
            && self.busy.is_none()
        {
            let sid = t.leader.clone();
            icon_button(
                "back-to-leader",
                "返回主会话补充要求",
                I::ArrowLeft,
                cx,
                move |s, w, cx| s.open_member(&sid, w, cx),
            )
        } else if active {
            let run_id = leader
                .filter(|_| self.busy.is_none())
                .map(|(r, _)| r.id.clone());
            let tip = if run_id.is_some() {
                "停止整个目标"
            } else {
                "停止"
            };
            let target = self.current.filter(|_| self.busy.is_none()).and_then(|i| {
                let t = &self.state.threads[i];
                Some((t.id.clone(), t.turns.last()?.id.clone()))
            });
            btn("stop", "", None, false, cx, move |s, _, cx| {
                if let Some(rid) = &run_id {
                    s.team_action(rid, agent_one::orchestration::Action::Cancel, cx);
                } else if let Some((sid, key)) = &target {
                    if let Err(e) =
                        s.host
                            .control_request(sid, Some(key), agent_adapter::Control::Cancel)
                    {
                        s.notice = e.to_string();
                    }
                } else {
                    s.stop("已停止");
                }
            })
            .child(div().size(px(11.)).rounded(px(2.)).bg(rgb(WHITE)))
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tip).build(w, cx))
        } else {
            let tip = if !configured {
                "配置模型"
            } else if cfg!(target_os = "macos") {
                "发送  ⌘ Enter"
            } else {
                "发送  Ctrl Enter"
            };
            icon_button(
                "send",
                tip,
                if configured { I::ArrowUp } else { I::Settings2 },
                cx,
                |s, w, cx| {
                    if !s.model().configured() {
                        s.edit(Page::Model, None, w, cx)
                    } else {
                        s.send(w, cx)
                    }
                },
            )
        };
        right = right.child(
            solid(send)
                .size(px(32.))
                .ml_1()
                .px_0()
                .justify_center()
                .rounded_full()
                .when(empty && !active && configured && team.is_none(), |d| {
                    d.opacity(0.25).cursor_default()
                }),
        );
        bar = bar.child(gap()).child(right.ml_auto());
        let composer = col()
            .debug_selector(|| "composer".into())
            .w(content_width)
            .min_w_0()
            .flex_none()
            .bg(rgb(WHITE))
            .border_1()
            .border_color(rgb(0xe5e5e5))
            .rounded(px(20.))
            .shadow_sm()
            .px(px(10.))
            .pt(px(11.))
            .pb(px(9.))
            .gap(px(6.))
            .when(
                !self.explorer.refs.is_empty() || !self.picked.is_empty(),
                |d| d.child(self.references(cx)),
            )
            .child(
                Input::new(&self.composer)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false),
            )
            .child(bar)
            .relative()
            .when(self.composer.read(cx).focus_handle(cx).is_focused(w), |d| {
                d.when_some(self.completion_menu(cx), |d, menu| {
                    d.child(deferred(menu).with_priority(2))
                })
            });
        let changes = self
            .vcs
            .changes
            .as_ref()
            .map(|v| v.branch.clone())
            .unwrap_or_else(|| "变更".into());
        let footer = row()
            .mt(px(5.))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .child(
                btn(
                    "engine",
                    if configured {
                        match self.model().engine {
                            Engine::Codex | Engine::Dsh => {
                                if self.model().writable {
                                    "工作区可写".to_string()
                                } else {
                                    "只读权限".to_string()
                                }
                            }
                            _ => self.model().label(),
                        }
                    } else {
                        "未连接模型".to_owned()
                    },
                    Some(I::Settings2),
                    false,
                    cx,
                    |s, w, cx| s.edit(Page::Model, None, w, cx),
                )
                .max_w(relative(0.52))
                .h(px(30.)),
            )
            .child(gap())
            .child(
                btn(
                    "changes",
                    changes,
                    Some(I::Replace),
                    self.explorer.visible && self.explorer.tab == Tab::Changes,
                    cx,
                    |s, w, cx| {
                        s.explorer.visible = true;
                        s.explorer.tab = Tab::Changes;
                        s.explorer.selected = None;
                        s.load_changes(w, cx);
                    },
                )
                .max_w(relative(0.38))
                .h(px(30.)),
            );
        surface
            .when_some(self.active_catalog().and_then(|c| c.issue), |d, issue| {
                d.child(
                    row()
                        .gap_1()
                        .mb_1()
                        .w_full()
                        .child(label(issue.hint()).min_w_0().flex_1().whitespace_normal())
                        .child(btn(
                            "connection-retry",
                            "重试",
                            None,
                            false,
                            cx,
                            |s, _, cx| s.load_catalog(true, cx),
                        ))
                        .child(btn(
                            "connection-settings",
                            "引擎设置",
                            None,
                            false,
                            cx,
                            |s, w, cx| s.edit(Page::Model, None, w, cx),
                        )),
                )
            })
            .when_some(self.task_queue(cx), |d, q| d.child(q))
            .when_some(self.terminal_panel(content_width, cx), |d, panel| {
                d.child(panel)
            })
            .child(composer)
            .child(footer)
            .when(self.current.is_none(), |d| d.child(div().h(px(34.))))
    }
}
