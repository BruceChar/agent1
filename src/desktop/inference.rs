//! Composer controls. The catalog is scoped to a project and Codex executable.
use super::*;
use agent_adapter::ModelCatalog;
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    popover::Popover,
};
use std::sync::LazyLock;

static MODEL_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../icons/model.svg").to_vec(),
    ))
});
static EFFORT_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../icons/effort.svg").to_vec(),
    ))
});

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Field {
    #[default]
    QuickModel,
    QuickEffort,
    Provider,
    Model,
    Effort,
}

impl Field {
    // Provider previews and their model/effort steps share the model popover.
    fn trigger(self) -> Self {
        match self {
            Self::QuickEffort => Self::QuickEffort,
            _ => Self::QuickModel,
        }
    }
}

fn effort_label(value: &str) -> String {
    let name = match value {
        "none" => "关闭",
        "minimal" => "最小",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "超高",
        "max" => "最大",
        "ultra" => "极高",
        "persistent" => "持续",
        other => return other.to_owned(),
    };
    format!("{name} · {value}")
}

fn effort_levels<'a>(data: &'a ModelCatalog, choice: &'a Inference) -> Vec<&'a str> {
    if let Some(model) = data.find(&choice.model) {
        return model.efforts.iter().map(String::as_str).collect();
    }
    if choice.model.is_empty() && data.default_model().is_none() {
        return vec![];
    }
    // A manually entered Codex model has no catalog metadata.
    let mut levels = vec!["low", "medium", "high", "xhigh"];
    if let Some(current) = resolved_effort(data, choice)
        && !levels.contains(&current)
    {
        levels.insert(0, current);
    }
    levels
}

fn resolved_effort<'a>(data: &'a ModelCatalog, choice: &'a Inference) -> Option<&'a str> {
    let entry = data.find(&choice.model);
    choice
        .effort
        .as_deref()
        .or_else(|| {
            data.configured_effort
                .as_ref()
                .filter(|_| {
                    choice.model.is_empty() || data.default_model() == Some(choice.model.as_str())
                })
                .filter(|e| entry.is_none_or(|m| m.efforts.contains(e)))
                .map(String::as_str)
        })
        .or_else(|| entry.and_then(|m| m.default_effort.as_deref()))
}

fn effort_for_model(data: &ModelCatalog, old: &Inference, id: &str) -> Option<String> {
    let model = data.find(id)?;
    resolved_effort(data, old)
        .filter(|effort| model.efforts.iter().any(|supported| supported == effort))
        .or(model.default_effort.as_deref())
        .map(str::to_owned)
}

fn provider_name<'a>(data: &'a ModelCatalog, id: &'a str) -> &'a str {
    data.providers
        .iter()
        .find(|(key, _)| key == id)
        .map_or(id, |(_, name)| name)
}

fn model_caption(data: &ModelCatalog, choice: &Inference) -> String {
    let model = data
        .find(&choice.model)
        .map(|entry| entry.name.as_str())
        .or_else(|| (!choice.model.is_empty()).then_some(choice.model.as_str()))
        .or_else(|| data.default_model())
        .unwrap_or("选择模型");
    match choice
        .provider
        .as_deref()
        .or(data.default_provider.as_deref())
    {
        Some(id) if id != "openai" => format!("{} · {model}", provider_name(data, id)),
        _ => model.to_owned(),
    }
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
    pub(super) fn codex_defaults(&self) -> Option<Inference> {
        // A resumed Codex thread can retain its previous turn's overrides.
        // Send the resolved defaults explicitly when the user requests a reset.
        Some(Inference {
            provider: self
                .pending_choice
                .as_ref()
                .and_then(|c| c.provider.clone()),
            model: self.catalog.view().data.default_model()?.to_owned(),
            effort: resolved_effort(&self.catalog.view().data, &Inference::default())
                .map(str::to_owned),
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
            effort_for_model(&self.catalog.view().data, &old, &id)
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

    fn select_model(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        let choice = self.choose_model(id);
        if self.section == Field::QuickModel {
            self.apply_choice(choice, w, cx);
        } else {
            self.pending_choice = Some(choice);
            self.manual_model.update(cx, |v, cx| v.set_value("", w, cx));
            if self.model().engine == Engine::Codex {
                self.section = Field::Effort;
            }
        }
    }

    fn apply_choice(&mut self, mut choice: Inference, w: &mut Window, cx: &mut Context<Self>) {
        if self.model().engine == Engine::Codex {
            if self.catalog.view().loading {
                self.notice = "正在读取模型列表，请稍候。".into();
                return;
            }
            if let Some(issue) = self.catalog.view().issue.filter(|i| i.blocks_send()) {
                self.notice = issue.hint().into();
                return;
            }
            if choice.model.is_empty() {
                let Some(defaults) = self.codex_defaults() else {
                    self.notice = "请选择模型或输入模型 ID".into();
                    return;
                };
                choice = defaults;
            }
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

    fn settings_header(&self, mut body: Div, choice: &Inference, cx: &Context<Self>) -> Div {
        let depth = if self.model().engine == Engine::Codex
            && !effort_levels(&self.catalog.view().data, choice).is_empty()
        {
            resolved_effort(&self.catalog.view().data, choice)
                .map(effort_label)
                .unwrap_or_else(|| "默认强度".into())
        } else {
            "由模型决定".into()
        };
        for (section, caption, value) in [
            (Field::Provider, "模型提供商", self.provider_label(choice)),
            (Field::Model, "模型", self.model_name(choice)),
            (Field::Effort, "推理等级", depth),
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
        body
    }

    fn inference_panel(&self, cx: &Context<Self>) -> Div {
        let choice = self
            .pending_choice
            .clone()
            .unwrap_or_else(|| self.selection());
        let codex = self.model().engine == Engine::Codex;
        let data = &self.catalog.view().data;
        let current = self.selected_id_or_default(&choice);
        let quick = matches!(self.section, Field::QuickModel | Field::QuickEffort);
        let mut body = col().text_size(px(13.)).text_color(rgb(INK)).gap(px(3.));
        body = match self.section {
            Field::QuickModel => body.child(
                btn(
                    "provider-settings",
                    "模型提供商",
                    Some(I::Settings2),
                    false,
                    cx,
                    |s, _, _| {
                        s.section = Field::Provider;
                    },
                )
                .w_full()
                .h(px(30.))
                .child(gap())
                .child(
                    label(self.provider_label(&choice))
                        .max_w(px(142.))
                        .truncate(),
                )
                .child(symbol(I::ChevronRight)),
            ),
            Field::QuickEffort => body.child(label("推理强度").px_2().py_1()),
            _ => self.settings_header(body, &choice, cx),
        };
        let mut choices = col()
            .id(SharedString::from(format!(
                "options-{}",
                self.section as u8
            )))
            .gap(px(1.))
            .max_h(px(if quick { 248. } else { 157. }))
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
            Field::Model | Field::QuickModel => {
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
                            move |s, w, cx| s.select_model(id.clone(), w, cx),
                        )
                        .w_full()
                        .h(px(30.))
                        .child(gap())
                        .when(checked, |d| d.child(symbol(I::Check))),
                    );
                }
            }
            Field::Effort | Field::QuickEffort => {
                let levels = effort_levels(data, &choice);
                if codex && !levels.is_empty() {
                    let active = resolved_effort(data, &choice);
                    let default = data
                        .find(&current)
                        .and_then(|m| m.default_effort.as_deref());
                    for (i, e) in levels.into_iter().enumerate() {
                        let checked = Some(e) == active;
                        let next = Inference {
                            provider: choice.provider.clone(),
                            model: current.clone(),
                            effort: Some(e.to_owned()),
                        };
                        choices = choices.child(
                            btn(
                                format!("level-{i}"),
                                effort_label(e),
                                None,
                                false,
                                cx,
                                move |s, w, cx| {
                                    if quick {
                                        s.apply_choice(next.clone(), w, cx);
                                    } else {
                                        s.pending_choice = Some(next.clone());
                                    }
                                },
                            )
                            .w_full()
                            .h(px(30.))
                            .child(gap())
                            .when(default == Some(e), |d| d.child(label("默认")))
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
        if matches!(self.section, Field::Model | Field::QuickModel) {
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
                    .child(btn("use-model", "使用", None, false, cx, |s, w, cx| {
                        let id = s.manual_model.read(cx).value().trim().to_string();
                        if !id.is_empty() {
                            s.select_model(id, w, cx);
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
        if self.section == Field::QuickEffort || (quick && !codex) {
            return body;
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
        if quick {
            return body.child(actions);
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
                    if let Some(choice) = s.pending_choice.clone() {
                        s.apply_choice(choice, w, cx);
                    }
                })
                .h(px(30.)),
            )),
        )
    }

    fn picker(
        &self,
        field: Field,
        caption: String,
        compact: bool,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Popover {
        let effort = field == Field::QuickEffort;
        let (id, selector, title, icon, width) = if effort {
            (
                "effort-options",
                "effort-trigger",
                "推理强度",
                &EFFORT_ICON,
                if compact { 88. } else { 108. },
            )
        } else {
            (
                "inference-options",
                "inference-trigger",
                "模型",
                &MODEL_ICON,
                if compact { 118. } else { 172. },
            )
        };
        let trigger = Button::new(selector)
            .ghost()
            .small()
            .compact()
            .disabled(disabled)
            .tooltip(format!("{title} · {caption}"))
            .when(!compact, |d| {
                d.child(img(Arc::clone(icon)).size(px(15.)).flex_none())
            })
            .child(
                div()
                    .debug_selector(|| selector.into())
                    .min_w_0()
                    .max_w(px(width))
                    .truncate()
                    .text_size(px(13.))
                    .text_color(rgb(0x4d4e59))
                    .child(caption),
            )
            .dropdown_caret(!disabled);
        let open = self.pending_choice.is_some() && self.section.trigger() == field;
        let entity = cx.weak_entity();
        Popover::new(id)
            .anchor(Corner::BottomLeft)
            .open(open)
            .trigger(trigger)
            .w(px(if effort { 224. } else { 342. }))
            .p(px(7.))
            .on_open_change(move |show, w, cx| {
                let _ = entity.update(cx, |s, cx| {
                    if *show && !disabled {
                        s.notice.clear();
                        s.catalog.discard();
                        s.section = field;
                        s.pending_choice = Some(s.selection());
                        s.manual_model.update(cx, |v, cx| v.set_value("", w, cx));
                    } else if s.section.trigger() == field {
                        s.pending_choice = None;
                        s.catalog.discard();
                    } else {
                        return;
                    }
                    s.load_catalog(false, cx);
                    cx.notify();
                });
            })
            .when(open, |p| p.child(self.inference_panel(cx)))
    }

    pub(super) fn inference_bar(&self, bar: Div, compact: bool, cx: &Context<Self>) -> Div {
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
        let active = self.active_catalog();
        let locked = self.running()
            || self.collaboration.active().is_some()
            || self
                .current
                .is_some_and(|i| self.state.threads[i].queued > 0);
        let caption = if active.is_some_and(|entry| entry.loading) && choice.model.is_empty() {
            "读取模型…".into()
        } else if let Some(entry) = active {
            model_caption(&entry.data, &choice)
        } else if choice.model.is_empty() {
            "选择模型".into()
        } else {
            choice.model.clone()
        };
        let bar = bar.child(self.picker(Field::QuickModel, caption, compact, locked, cx));
        if engine != Engine::Codex {
            return bar;
        }
        let available = active.is_some_and(|entry| !effort_levels(&entry.data, &choice).is_empty());
        let caption = active
            .and_then(|entry| resolved_effort(&entry.data, &choice))
            .map(effort_label)
            .unwrap_or_else(|| "默认强度".into());
        bar.child(self.picker(
            Field::QuickEffort,
            caption,
            compact,
            locked || !available,
            cx,
        ))
    }
}

#[cfg(test)]
mod caption_tests {
    use super::{
        Inference, ModelCatalog, effort_for_model, effort_label, effort_levels, model_caption,
        resolved_effort,
    };
    use agent_adapter::ModelOption;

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
            model_caption(&data, &Inference::default()),
            "Loopback · GPT-5"
        );
        assert_eq!(resolved_effort(&data, &Inference::default()), Some("high"));
        let choice = Inference {
            provider: Some("openai".into()),
            model: "GPT-5".into(),
            effort: Some("low".into()),
        };
        assert_eq!(model_caption(&data, &choice), "GPT-5");
        assert_eq!(resolved_effort(&data, &choice), Some("low"));
    }

    #[test]
    fn switching_models_preserves_supported_effort_and_falls_back_to_the_new_default() {
        let data = ModelCatalog {
            configured_model: Some("first".into()),
            configured_effort: Some("high".into()),
            options: vec![ModelOption {
                id: "second".into(),
                efforts: vec!["medium".into(), "high".into()],
                default_effort: Some("medium".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut choice = Inference::default();
        assert_eq!(
            effort_for_model(&data, &choice, "second").as_deref(),
            Some("high")
        );
        choice.effort = Some("xhigh".into());
        assert_eq!(
            effort_for_model(&data, &choice, "second").as_deref(),
            Some("medium")
        );
        assert_eq!(effort_for_model(&data, &choice, "unknown"), None);
    }

    #[test]
    fn show_original_effort_labels_and_respect_model_capabilities() {
        assert_eq!(effort_label("minimal"), "最小 · minimal");
        assert_eq!(effort_label("xhigh"), "超高 · xhigh");
        assert_eq!(effort_label("ultra"), "极高 · ultra");
        assert_eq!(effort_label("other"), "other");
        let data = ModelCatalog {
            options: vec![ModelOption {
                id: "fixed".into(),
                is_default: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(effort_levels(&data, &Inference::default()).is_empty());
        let custom = Inference {
            model: "custom".into(),
            ..Default::default()
        };
        assert_eq!(
            effort_levels(&data, &custom),
            ["low", "medium", "high", "xhigh"]
        );
    }
}
