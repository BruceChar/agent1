//! Management pages list saved items and route actions to the appropriate editor.
use super::*;

impl Desk {
    pub(super) fn manager(&self, cx: &mut Context<Self>) -> Div {
        let p = self.view;
        let mut content = col()
            .w_full()
            .max_w(px(810.))
            .mx_auto()
            .gap(px(9.))
            .px(px(30.))
            .py(px(29.));
        if p == Page::Runs {
            return self.run_page(content, cx);
        }
        let add = match p {
            Page::Bots => "新建专职助手",
            Page::Skills => "导入技能",
            Page::Mcp => "添加连接",
            Page::Jobs => "新建任务",
            _ => "",
        };
        let head = if let Some(f) = &self.form {
            if let Some(name) = &f.specialist {
                name
            } else if f.editing.is_some() {
                if p == Page::Jobs {
                    "编辑任务"
                } else {
                    "编辑 Bot"
                }
            } else if !add.is_empty() {
                add
            } else {
                p.title()
            }
        } else {
            p.title()
        };
        content = content.child(
            row()
                .mb(px(12.))
                .child(heading(head.to_owned()))
                .child(gap())
                .when(self.form.is_none(), |d| {
                    d.child(solid(btn(
                        "add",
                        add,
                        Some(I::Plus),
                        false,
                        cx,
                        move |s, w, cx| s.edit(p, None, w, cx),
                    )))
                }),
        );
        if let Some(f) = &self.form {
            return content.child(self.submit_page(f, cx));
        }
        let list: Vec<(String, String, bool, I)> = match p {
            Page::Bots => self
                .state
                .bots
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    (
                        b.name.clone(),
                        format!(
                            "{}    {}",
                            if i == 0 {
                                "全局管家"
                            } else {
                                "专职助手"
                            },
                            b.instructions
                        ),
                        false,
                        I::Bot,
                    )
                })
                .collect(),
            Page::Skills => self
                .state
                .skills
                .iter()
                .map(|b| (b.name.clone(), b.summary.clone(), b.enabled, I::BookOpen))
                .collect(),
            Page::Mcp => self
                .state
                .servers
                .iter()
                .map(|b| {
                    (
                        b.name.clone(),
                        format!(
                            "{}　{} 个工具",
                            if b.address.starts_with('[') {
                                "stdio"
                            } else if b.address.starts_with("sse+") {
                                "HTTP + SSE"
                            } else {
                                "Streamable HTTP"
                            },
                            b.tools.len()
                        ),
                        b.enabled,
                        I::Globe,
                    )
                })
                .collect(),
            Page::Jobs => self
                .state
                .jobs
                .iter()
                .map(|j| {
                    (
                        j.name.clone(),
                        format!(
                            "{}　{} {}　{}",
                            self.state.bots[j.bot].name, PERIODS[j.period], j.time, j.status
                        ),
                        j.active,
                        I::Calendar,
                    )
                })
                .collect(),
            _ => vec![],
        };
        if list.is_empty() {
            content = content.child(label(if p == Page::Jobs {
                "还没有任务。可以在会话里将一条指令设为定时任务。"
            } else {
                "添加已有的本机或远程 MCP 服务，测试连接后再分配给 Bot。"
            }))
        }
        for (i, (name, summary, on, ic)) in list.into_iter().enumerate() {
            let mut line = row()
                .gap(px(9.))
                .py(px(12.))
                .border_b_1()
                .border_color(rgb(RULE))
                .child(symbol(ic))
                .child(
                    col()
                        .gap(px(4.))
                        .min_w_0()
                        .flex_1()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                        .child(label(summary).truncate()),
                );
            if p == Page::Bots {
                line = line.child(btn(
                    format!("use{i}"),
                    "对话",
                    None,
                    false,
                    cx,
                    move |s, w, cx| {
                        s.open(None, w, cx);
                        s.insert_bot(i, w, cx)
                    },
                ))
            }
            if matches!(p, Page::Bots | Page::Jobs) {
                line = line.child(btn(
                    format!("edit-{i}"),
                    "编辑",
                    None,
                    false,
                    cx,
                    move |s, w, cx| s.edit(p, Some(i), w, cx),
                ))
            } else {
                line = line.child(btn(
                    format!("details{i}"),
                    "查看",
                    None,
                    false,
                    cx,
                    move |s, _, _| {
                        s.tool_output = if p == Page::Skills {
                            s.state.skills[i].body.clone()
                        } else {
                            s.state.servers[i].tools.join("  ·  ")
                        }
                    },
                ))
            }
            if p != Page::Bots {
                line = line.child(
                    btn(
                        format!("toggle-{i}"),
                        if on { "停用" } else { "启用" },
                        None,
                        false,
                        cx,
                        move |s, _, _| {
                            if s.busy.is_some() {
                                s.notice = "当前有任务运行，请稍后重试".into();
                                return;
                            }
                            match p {
                                Page::Skills => {
                                    s.state.skills[i].enabled = !on;
                                    if on {
                                        for j in &mut s.state.jobs {
                                            if s.state.bots[j.bot]
                                                .skills
                                                .contains(&s.state.skills[i].name)
                                            {
                                                j.set_active(false);
                                                j.status = "技能已停用".into()
                                            }
                                        }
                                    }
                                }
                                Page::Mcp => s.state.servers[i].enabled = !on,
                                Page::Jobs => {
                                    if !on && s.state.model.engine == Engine::Acp {
                                        s.notice = "ACP 不支持无人值守任务".into();
                                        return;
                                    }
                                    if !on && !s.state.model.configured() {
                                        s.notice = "请先在模型设置中配置服务".into();
                                        return;
                                    }
                                    s.state.jobs[i].set_active(!on)
                                }
                                _ => {}
                            }
                            s.save()
                        },
                    )
                    .border_1()
                    .border_color(rgb(RULE)),
                )
            }
            content = content.child(line)
        }
        if p == Page::Bots {
            match self.host.specialists(&self.state.root) {
                Ok(roles) if !roles.is_empty() => {
                    content = content.child(label("当前项目   ·   管家创建的专职助手").mt_4());
                    for (i, role) in roles.into_iter().enumerate() {
                        content = content.child(
                            row()
                                .gap_2()
                                .py_2()
                                .border_b_1()
                                .border_color(rgb(RULE))
                                .child(symbol(I::Bot))
                                .child(
                                    col()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(role.name.clone()),
                                        )
                                        .child(label(role.instructions.clone()).truncate()),
                                )
                                .child(btn(
                                    format!("specialist-edit-{i}"),
                                    "编辑职责",
                                    None,
                                    false,
                                    cx,
                                    move |s, w, cx| s.edit_specialist(&role, w, cx),
                                )),
                        );
                    }
                }
                Err(e) => content = content.child(label(format!("读取项目助手失败 · {e}"))),
                _ => {}
            }
        }
        if !self.tool_output.is_empty() {
            content = content.child(
                col()
                    .p_3()
                    .gap_2()
                    .bg(rgb(FAINT))
                    .rounded_md()
                    .child(
                        btn(
                            "fold",
                            "收起",
                            Some(I::ChevronUp),
                            false,
                            cx,
                            |s, _, _| s.tool_output.clear(),
                        )
                        .w(px(82.)),
                    )
                    .child(self.tool_output.clone()),
            )
        }
        content
    }
}
