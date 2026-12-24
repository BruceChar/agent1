//! The model can request a workspace. Only explicit user gestures accept its edits.
use super::*;
use agent_one::git::review::{Preview, Receipt, Selection};

#[derive(Default)]
pub(super) struct Panel {
    last: Option<(String, Receipt)>,
    open: bool,
    request: Option<String>,
    content: Option<Content>,
}

enum Content {
    Preview(Preview),
    Applied(Receipt),
    Undone,
    Error(String),
}

enum Action {
    Preview(Option<Vec<Selection>>),
    Apply(String),
    Undo(String),
}

impl Panel {
    pub(super) fn switch_run(&mut self) {
        *self = Self {
            last: self.last.take(),
            ..Default::default()
        };
    }
    pub(super) fn busy(&self) -> bool {
        self.request.is_some()
    }
    pub(super) fn can_apply(&self) -> bool {
        matches!(&self.content,Some(Content::Preview(view)) if !view.id.is_empty()) && !self.busy()
    }
}

impl Desk {
    fn review_action(&mut self, rid: String, action: Action, cx: &mut Context<Self>) {
        let panel = &mut self.collaboration.review;
        if panel.busy() {
            return;
        }
        let request = agent_one::store::id();
        panel.request = Some(request.clone());
        panel.open = true;
        let host = self.host.clone();
        let run = rid.clone();
        if matches!(&action, Action::Undo(_)) {
            panel.last = None;
        }
        let task = tokio::spawn(async move {
            match action {
                Action::Preview(include) => {
                    host.preview_team(&rid, include).await.map(Content::Preview)
                }
                Action::Apply(id) => host.apply_team(&rid, &id).await.map(Content::Applied),
                Action::Undo(id) => host.undo_team(&rid, &id).await.map(|_| Content::Undone),
            }
        });
        cx.spawn(async move |weak, cx| {
            let content = task
                .await
                .map_err(anyhow::Error::from)
                .and_then(|v| v)
                .unwrap_or_else(|e| Content::Error(format!("{e:#}")));
            let _ = weak.update(cx, |s, cx| {
                let panel = &mut s.collaboration.review;
                if let Content::Applied(receipt) = &content {
                    panel.last = Some((run, receipt.clone()));
                }
                if panel.request.as_ref() != Some(&request) {
                    return;
                }
                panel.request = None;
                if matches!(&content, Content::Applied(_) | Content::Undone) {
                    s.explorer.reload(&s.state.root);
                    s.vcs = Default::default();
                }
                panel.content = Some(content);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn review_toggle(&self, rid: &str, cx: &Context<Self>) -> Stateful<Div> {
        let rid = rid.to_owned();
        let panel = &self.collaboration.review;
        let caption = if panel.open {
            "收起改动"
        } else {
            "审查改动"
        };
        btn("team-changes", caption, None, false, cx, move |s, _, cx| {
            let panel = &mut s.collaboration.review;
            if panel.open || panel.content.is_some() || panel.busy() {
                panel.open = !panel.open;
            } else if let Some((_, receipt)) = panel.last.as_ref().filter(|(run, _)| run == &rid) {
                panel.content = Some(Content::Applied(receipt.clone()));
                panel.open = true;
            } else {
                s.review_action(rid.clone(), Action::Preview(None), cx);
            }
        })
    }

    pub(super) fn review_panel(&self, rid: &str, cx: &Context<Self>) -> Option<Div> {
        let panel = &self.collaboration.review;
        if !panel.open {
            return None;
        }
        let mut body = col()
            .w_full()
            .min_w_0()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(rgb(RULE));
        if panel.busy() {
            return Some(body.child(label("正在核对工作树…")));
        }
        let key = rid.to_owned();
        let reload = btn(
            "review-reload",
            "刷新全部",
            None,
            false,
            cx,
            move |s, _, cx| {
                s.review_action(key.clone(), Action::Preview(None), cx);
            },
        );
        let key = rid.to_owned();
        if let Some((_, receipt)) = panel.last.as_ref().filter(|(run, _)| run == rid) {
            let key = key.clone();
            let id = receipt.id.clone();
            body = body.child(
                row()
                    .child(label(format!("上次已应用 {} 个文件", receipt.files.len())))
                    .child(gap())
                    .child(btn(
                        "review-undo",
                        "撤回本次",
                        Some(I::Undo),
                        false,
                        cx,
                        move |s, _, cx| {
                            s.review_action(key.clone(), Action::Undo(id.clone()), cx);
                        },
                    )),
            );
        }
        match panel.content.as_ref()? {
            Content::Applied(_) => body = body.child(reload),
            Content::Undone => {
                body = body.child(
                    row()
                        .child(label("已撤回，成员工作树保留"))
                        .child(gap())
                        .child(reload),
                )
            }
            Content::Error(err) => {
                body = body
                    .child(label(err.clone()).text_color(rgb(0xa3372a)))
                    .child(reload)
            }
            Content::Preview(preview) => {
                let selected = preview.choices.iter().filter(|c| c.selected).count();
                let summary = format!(
                    "{}   ·   已选 {selected} / {} 项",
                    preview.branch,
                    preview.choices.len()
                );
                body = body.child(row().child(label(summary)).child(gap()).child(reload));
                let mut list = col()
                    .id("review-files")
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .gap_1();
                for (i, item) in preview.choices.iter().enumerate() {
                    let caption = format!(
                        "{}   {}   ·   {}   {}",
                        if item.selected { "✓" } else { "○" },
                        item.agent,
                        item.status,
                        item.file.path
                    );
                    let rid = rid.to_owned();
                    list = list.child(
                        btn(
                            format!("review-file-{i}"),
                            caption,
                            None,
                            item.selected,
                            cx,
                            move |s, _, cx| {
                                let Some(Content::Preview(view)) = &s.collaboration.review.content
                                else {
                                    return;
                                };
                                let include = view
                                    .choices
                                    .iter()
                                    .enumerate()
                                    .filter(|(j, c)| c.selected != (*j == i))
                                    .map(|(_, c)| c.file.clone())
                                    .collect();
                                s.review_action(rid.clone(), Action::Preview(Some(include)), cx);
                            },
                        )
                        .w_full()
                        .h(px(29.)),
                    );
                }
                body = body.child(list);
                if let Some(reason) = &preview.warning {
                    body = body.child(label(reason.clone()).text_color(rgb(0xa3372a)));
                }
                if preview.skipped > 0 {
                    body = body.child(label(format!(
                        "已跳过 {} 项不支持的改动，请在成员工作树检查",
                        preview.skipped
                    )));
                }
                if !preview.conflicts.is_empty() {
                    body = body.child(
                        label(format!(
                            "检测到冲突、本地修改或不支持的 Git 属性，请取消相应选择或处理后刷新\n{}",
                            preview.conflicts.join("\n")
                        ))
                        .text_color(rgb(0xa3372a)),
                    );
                }
                if !preview.diff.is_empty() {
                    body = body.child(
                        div()
                            .id("review-diff")
                            .w_full()
                            .max_h(px(235.))
                            .overflow_y_scroll()
                            .overflow_x_scroll()
                            .p_3()
                            .bg(rgb(FAINT))
                            .rounded_md()
                            .whitespace_nowrap()
                            .font_family(if cfg!(target_os = "macos") {
                                "Menlo"
                            } else {
                                "Consolas"
                            })
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .child(preview.diff.clone()),
                    );
                } else if preview.conflicts.is_empty() {
                    body = body.child(label("当前没有可应用的改动"));
                }
                if panel.can_apply() {
                    let id = preview.id.clone();
                    body = body.child(
                        row()
                            .child(label("只修改本地文件，不提交"))
                            .child(gap())
                            .child(solid(btn(
                                "review-apply",
                                "应用到原项目",
                                None,
                                false,
                                cx,
                                move |s, _, cx| {
                                    s.review_action(key.clone(), Action::Apply(id.clone()), cx);
                                },
                            ))),
                    );
                }
            }
        }
        Some(body)
    }
}
