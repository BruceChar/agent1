//! Composer controls. The catalog is scoped to a project and Codex executable.
use super::*;
use agent_adapter::ModelCatalog;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    popover::Popover,
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Field {
    Provider,
    #[default]
    Model,
    Effort,
}

fn effort_name(value: &str) -> &str {
    match value {
        "none" => "关闭",
        "minimal" => "极低",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "特高",
        "max" => "最大",
        "ultra" => "超高",
        "persistent" => "持续",
        other => other,
    }
}

fn resolved_effort(data: &ModelCatalog, choice: &Inference) -> Option<String> {
    let entry = data.find(&choice.model);
    choice
        .effort
        .clone()
        .or_else(|| {
            data.configured_effort
                .clone()
                .filter(|e| entry.is_none_or(|m| m.efforts.contains(e)))
        })
        .or_else(|| entry.and_then(|m| m.default_effort.clone()))
}

fn provider_name<'a>(data: &'a ModelCatalog, id: &'a str) -> &'a str {
    data.providers
        .iter()
        .find(|(key, _)| key == id)
        .map_or(id, |(_, name)| name)
}

fn caption(data: &ModelCatalog, choice: &Inference) -> String {
    let model = data
        .find(&choice.model)
        .map(|entry| entry.name.as_str())
        .or_else(|| (!choice.model.is_empty()).then_some(choice.model.as_str()))
        .or_else(|| data.default_model())
        .unwrap_or("选择模型");
    let mut text = match choice
        .provider
        .as_deref()
        .or(data.default_provider.as_deref())
    {
        Some(id) if id != "openai" => format!("{} · {model}", provider_name(data, id)),
        _ => model.to_owned(),
    };
    if let Some(e) = resolved_effort(data, choice) {
        text.push_str("  ");
        text.push_str(effort_name(&e));
    }
    text
}

impl Desk {
    pub(super) fn selection(&self) -> Inference {
        if self.current.is_none()
            && let Some(choice) = &self.state.chat_choice
        {
            return choice.clone();
        }
        self.model().inference()
    }
    fn selected_id_or_default(&self, choice: &Inference) -> String {
        if !choice.model.is_empty() || self.model().engine != Engine::Codex {
            return choice.model.clone();
        }
        self.catalog
            .view()
            .data
            .default_model()
            .unwrap_or_default()
            .to_string()
    }
    fn active_effort(&self, choice: &Inference) -> Option<String> {
        resolved_effort(&self.catalog.view().data, choice)
    }
    pub(super) fn codex_defaults(&self) -> Option<Inference> {
        // A resumed Codex thread can retain its previous turn's overrides.
        // Send the resolved defaults explicitly when the user requests a reset.
        Some(Inference {
            provider: self
                .pending_choice
                .as_ref()
                .and_then(|c| c.provider.clone()),
            model: self.catalog.view().data.default_model()?.to_owned(),
            effort: self.active_effort(&Inference::default()),
        })
    }
    pub(super) fn choose_model(&self, id: String) -> Inference {
        let old = self
            .pending_choice
            .clone()
            .unwrap_or_else(|| self.selection());
        if id == old.model {
            return old;
        }
        let effort = if self.model().engine == Engine::Codex {
            self.catalog.view().data.find(&id).and_then(|m| {
                old.effort
                    .filter(|e| m.efforts.contains(e))
                    .or_else(|| m.default_effort.clone())
            })
        } else {
            None
        };
        Inference {
            provider: old.provider,
            model: id,
            effort,
        }
    }
    pub(super) fn save_choice(&mut self, choice: Inference) -> Result<()> {
        let engine = self.model().engine;
        choice.validate(engine)?;
        if let Some(e) = &choice.effort
            && engine == Engine::Codex
            && let Some(entry) = self.catalog.view().data.find(&choice.model)
        {
            ensure!(entry.efforts.contains(e), "当前模型不支持该推理深度");
        }
        if let Some(sid) = self.selected_id() {
            self.host.set_inference(&sid, choice)?;
            self.sync_view(Some(sid))?;
        } else {
            let previous = self.state.chat_choice.replace(choice);
            if let Err(e) = self.host.save_settings(&self.state) {
                self.state.chat_choice = previous;
                return Err(e);
            }
        }
        Ok(())
    }

    fn provider_label(&self, choice: &Inference) -> String {
        let data = self.catalog.providers();
        if self.model().engine == Engine::Http {
            return "兼容 API".into();
        }
        choice
            .provider
            .as_deref()
            .or(data.default_provider.as_deref())
            .map(|id| provider_name(data, id).to_owned())
            .unwrap_or_else(|| "Codex 默认".into())
    }

    fn preview_provider(&mut self, provider: Option<String>, cx: &mut Context<Self>) {
        let selected = self.selection();
        self.pending_choice = Some(if selected.provider == provider {
            selected
        } else {
            Inference {
                provider,
                ..Default::default()
            }
        });
        self.section = Field::Model;
        self.load_catalog(false, cx);
    }

    fn apply_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut choice) = self.pending_choice.clone() else {
            return;
        };
        if self.model().engine == Engine::Codex && choice.model.is_empty() {
            let Some(defaults) = self.codex_defaults() else {
                self.notice = "请选择模型或输入模型 ID".into();
                return;
            };
            choice = defaults;
        }
        if let Err(e) = self.save_choice(choice) {
            self.notice = e.to_string();
            return;
        }
        self.catalog.apply();
        self.pending_choice = None;
        self.composer.update(cx, |v, cx| v.focus(w, cx));
    }
    fn model_name(&self, choice: &Inference) -> String {
        if self.model().engine == Engine::Codex
            && let Some(entry) = self.catalog.view().data.find(&choice.model)
        {
            return entry.name.clone();
        }
        let id = self.selected_id_or_default(choice);
        if id.is_empty() {
            "选择模型".into()
        } else {
            id
        }
    }

    fn inference_panel(&self, cx: &Context<Self>) -> Div {
        let choice = self
            .pending_choice
            .clone()
            .unwrap_or_else(|| self.selection());
        let codex = self.model().engine == Engine::Codex;
        let data = &self.catalog.view().data;
        let active = self.active_effort(&choice);
        let current = self.selected_id_or_default(&choice);
        let mut body = col().text_size(px(13.)).text_color(rgb(INK)).gap(px(3.));
        let depth = if codex && data.find(&current).is_some_and(|m| !m.efforts.is_empty()) {
            effort_name(active.as_deref().unwrap_or("默认"))
        } else {
            "由模型决定"
        };
        for (section, caption, value) in [
            (Field::Provider, "模型提供商", self.provider_label(&choice)),
            (Field::Model, "模型", self.model_name(&choice)),
            (Field::Effort, "推理等级", depth.to_string()),
        ] {
            let selected = self.section == section;
            let id = format!("section-{caption}");
            body = body.child(
                btn(id, caption, None, selected, cx, move |s, _, _| {
                    s.section = section
                })
                .w_full()
                .h(px(32.))
                .gap(px(6.))
                .child(gap())
                .child(
                    div()
                        .max_w(px(185.))
                        .truncate()
                        .text_color(rgb(0x555555))
                        .child(value),
                )
                .child(
                    Icon::new(if selected {
                        I::ChevronDown
                    } else {
                        I::ChevronRight
                    })
                    .size(px(14.)),
                ),
            );
        }
        let mut choices = col()
            .id(SharedString::from(format!(
                "options-{}",
                self.section as u8
            )))
            .gap(px(1.))
            .max_h(px(157.))
            .overflow_y_scroll();
        if codex && self.catalog.view().loading {
            choices = choices.child(label("正在获取可用模型…").p_2());
        } else if let Some(issue) = self.catalog.view().issue.filter(|_| codex) {
            choices = choices.child(label(issue.hint()).p_2().whitespace_normal());
        }
        match self.section {
            Field::Provider => {
                if codex {
                    let data = self.catalog.providers();
                    let now = choice.provider.as_ref().or(data.default_provider.as_ref());
                    let mut providers = data.providers.clone();
                    if let Some(id) = now
                        && !providers.iter().any(|(p, _)| p == id)
                    {
                        providers.insert(0, (id.clone(), id.clone()));
                    }
                    if providers.is_empty() && !self.catalog.view().loading {
                        choices = choices.child(label("使用本机 Codex 默认提供商").p_2());
                    }
                    for (i, (id, name)) in providers.into_iter().enumerate() {
                        let checked = now == Some(&id);
                        let selection = Some(id.clone());
                        choices = choices.child(
                            btn(
                                format!("provider-{i}"),
                                name,
                                None,
                                false,
                                cx,
                                move |s, w, cx| {
                                    s.manual_model.update(cx, |v, cx| v.set_value("", w, cx));
                                    if !checked {
                                        s.preview_provider(selection.clone(), cx)
                                    } else {
                                        s.section = Field::Model;
                                    }
                                },
                            )
                            .h(px(30.))
                            .w_full()
                            .child(gap())
                            .when(checked, |v| v.child(symbol(I::Check))),
                        );
                    }
                } else {
                    choices = choices.child(label(self.model().endpoint.clone()).p_2());
                }
                choices = choices.child(btn(
                    "provider-setup",
                    "引擎设置",
                    Some(I::Settings2),
                    false,
                    cx,
                    |s, w, cx| s.edit(Page::Model, None, w, cx),
                ));
            }
            Field::Model => {
                let mut models: Vec<(String, String)> = if codex {
                    data.options
                        .iter()
                        .map(|m| (m.id.clone(), m.name.clone()))
                        .collect()
                } else {
                    self.state
                        .threads
                        .iter()
                        .map(|t| &t.model)
                        .chain(std::iter::once(&self.state.model))
                        .filter(|m| {
                            m.engine == Engine::Http
                                && m.endpoint == self.model().endpoint
                                && !m.model.is_empty()
                        })
                        .map(|m| (m.model.clone(), m.model.clone()))
                        .collect()
                };
                if !current.is_empty() {
                    models.retain(|(id, _)| id != &current);
                    models.insert(0, (current.clone(), self.model_name(&choice)));
                }
                let mut seen = std::collections::HashSet::new();
                for (i, (id, name)) in models.into_iter().enumerate() {
                    if !seen.insert(id.clone()) {
                        continue;
                    }
                    let checked = current == id;
                    choices = choices.child(
                        btn(
                            format!("model-{i}"),
                            name,
                            None,
                            false,
                            cx,
                            move |s, w, cx| {
                                s.pending_choice = Some(s.choose_model(id.clone()));
                                s.manual_model.update(cx, |v, cx| v.set_value("", w, cx));
                                if codex {
                                    s.section = Field::Effort;
                                }
                            },
                        )
                        .w_full()
                        .h(px(30.))
                        .child(gap())
                        .when(checked, |d| d.child(symbol(I::Check))),
                    );
                }
            }
            Field::Effort => {
                if codex
                    && let Some(m) = data.find(&choice.model)
                    && !m.efforts.is_empty()
                {
                    for (i, e) in m.efforts.iter().enumerate() {
                        let checked = Some(e) == active.as_ref();
                        let next = Inference {
                            provider: choice.provider.clone(),
                            model: current.clone(),
                            effort: Some(e.clone()),
                        };
                        let name = if m.default_effort.as_ref() == Some(e) {
                            format!("{} · 默认", effort_name(e))
                        } else {
                            effort_name(e).into()
                        };
                        choices = choices.child(
                            btn(
                                format!("level-{i}"),
                                name,
                                None,
                                false,
                                cx,
                                move |s, _, _| s.pending_choice = Some(next.clone()),
                            )
                            .w_full()
                            .h(px(30.))
                            .child(gap())
                            .when(checked, |d| d.child(symbol(I::Check))),
                        );
                    }
                } else if !self.catalog.view().loading {
                    choices = choices.child(label("当前模型没有可选的推理等级").p_2());
                }
            }
        }
        body = body.child(
            div()
                .mt_1()
                .pt_1()
                .border_t_1()
                .border_color(rgb(RULE))
                .child(choices),
        );
        if self.section == Field::Model {
            body = body.child(
                row()
                    .gap_1()
                    .mt_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.manual_model)),
                    )
                    .child(btn("use-model", "使用", None, false, cx, |s, _, cx| {
                        let id = s.manual_model.read(cx).value().trim().to_string();
                        if !id.is_empty() {
                            s.pending_choice = Some(s.choose_model(id));
                            s.section = Field::Effort;
                        }
                    })),
            );
        }
        if !self.notice.is_empty() {
            body = body.child(
                label(self.notice.clone())
                    .px_2()
                    .max_h(px(44.))
                    .overflow_hidden(),
            );
        }
        let mut actions = row().mt_1().pt_1().border_t_1().border_color(rgb(RULE));
        if codex {
            actions = actions
                .child(btn(
                    "reload-providers",
                    "刷新",
                    None,
                    false,
                    cx,
                    |s, _, cx| s.load_catalog(true, cx),
                ))
                .child(btn(
                    "restore-choice",
                    "恢复默认",
                    None,
                    false,
                    cx,
                    |s, w, cx| {
                        s.manual_model.update(cx, |v, cx| v.set_value("", w, cx));
                        s.pending_choice = Some(Inference::default());
                        s.section = Field::Model;
                        s.load_catalog(false, cx);
                    },
                ));
        }
        body.child(
            actions.child(gap()).child(solid(
                btn("submit", "应用", None, false, cx, |s, w, cx| {
                    if s.section == Field::Model {
                        let id = s.manual_model.read(cx).value().trim().to_string();
                        if !id.is_empty() {
                            s.pending_choice = Some(s.choose_model(id));
                        }
                    }
                    if s.model().engine == Engine::Codex && s.catalog.view().loading {
                        s.notice = "正在读取模型列表，请稍候。".into();
                    } else if s.model().engine == Engine::Codex
                        && let Some(issue) = s.catalog.view().issue.filter(|i| i.blocks_send())
                    {
                        s.notice = issue.hint().into();
                    } else {
                        s.apply_panel(w, cx);
                    }
                })
                .h(px(30.)),
            )),
        )
    }

    pub(super) fn inference_bar(&self, bar: Div, cx: &Context<Self>) -> Div {
        let engine = self.model().engine;
        if !matches!(engine, Engine::Codex | Engine::Http) {
            return bar.child(btn(
                "manage-engine",
                self.model().label(),
                None,
                false,
                cx,
                |s, w, cx| s.edit(Page::Model, None, w, cx),
            ));
        }
        let choice = self.selection();
        let caption = if let Some(active) = self.active_catalog() {
            caption(&active.data, &choice)
        } else if choice.model.is_empty() {
            "选择模型".into()
        } else {
            choice.model
        };
        if self.running() {
            return bar.child(label(caption).truncate().max_w(px(176.)));
        }
        let trigger = Button::new("inference")
            .ghost()
            .small()
            .compact()
            .child(
                div()
                    .debug_selector(|| "inference-trigger".into())
                    .min_w_0()
                    .max_w(px(232.))
                    .truncate()
                    .text_size(px(13.))
                    .text_color(rgb(0x505050))
                    .child(caption),
            )
            .dropdown_caret(true);
        let open = self.pending_choice.is_some();
        let entity = cx.weak_entity();
        bar.child(
            Popover::new("inference-options")
                .anchor(Corner::BottomRight)
                .open(open)
                .trigger(trigger)
                .w(px(342.))
                .p(px(7.))
                .on_open_change(move |show, w, cx| {
                    let _ = entity.update(cx, |s, cx| {
                        if *show && !s.running() {
                            s.notice.clear();
                            s.section = Field::Model;
                            s.pending_choice = Some(s.selection());
                            s.manual_model.update(cx, |v, cx| v.set_value("", w, cx));
                            s.load_catalog(false, cx);
                        } else {
                            s.pending_choice = None;
                            s.catalog.discard();
                            s.load_catalog(false, cx);
                        }
                        cx.notify();
                    });
                })
                .when(open, |p| p.child(self.inference_panel(cx))),
        )
    }
}

#[cfg(test)]
mod caption_tests {
    use super::{Inference, ModelCatalog, caption};

    #[test]
    fn show_custom_provider_and_keep_openai_compact() {
        let data = ModelCatalog {
            providers: vec![("local".into(), "Loopback".into())],
            default_provider: Some("local".into()),
            configured_model: Some("GPT-5".into()),
            configured_effort: Some("high".into()),
            ..Default::default()
        };
        assert_eq!(
            caption(&data, &Inference::default()),
            "Loopback · GPT-5  高"
        );
        let choice = Inference {
            provider: Some("openai".into()),
            model: "GPT-5".into(),
            effort: Some("low".into()),
        };
        assert_eq!(caption(&data, &choice), "GPT-5  低");
    }
}
