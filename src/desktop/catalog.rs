//! The model button reflects the active connection even while a different
//! provider is loading in the popover. A failed preview must be reversible.
use super::*;
use agent_adapter::ModelCatalog;
use tokio::task::AbortHandle;

#[derive(Clone, PartialEq, Eq)]
struct Source {
    root: PathBuf,
    bin: String,
    provider: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Issue {
    Program,
    SignIn,
    List,
}
impl Issue {
    pub(super) fn hint(self) -> &'static str {
        match self {
            Self::Program => "无法启动 Codex，请在引擎设置中选择程序后重试。",
            Self::SignIn => "请先登录本机 Codex，再点重试。也可以切换提供商。",
            Self::List => "无法读取模型列表，可重试或输入已知的模型 ID。",
        }
    }
    pub(super) fn blocks_send(self) -> bool {
        self != Self::List
    }
}

#[derive(Default)]
pub(super) struct Entry {
    source: Option<Source>,
    request: u64,
    abort: Option<AbortHandle>,
    pub(super) loading: bool,
    pub(super) data: ModelCatalog,
    pub(super) issue: Option<Issue>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(task) = self.abort.take() {
            task.abort();
        }
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    pub(super) active: Entry,
    preview: Option<Entry>,
    sequence: u64,
}

impl Catalog {
    pub(super) fn view(&self) -> &Entry {
        self.preview.as_ref().unwrap_or(&self.active)
    }

    pub(super) fn discard(&mut self) {
        self.preview = None;
    }

    pub(super) fn apply(&mut self) {
        if let Some(preview) = self.preview.take() {
            self.active = preview;
        }
    }

    fn begin(&mut self, source: &Source, preview: bool, force: bool) -> Option<&mut Entry> {
        if !preview {
            self.discard();
        }
        let target = if preview {
            self.preview.get_or_insert_with(Entry::default)
        } else {
            &mut self.active
        };
        if target.source.as_ref() == Some(source) {
            if !force {
                return None;
            }
            if let Some(old) = target.abort.take() {
                old.abort();
            }
        } else {
            *target = Entry::default();
            target.source = Some(source.clone());
        }
        self.sequence += 1;
        target.loading = true;
        target.request = self.sequence;
        Some(target)
    }

    fn finish(&mut self, request: u64, response: Result<ModelCatalog>) -> bool {
        let Some(entry) = std::iter::once(&mut self.active)
            .chain(self.preview.iter_mut())
            .find(|e| e.request == request && e.loading)
        else {
            return false;
        };
        entry.loading = false;
        entry.abort = None;
        match response {
            Ok(data) => {
                entry.issue = data.login_required.then_some(Issue::SignIn);
                entry.data = data;
            }
            Err(err) => {
                let unavailable = err.downcast_ref::<std::io::Error>().is_some_and(|e| {
                    matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    )
                }) || entry
                    .source
                    .as_ref()
                    .is_some_and(|s| !s.bin.is_empty() && !std::path::Path::new(&s.bin).is_file());
                entry.issue = Some(if unavailable {
                    Issue::Program
                } else {
                    Issue::List
                });
            }
        }
        true
    }

    // Provider names belong to the project and CLI. Model metadata and
    // reasoning levels must always come from the selected provider.
    pub(super) fn providers(&self) -> &ModelCatalog {
        let view = self.view();
        if view.data.providers.is_empty()
            && matches!((&view.source, &self.active.source), (Some(a), Some(b)) if a.root == b.root && a.bin == b.bin)
        {
            &self.active.data
        } else {
            &view.data
        }
    }
}

impl Desk {
    fn source(&self, choice: &Inference) -> Source {
        Source {
            root: self.state.root.clone(),
            bin: self.model().bin.clone(),
            provider: choice.provider.clone(),
        }
    }

    pub(super) fn active_catalog(&self) -> Option<&Entry> {
        let entry = &self.catalog.active;
        if self.model().engine != Engine::Codex {
            return None;
        }
        entry
            .source
            .as_ref()
            .is_none_or(|s| s == &self.source(&self.selection()))
            .then_some(entry)
    }

    pub(super) fn load_catalog(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.view != Page::Chat || self.model().engine != Engine::Codex {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let active = self.selection();
        let choice = self.pending_choice.as_ref().unwrap_or(&active);
        let source = self.source(choice);
        let Some(slot) = self
            .catalog
            .begin(&source, choice.provider != active.provider, force)
        else {
            return;
        };
        let request = slot.request;
        let host = self.host.clone();
        let task = runtime.spawn(async move {
            host.codex_models(&source.root, &source.bin, source.provider.as_deref())
                .await
        });
        slot.abort = Some(task.abort_handle());
        cx.spawn(async move |weak, cx| {
            let result = task.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = weak.update(cx, |d, cx| {
                if d.catalog.finish(request, result) {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, Issue, ModelCatalog, Source};

    fn source(provider: &str) -> Source {
        Source {
            root: "project".into(),
            bin: String::new(),
            provider: Some(provider.into()),
        }
    }

    fn options(provider: &str, model: &str) -> ModelCatalog {
        ModelCatalog {
            providers: vec![
                ("first".into(), "Primary".into()),
                ("second".into(), "Secondary".into()),
            ],
            default_provider: Some(provider.into()),
            configured_model: Some(model.into()),
            ..Default::default()
        }
    }

    #[test]
    fn preview_failure_keeps_the_original_provider_and_ignores_late_responses() {
        let mut c = Catalog::default();
        let a = c.begin(&source("first"), false, false).unwrap().request;
        assert!(c.finish(a, Ok(options("first", "original"))));
        let stale = c.begin(&source("second"), true, false).unwrap().request;
        let reload = c.begin(&source("second"), true, true).unwrap().request;
        assert!(!c.finish(stale, Ok(options("second", "stale"))));
        assert!(c.finish(reload, Err(anyhow::anyhow!("timeout"))));
        assert_eq!(c.view().issue, Some(Issue::List));
        assert_eq!(c.providers().providers.len(), 2);
        assert!(c.view().data.default_model().is_none());
        assert_eq!(c.active.data.default_model(), Some("original"));
        let canceled = c.begin(&source("second"), true, true).unwrap().request;
        c.discard();
        assert!(!c.finish(canceled, Ok(options("second", "discarded"))));
        assert_eq!(c.view().data.default_model(), Some("original"));
        let approved = c.begin(&source("second"), true, false).unwrap().request;
        assert!(c.finish(approved, Ok(options("second", "next"))));
        assert_eq!(c.active.data.default_model(), Some("original"));
        c.apply();
        assert_eq!(c.active.data.default_model(), Some("next"));
    }

    #[test]
    fn project_and_program_changes_must_not_reuse_other_catalogs() {
        let mut c = Catalog::default();
        let a = c.begin(&source("first"), false, false).unwrap().request;
        assert!(c.finish(a, Ok(options("first", "original"))));
        for next in [
            Source {
                root: "other".into(),
                ..source("second")
            },
            Source {
                bin: "different".into(),
                ..source("second")
            },
        ] {
            c.begin(&next, true, false).unwrap();
            assert!(c.providers().providers.is_empty());
            assert!(c.view().data.options.is_empty());
        }
        let refresh = c.begin(&source("first"), false, true).unwrap().request;
        assert!(c.finish(
            refresh,
            Err(std::io::Error::from(std::io::ErrorKind::NotFound).into())
        ));
        assert_eq!(c.active.issue, Some(Issue::Program));
        let retry = c.begin(&source("first"), false, true).unwrap().request;
        assert!(c.finish(
            retry,
            Ok(ModelCatalog {
                login_required: true,
                ..Default::default()
            })
        ));
        assert_eq!(c.active.issue, Some(Issue::SignIn));
        let signed_in = c.begin(&source("first"), false, true).unwrap().request;
        assert!(c.finish(signed_in, Ok(options("first", "recovered"))));
        assert_eq!(c.active.issue, None);
        assert_eq!(c.active.data.default_model(), Some("recovered"));
    }
}
