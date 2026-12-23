//! Composer controls. The catalog is scoped to a project and Codex executable.
use super::*;
use agent_adapter::ModelCatalog;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    popover::Popover,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Picker {
    Model,
    Effort,
}

#[derive(Default)]
pub(super) struct Catalog {
    source: Option<(PathBuf, String)>,
    generation: u64,
    loading: bool,
    error: Option<String>,
    pub(super) data: ModelCatalog,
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

impl Desk {
    pub(super) fn selection(&self) -> Inference {
        if self.current.is_none()
            && let Some(choice) = &self.state.chat_choice
        {
            return choice.clone();
        }
        self.model().inference()
    }
    pub(super) fn load_catalog(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.view != Page::Chat || self.model().engine != Engine::Codex {
            return;
        }
        let bin = &self.model().bin;
        let root = &self.state.root;
        if !force
            && self
                .catalog
                .source
                .as_ref()
                .is_some_and(|(path, exe)| path == root && exe == bin)
        {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let host = self.host.clone();
        let (root, bin) = (root.clone(), bin.clone());
        let generation = self.catalog.generation + 1;
        self.catalog = Catalog {
            source: Some((root.clone(), bin.clone())),
            generation,
            loading: true,
            ..Default::default()
        };
        let task = runtime.spawn(async move { host.codex_models(&root, &bin).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |d, cx| {
                if d.catalog.generation != generation {
                    return;
                }
                d.catalog.loading = false;
                match result {
                    Ok(Ok(data)) => d.catalog.data = data,
                    Ok(Err(e)) => d.catalog.error = Some(e.to_string()),
                    Err(e) => d.catalog.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn selected_id_or_default(&self, choice: &Inference) -> String {
        if !choice.model.is_empty() || self.model().engine != Engine::Codex {
            return choice.model.clone();
        }
        self.catalog
            .data
            .default_model()
            .unwrap_or_default()
            .to_string()
    }
    fn active_effort(&self, choice: &Inference) -> Option<String> {
        let catalog = &self.catalog.data;
        let entry = catalog.find(&choice.model);
        choice
            .effort
            .clone()
            .or_else(|| {
                catalog
                    .configured_effort
                    .clone()
                    .filter(|e| entry.is_none_or(|m| m.efforts.contains(e)))
            })
            .or_else(|| entry.and_then(|m| m.default_effort.clone()))
    }
    pub(super) fn codex_defaults(&self) -> Option<Inference> {
        // A resumed Codex thread can retain its previous turn's overrides.
        // Send the resolved defaults explicitly when the user requests a reset.
        Some(Inference {
            model: self.catalog.data.default_model()?.to_owned(),
            effort: self.active_effort(&Inference::default()),
        })
    }
    pub(super) fn choose_model(&self, id: String) -> Inference {
        let old = self.selection();
        if id == old.model {
            return old;
        }
        let effort = if self.model().engine == Engine::Codex {
            self.catalog.data.find(&id).and_then(|m| {
                old.effort
                    .filter(|e| m.efforts.contains(e))
                    .or_else(|| m.default_effort.clone())
            })
        } else {
            None
        };
        Inference { model: id, effort }
    }
    pub(super) fn save_choice(&mut self, choice: Inference) -> Result<()> {
        let engine = self.model().engine;
        choice.validate(engine)?;
        if let Some(e) = &choice.effort
            && engine == Engine::Codex
            && let Some(entry) = self.catalog.data.find(&choice.model)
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
    fn apply_choice(&mut self, choice: Inference, w: &mut Window, cx: &mut Context<Self>) {
        match self.save_choice(choice) {
            Ok(()) => {
                self.picker = None;
                self.composer.update(cx, |s, cx| s.focus(w, cx));
            }
            Err(e) => self.notice = e.to_string(),
        }
    }
    fn picker_option(
        &self,
        id: String,
        text: String,
        checked: bool,
        choice: Inference,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        btn(id, text, None, checked, cx, move |s, w, cx| {
            s.apply_choice(choice.clone(), w, cx)
        })
        .w_full()
        .child(gap())
        .when(checked, |d| d.child(symbol(I::Check)))
    }
    fn picker_body(&self, kind: Picker, cx: &Context<Self>) -> Div {
        let models = kind == Picker::Model;
        let codex = self.model().engine == Engine::Codex;
        let data = &self.catalog.data;
        let choice = self.selection();
        let current = self.selected_id_or_default(&choice);
        let mut title = row()
            .px_2()
            .h(px(32.))
            .child(label(if !models {
                "推理深度".to_owned()
            } else if codex && data.options.len() > 8 {
                format!("选择模型 · {} 个可用", data.options.len())
            } else {
                "选择模型".to_owned()
            }))
            .child(gap());
        if codex {
            title = title.child(
                btn(
                    "refresh-models",
                    if self.catalog.loading {
                        "读取中…"
                    } else {
                        "刷新"
                    },
                    None,
                    false,
                    cx,
                    |s, _, cx| {
                        if !s.catalog.loading {
                            s.load_catalog(true, cx);
                        }
                    },
                )
                .text_size(px(12.))
                .text_color(rgb(MUTED)),
            );
        }
        let mut body = col()
            .gap_1()
            .text_size(px(13.))
            .text_color(rgb(INK))
            .child(title);
        if codex && let Some(err) = &self.catalog.error {
            body = body.child(
                label(format!("模型列表暂不可用 · {err}"))
                    .px_2()
                    .max_h(px(55.))
                    .overflow_hidden(),
            );
        }
        let mut options = col()
            .id(if models {
                "model-options"
            } else {
                "effort-options"
            })
            .max_h(px(280.))
            .overflow_y_scroll()
            .gap(px(1.));
        if models {
            let mut entries: Vec<(String, String)> = if codex {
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
                let selected = entries
                    .iter()
                    .position(|(id, _)| id == &current)
                    .map(|i| entries.remove(i))
                    .unwrap_or_else(|| (current.clone(), current.clone()));
                entries.insert(0, selected);
            }
            let mut seen = std::collections::HashSet::new();
            for (i, (id, name)) in entries.into_iter().enumerate() {
                if seen.insert(id.clone()) {
                    options = options.child(self.picker_option(
                        format!("model-{i}"),
                        name,
                        id == current,
                        self.choose_model(id),
                        cx,
                    ));
                }
            }
            body = body.child(options);
            let manual = self.manual_model.clone();
            body = body.child(
                row()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(RULE))
                    .child(div().flex_1().min_w_0().child(Input::new(&manual)))
                    .child(btn(
                        "custom-model",
                        "使用",
                        None,
                        false,
                        cx,
                        move |s, w, cx| {
                            let id = manual.read(cx).value().trim().to_owned();
                            if id.is_empty() {
                                s.notice = "请输入模型 ID".into();
                                return;
                            }
                            s.apply_choice(s.choose_model(id), w, cx);
                        },
                    )),
            );
            if codex
                && choice != Inference::default()
                && let Some(defaults) = self.codex_defaults()
                && defaults != choice
            {
                body = body.child(
                    btn(
                        "reset-codex",
                        "恢复 Codex 默认值",
                        None,
                        false,
                        cx,
                        move |s, w, cx| s.apply_choice(defaults.clone(), w, cx),
                    )
                    .text_color(rgb(MUTED))
                    .text_size(px(12.)),
                );
            }
        } else if let Some(model) = data.find(&choice.model)
            && !model.efforts.is_empty()
        {
            let active = self.active_effort(&choice);
            for (i, e) in model.efforts.iter().enumerate() {
                let caption = if model.default_effort.as_ref() == Some(e) {
                    format!("{}   ·   默认", effort_name(e))
                } else {
                    effort_name(e).to_owned()
                };
                let selected = active.as_ref() == Some(e);
                let next = Inference {
                    model: current.clone(),
                    effort: Some(e.clone()),
                };
                options = options.child(self.picker_option(
                    format!("effort-{i}"),
                    caption,
                    selected,
                    next,
                    cx,
                ));
            }
            body = body.child(options);
        } else if !self.catalog.loading {
            body = body
                .child(label("这个模型没有提供可选的推理档位。").px_2().py_1())
                .child(btn(
                    "switch-model",
                    "选择其他模型",
                    None,
                    false,
                    cx,
                    |s, _, _| s.picker = Some(Picker::Model),
                ));
        }
        body
    }
    fn selector(&self, kind: Picker, caption: String, cx: &Context<Self>) -> Popover {
        let models = kind == Picker::Model;
        let id = if models { "chat-model" } else { "chat-effort" };
        let trigger = Button::new(id)
            .ghost()
            .small()
            .compact()
            .child(
                div()
                    .min_w_0()
                    .max_w(px(if models { 150. } else { 112. }))
                    .truncate()
                    .text_color(rgb(INK))
                    .text_size(px(12.))
                    .child(caption),
            )
            .dropdown_caret(true);
        let open = self.picker == Some(kind);
        let entity = cx.weak_entity();
        Popover::new(if models {
            "model-choices"
        } else {
            "effort-choices"
        })
        .anchor(Corner::BottomLeft)
        .open(open)
        .trigger(trigger)
        .w(px(if models { 286. } else { 210. }))
        .p(px(6.))
        .on_open_change(move |show, w, cx| {
            let _ = entity.update(cx, |s, cx| {
                if *show && !s.running() {
                    s.pick = false;
                    s.picker = Some(kind);
                    s.load_catalog(false, cx);
                    if models {
                        s.manual_model.update(cx, |v, cx| v.set_value("", w, cx));
                    }
                } else if s.picker == Some(kind) {
                    s.picker = None;
                }
                cx.notify();
            });
        })
        .when(open, |p| p.child(self.picker_body(kind, cx)))
    }
    pub(super) fn inference_bar(&self, mut bar: Div, cx: &Context<Self>) -> Div {
        let engine = self.model().engine;
        if !matches!(engine, Engine::Codex | Engine::Http) {
            return bar;
        }
        let choice = self.selection();
        let mut name = self.selected_id_or_default(&choice);
        if engine == Engine::Codex
            && let Some(model) = self.catalog.data.find(&choice.model)
        {
            name = model.name.clone();
        }
        if name.is_empty() {
            name = "选择模型".to_owned();
        }
        let effort = self.active_effort(&choice);
        let depth = format!(
            "推理 · {}",
            effort_name(effort.as_deref().unwrap_or("默认"))
        );
        if self.running() {
            bar = bar.child(label(name).max_w(px(144.)).truncate().px_1());
            if engine == Engine::Codex {
                bar = bar.child(label(depth));
            }
        } else {
            bar = bar.child(self.selector(Picker::Model, name, cx));
            if engine == Engine::Codex {
                bar = bar.child(self.selector(Picker::Effort, depth, cx));
            }
        }
        bar
    }
}
