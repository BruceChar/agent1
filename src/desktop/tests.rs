use super::{Desk, Page, Profile, Result, Root, Theme, ThemeMode, Workbench, Workspace};
use agent_adapter::ModelOption;
use agent_one::domain::Inference;
use agent_one::store::Store;
use gpui::{AppContext, TestAppContext, px};
use rusqlite::Connection;

#[test]
fn render_native_workspace_and_switch_projects() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("one");
    let second = temp.path().join("two");
    std::fs::create_dir(&project)?;
    std::fs::create_dir(&second)?;
    std::fs::write(project.join("reference.md"), "sample")?;
    let host = Workbench::new(Store::new(Connection::open_in_memory()?)?, vec![]);
    let pid = host.add_project(&project)?;
    let sid = host.create_native(&pid, &Profile::default())?;
    let initial = host.project_path(&pid)?;
    let mut app = TestAppContext::single();
    app.update(|cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Light, None, cx);
    });
    let mut client = None;
    let window = app.add_window(|w, cx| {
        let state = Workspace {
            root: initial.clone(),
            ..Workspace::default()
        };
        let desk = cx.new(|cx| Desk::new(host.clone(), temp.path().into(), state, w, cx));
        client = Some(desk.clone());
        Root::new(desk, w, cx)
    });
    let window: gpui::AnyWindowHandle = window.into();
    let desk = client.unwrap();
    for page in [
        Page::Chat,
        Page::Bots,
        Page::Skills,
        Page::Mcp,
        Page::Jobs,
        Page::Model,
        Page::Tool,
    ] {
        window.update(&mut app, |_, win, cx| {
            desk.update(cx, |d, cx| {
                if matches!(page, Page::Tool | Page::Model) {
                    d.edit(page, None, win, cx);
                } else {
                    d.go(page);
                }
                assert_eq!(d.view, page);
                cx.notify();
            });
            win.draw(cx).clear();
        })?;
    }
    window.update(&mut app, |_, w, cx| {
        desk.update(cx, |d, cx| {
            d.sync_view(None).unwrap();
            assert!(!d.explorer.visible);
            assert_eq!(d.rail(px(1280.), true), Some(px(274.)));
            assert_eq!(d.rail(px(780.), true), None);
            assert_eq!(d.rail(px(780.), false), Some(px(274.)));
            assert!(d.state.threads[0].updated > 0);
            d.catalog.active.data.options = vec![
                ModelOption {
                    id: "full".into(),
                    efforts: vec!["low".into(), "high".into()],
                    default_effort: Some("low".into()),
                    is_default: true,
                    ..Default::default()
                },
                ModelOption {
                    id: "lite".into(),
                    efforts: vec!["low".into()],
                    default_effort: Some("low".into()),
                    ..Default::default()
                },
            ];
            let high = Inference {
                provider: None,
                model: "full".into(),
                effort: Some("high".into()),
            };
            d.save_choice(high.clone()).unwrap();
            assert_eq!(host.settings().unwrap().chat_choice, Some(high.clone()));
            assert_eq!(
                host.settings().unwrap().model.inference(),
                Inference::default()
            );
            d.open(Some(0), w, cx);
            assert_eq!(d.selected_id().as_ref(), Some(&sid));
            assert_eq!(d.selection(), Inference::default());
            d.composer.update(cx, |s, cx| s.set_value("草稿", w, cx));
            d.explorer.refs.push("reference.md".to_owned());
            d.save_choice(high.clone()).unwrap();
            let lite = d.choose_model("lite".into());
            assert_eq!(lite.effort.as_deref(), Some("low"));
            assert!(
                d.save_choice(Inference {
                    model: "lite".into(),
                    ..high.clone()
                })
                .is_err()
            );
            assert_eq!(d.selection(), high);
            d.save_choice(lite.clone()).unwrap();
            assert_eq!(d.selected_id(), Some(sid));
            assert_eq!(d.explorer.refs, ["reference.md"]);
            assert_eq!(d.composer.read(cx).value().as_ref(), "草稿");
            d.switch_root(second.clone(), w, cx);
            assert_eq!(d.selection(), high);
            assert_eq!(d.state.root, second.canonicalize().unwrap());
            assert!(d.current.is_none() && d.explorer.refs.is_empty());
            assert!(d.composer.read(cx).value().is_empty());
            assert_eq!(d.groups(cx).len(), 2);
            d.nav.searching = true;
            d.nav
                .filter
                .update(cx, |input, cx| input.set_value("ONE", w, cx));
            assert_eq!(d.groups(cx), vec![(initial.clone(), vec![0])]);
            d.nav
                .filter
                .update(cx, |input, cx| input.set_value("不存在的标题", w, cx));
            assert!(d.groups(cx).is_empty());
            d.travel(false, w, cx);
            assert!(!d.nav.searching);
            assert_eq!(d.composer.read(cx).value().as_ref(), "草稿");
            d.travel(true, w, cx);
            assert_eq!(d.state.root, second.canonicalize().unwrap());
            assert!(d.current.is_none());
            d.travel(false, w, cx);
            assert_eq!(d.state.root, initial);
            assert_eq!(d.selection(), lite);
            let defaults = d.codex_defaults().unwrap();
            assert_eq!(defaults.model, "full");
            assert_eq!(defaults.effort.as_deref(), Some("low"));
            d.save_choice(defaults.clone()).unwrap();
            assert_eq!(d.selection(), defaults);
            d.catalog.active.data.configured_effort = Some("high".into());
            assert_eq!(d.codex_defaults(), Some(high.clone()));
            assert_eq!(host.settings().unwrap().chat_choice, Some(high));
            assert_eq!(d.explorer.refs, ["reference.md"]);
            assert_eq!(d.composer.read(cx).value().as_ref(), "草稿");
            d.show_files();
            assert!(d.explorer.visible);
            d.explorer.visible = false;
            cx.notify();
        });
        w.draw(cx).clear();
    })?;
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    for (key, sidebar, search, new) in [
        ("k", true, true, false),
        ("escape", true, false, false),
        ("b", false, false, false),
        ("b", true, false, false),
        ("n", true, false, true),
    ] {
        let shortcut = if key == "escape" {
            key.to_owned()
        } else {
            format!("{modifier}-{key}")
        };
        app.simulate_keystrokes(window, &shortcut);
        window.update(&mut app, |_, w, cx| {
            desk.update(cx, |d, cx| {
                assert_eq!(d.sidebar, sidebar, "{shortcut}");
                assert_eq!(d.nav.searching, search, "{shortcut}");
                assert_eq!(d.current.is_none(), new, "{shortcut}");
                if new {
                    d.travel(false, w, cx);
                    assert_eq!(d.explorer.refs, ["reference.md"]);
                    assert_eq!(d.composer.read(cx).value().as_ref(), "草稿");
                }
            });
            w.draw(cx).clear();
        })?;
    }
    // Exercise the actual keyboard routing through GPUI and the input widget.
    app.simulate_keystrokes(window, &format!("{modifier}-n"));
    for (input, keys, expected) in [
        ("@", "down tab", "@会议助手 "),
        ("起草 /p", "enter", "起草 /plan "),
        ("$meet", "tab", "$meeting-notes "),
        ("$meet", "escape", "$meet"),
    ] {
        window.update(&mut app, |_, w, cx| {
            desk.update(cx, |d, cx| {
                d.composer.update(cx, |v, cx| {
                    v.set_value("", w, cx);
                    v.focus(w, cx);
                });
                cx.notify();
            });
            w.draw(cx).clear();
        })?;
        app.simulate_input(window, input);
        window.update(&mut app, |_, w, cx| {
            desk.update(cx, |d, cx| {
                assert!(
                    d.completion_menu(cx).is_some(),
                    "missing {input} candidates"
                );
            });
            w.draw(cx).clear();
        })?;
        app.simulate_keystrokes(window, keys);
        window.update(&mut app, |_, w, cx| {
            desk.update(cx, |d, cx| {
                assert_eq!(d.composer.read(cx).value().as_ref(), expected, "{keys}");
                assert!(d.current.is_none());
                assert!(d.completion_menu(cx).is_none());
            });
            w.draw(cx).clear();
        })?;
    }
    let outside = temp.path().join("outside.md");
    std::fs::write(&outside, "from outside")?;
    window.update(&mut app, |_, w, cx| {
        desk.update(cx, |d, cx| {
            let inside = project.join("reference.md");
            d.attach_paths(vec![inside.clone(), outside.clone(), inside])
                .unwrap();
            assert_eq!(d.explorer.refs, ["reference.md"]);
            assert_eq!(d.picked, [outside.canonicalize().unwrap()]);
            assert!(d.attach_paths(vec![project.clone()]).is_err());
            d.switch_root(second.clone(), w, cx);
            assert!(d.picked.is_empty() && d.explorer.refs.is_empty());
            d.travel(false, w, cx);
            assert_eq!(d.explorer.refs, ["reference.md"]);
            assert_eq!(d.picked, [outside.canonicalize().unwrap()]);
            let restored = d.composer.read(cx);
            assert_eq!(restored.cursor(), restored.value().len());
            let before = host.threads(None).unwrap().len();
            for issue in [
                super::catalog::Issue::Program,
                super::catalog::Issue::SignIn,
            ] {
                d.catalog.active.issue = Some(issue);
                d.send(w, cx);
                assert_eq!(d.notice, issue.hint());
                assert_eq!(d.composer.read(cx).value().as_ref(), "$meet");
                assert_eq!(d.explorer.refs, ["reference.md"]);
                assert_eq!(d.picked, [outside.canonicalize().unwrap()]);
                assert!(d.current.is_none());
                assert_eq!(host.threads(None).unwrap().len(), before);
            }
            d.catalog.active.issue = None;
            d.composer
                .update(cx, |v, cx| v.set_value("@研究助手 ", w, cx));
            d.edit(Page::Tool, None, w, cx);
            assert_eq!(d.form.as_ref().unwrap().bot, 2);
            assert_eq!(d.bot, 0);
        });
        w.draw(cx).clear();
    })?;
    app.quit();
    Ok(())
}

pub(super) fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    cx.update(|w, app| w.draw(app).clear());
    let rect = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_mouse_move(rect.center(), None, gpui::Modifiers::default());
    cx.simulate_click(rect.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    cx.update(|w, app| w.draw(app).clear());
}

#[test]
fn use_composer_and_model_panel_by_mouse() -> Result<()> {
    use gpui::VisualTestContext;
    let temp = tempfile::tempdir()?;
    let host = Workbench::new(Store::new(Connection::open_in_memory()?)?, vec![]);
    let pid = host.add_project(temp.path())?;
    let root = host.project_path(&pid)?;
    let mut app = TestAppContext::single();
    app.update(|cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Light, None, cx);
    });
    let mut client = None;
    let window = app.add_window(|w, cx| {
        let state = Workspace {
            root,
            ..Workspace::default()
        };
        let desk = cx.new(|cx| Desk::new(host.clone(), temp.path().into(), state, w, cx));
        client = Some(desk.clone());
        Root::new(desk, w, cx)
    });
    let desk = client.unwrap();
    let mut ui = VisualTestContext::from_window(window.into(), &app);
    ui.update(|w, app| {
        desk.update(app, |d, cx| {
            d.sync_view(None).unwrap();
            d.catalog.active.data.providers = vec![
                ("local".into(), "本机".into()),
                ("lab".into(), "Lab".into()),
            ];
            d.catalog.active.data.default_provider = Some("local".into());
            d.catalog.active.data.options = vec![ModelOption {
                id: "primary".into(),
                name: "Primary".into(),
                default_effort: Some("low".into()),
                efforts: vec!["low".into(), "high".into()],
                is_default: true,
            }];
            d.composer.update(cx, |v, cx| v.focus(w, cx));
            cx.notify();
        });
        w.draw(app).clear();
    });
    ui.simulate_input("@");
    ui.update(|w, cx| w.draw(cx).clear());
    let input = ui.debug_bounds("composer").unwrap();
    let menu = ui.debug_bounds("command-menu").unwrap();
    assert!(
        menu.top() >= px(0.) && menu.bottom() <= input.top(),
        "{menu:?} {input:?}"
    );
    assert!(
        input.size.width <= px(774.) && input.size.height >= px(80.),
        "{input:?}"
    );
    click(&mut ui, "match-2");
    ui.update(|_, cx| {
        assert_eq!(
            desk.read(cx).composer.read(cx).value().as_ref(),
            "@研究助手 "
        )
    });
    click(&mut ui, "inference-trigger");
    click(&mut ui, "provider-settings");
    let provider = ui.debug_bounds("section-模型提供商").unwrap();
    let model = ui.debug_bounds("section-模型").unwrap();
    let effort = ui.debug_bounds("section-推理等级").unwrap();
    assert!(provider.bottom() <= model.top() && model.bottom() <= effort.top());
    assert_eq!(provider.left(), effort.left());
    click(&mut ui, "section-模型提供商");
    click(&mut ui, "provider-1");
    click(&mut ui, "model-0");
    click(&mut ui, "level-1");
    assert!(host.settings()?.chat_choice.is_none());
    click(&mut ui, "submit");
    let choice = Inference {
        provider: Some("lab".into()),
        model: "primary".into(),
        effort: Some("high".into()),
    };
    assert_eq!(host.settings()?.chat_choice, Some(choice.clone()));
    ui.update(|_, cx| {
        assert!(
            desk.read(cx).pending_choice.is_none(),
            "apply did not close"
        )
    });
    click(&mut ui, "inference-trigger");
    ui.update(|_, cx| {
        assert_eq!(
            desk.read(cx).pending_choice.as_ref(),
            Some(&choice),
            "reopen after apply"
        )
    });
    click(&mut ui, "provider-settings");
    click(&mut ui, "section-推理等级");
    click(&mut ui, "level-0");
    ui.update(|_, cx| {
        assert_eq!(
            desk.read(cx)
                .pending_choice
                .as_ref()
                .and_then(|c| c.effort.as_deref()),
            Some("low"),
            "preview"
        )
    });
    let outside = input.origin + gpui::point(px(28.), px(22.));
    ui.simulate_mouse_move(outside, None, gpui::Modifiers::default());
    ui.simulate_click(outside, gpui::Modifiers::default());
    ui.run_until_parked();
    ui.update(|w, cx| w.draw(cx).clear());
    ui.update(|_, cx| assert!(desk.read(cx).pending_choice.is_none()));
    // GPUI retains debug_bounds after removing an element. Its old position
    // must no longer respond to clicks, and reopening must show saved values.
    click(&mut ui, "level-0");
    ui.update(|_, cx| assert!(desk.read(cx).pending_choice.is_none()));
    ui.update(|_, cx| assert_eq!(desk.read(cx).view, Page::Chat));
    click(&mut ui, "inference-trigger");
    ui.update(|_, cx| assert_eq!(desk.read(cx).pending_choice.as_ref(), Some(&choice)));
    assert_eq!(host.settings()?.chat_choice, Some(choice));
    app.quit();
    Ok(())
}

// Run against the real store and GPUI window with no model connection.
fn with_answer(
    text: &str,
    check: impl FnOnce(&mut gpui::VisualTestContext, gpui::Entity<Desk>),
) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut store = Store::new(Connection::open_in_memory()?)?;
    let root = temp.path().canonicalize()?;
    let project = store.project(&root)?;
    let sid = store.create_native(&project, &Profile::default())?;
    let item = store.begin(&sid, "请对比这两条路线", &["spec.md".into()])?;
    if !text.is_empty() {
        store.event(
            &sid,
            &item,
            agent_adapter::Event::Text {
                item: "output".into(),
                text: text.into(),
                replace: false,
            },
        )?;
    }
    store.finish(&sid, &Ok(agent_adapter::Outcome::Cancelled))?;
    let host = Workbench::new(store, vec![]);
    with_session(&temp, host, sid, check)
}

pub(super) fn with_session(
    temp: &tempfile::TempDir,
    host: std::sync::Arc<Workbench>,
    sid: String,
    check: impl FnOnce(&mut gpui::VisualTestContext, gpui::Entity<Desk>),
) -> Result<()> {
    let root = temp.path().canonicalize()?;
    let mut app = TestAppContext::single();
    app.update(|cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Light, None, cx);
    });
    let mut client = None;
    let window = app.add_window(|w, cx| {
        let state = Workspace {
            root,
            ..Workspace::default()
        };
        let desk = cx.new(|cx| Desk::new(host, temp.path().into(), state, w, cx));
        client = Some(desk.clone());
        Root::new(desk, w, cx)
    });
    let desk = client.unwrap();
    let mut ui = gpui::VisualTestContext::from_window(window.into(), &app);
    ui.update(|w, app| {
        desk.update(app, |d, cx| {
            d.sync_view(Some(sid)).unwrap();
            assert_eq!(d.current, Some(0));
            cx.notify();
        });
        w.draw(app).clear();
    });
    check(&mut ui, desk);
    app.quit();
    Ok(())
}

#[test]
fn separate_pickers_save_to_the_current_session_and_preserve_the_draft() -> Result<()> {
    with_answer("已完成", |ui, desk| {
        ui.update(|w, app| {
            desk.update(app, |d, cx| {
                d.catalog.active.data.options = vec![
                    ModelOption {
                        id: "primary".into(),
                        name: "Primary".into(),
                        efforts: vec!["low".into(), "xhigh".into()],
                        default_effort: Some("low".into()),
                        is_default: true,
                    },
                    ModelOption {
                        id: "lite".into(),
                        name: "Lite".into(),
                        efforts: vec!["medium".into()],
                        default_effort: Some("medium".into()),
                        ..Default::default()
                    },
                ];
                d.composer.update(cx, |v, cx| v.set_value("草稿", w, cx));
                cx.notify();
            });
            w.draw(app).clear();
        });
        let model = ui.debug_bounds("inference-trigger").unwrap();
        let effort = ui.debug_bounds("effort-trigger").unwrap();
        assert!(model.right() <= effort.left());
        assert_eq!(model.center().y, effort.center().y);
        click(ui, "effort-trigger");
        click(ui, "level-1");
        ui.update(|_, cx| {
            let d = desk.read(cx);
            assert!(d.pending_choice.is_none());
            assert_eq!(d.selection().model, "primary");
            assert_eq!(d.selection().effort.as_deref(), Some("xhigh"));
        });
        click(ui, "inference-trigger");
        click(ui, "model-1");
        ui.update(|_, cx| {
            let d = desk.read(cx);
            assert!(d.pending_choice.is_none());
            assert_eq!(d.selection().model, "lite");
            assert_eq!(d.selection().effort.as_deref(), Some("medium"));
            assert!(d.host.settings().unwrap().chat_choice.is_none());
            assert_eq!(d.composer.read(cx).value().as_ref(), "草稿");
        });
    })
}

#[test]
fn agent_one_logo_moves_to_the_title_when_the_sidebar_is_hidden() -> Result<()> {
    with_answer("你好", |ui, _| {
        let logo = ui.debug_bounds("agent-one-logo").expect("sidebar logo");
        assert!(logo.bottom() <= ui.debug_bounds("new").unwrap().top());
        click(ui, "sidebar");
        let compact = ui.debug_bounds("agent-one-logo").expect("title logo");
        assert!(compact.left() >= ui.debug_bounds("forward").unwrap().right());
        assert!(compact.bottom() <= logo.top());
    })
}

#[test]
fn copy_code_and_original_markdown_from_rendered_table_and_code() -> Result<()> {
    let source = "## 方案\n\n| 方案 | 延迟 |\n| --- | --- |\n| **A** | 5 ms |\n\n```rust\n    run(\"测试\");\n```\n";
    with_answer(source, |ui, _| {
        let table = ui.debug_bounds("answer-table").expect("rendered table");
        let code = ui.debug_bounds("copy-code-0-0").expect("code action");
        assert!(table.bottom() <= code.top());
        click(ui, "copy-code-0-0");
        ui.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "    run(\"测试\");"
            )
        });
        click(ui, "copy-0");
        ui.update(|_, cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), source));
    })
}

#[test]
fn edit_stopped_question_without_resending_or_overwriting_draft() -> Result<()> {
    with_answer("", |ui, desk| {
        click(ui, "edit-question-0");
        ui.update(|w, app| {
            desk.update(app, |d, cx| {
                assert_eq!(d.composer.read(cx).value().as_str(), "请对比这两条路线");
                assert!(d.explorer.refs.is_empty() && d.picked.is_empty());
                assert!(d.notice.contains("重新选择"));
                assert!(!d.running());
                assert_eq!(d.state.threads[0].turns.len(), 1);
                d.composer
                    .update(cx, |v, cx| v.set_value("保留草稿", w, cx));
            })
        });
        click(ui, "edit-question-0");
        ui.update(|w, app| {
            desk.update(app, |d, cx| {
                assert_eq!(d.composer.read(cx).value().as_str(), "保留草稿");
                d.composer.update(cx, |v, cx| v.set_value("", w, cx));
                d.explorer.refs.push("new.md".into());
            })
        });
        click(ui, "edit-question-0");
        ui.update(|_, app| {
            desk.update(app, |d, cx| {
                assert!(d.composer.read(cx).value().is_empty());
                assert_eq!(d.explorer.refs, ["new.md"]);
            })
        });
    })
}

#[test]
fn finish_follows_only_readers_at_the_bottom() -> Result<()> {
    with_answer(&"正文\n".repeat(140), |ui, desk| {
        for follow in [false, true] {
            ui.update(|w, app| {
                desk.update(app, |d, cx| {
                    let thread = &mut d.state.threads[0];
                    thread.running = true;
                    thread.turns[0].status = "执行中".into();
                    thread.turns[0].answer = "正文\n".repeat(80);
                    d.revision = d.host.revision().wrapping_sub(1);
                    cx.notify();
                });
                w.draw(app).clear();
                desk.update(app, |d, cx| {
                    let max = d.history.max_offset().height;
                    assert!(max > px(80.));
                    d.history
                        .set_offset(gpui::point(px(0.), if follow { -max } else { px(-80.) }));
                    d.refresh(cx);
                });
                w.draw(app).clear();
                desk.update(app, |d, _| {
                    let max = d.history.max_offset().height;
                    assert_eq!(d.history.offset().y, if follow { -max } else { px(-80.) });
                });
            });
        }
    })
}

#[test]
fn queue_remove_stop_resume_and_approve_by_mouse() -> Result<()> {
    use agent_adapter::{
        Adapter, AgentSession, Control, Descriptor, Emit, Event, OpenSession, Outcome,
    };
    use agent_one::scheduler::State;
    use async_trait::async_trait;
    use std::{sync::Arc, time::Duration};

    struct Fixture;
    #[async_trait]
    impl Adapter for Fixture {
        fn descriptor(&self) -> Descriptor {
            Descriptor {
                id: "fixture",
                name: "Fixture",
                model_selection: false,
                access: "none",
            }
        }
        async fn open(&self, _: OpenSession) -> Result<Box<dyn AgentSession>> {
            Ok(Box::new(Fixture))
        }
    }
    #[async_trait]
    impl AgentSession for Fixture {
        fn remote_id(&self) -> &str {
            "fixture"
        }
        async fn prompt(
            &mut self,
            text: String,
            rx: &mut tokio::sync::mpsc::Receiver<Control>,
            emit: Emit<'_>,
        ) -> Result<Outcome> {
            emit(Event::Permission {
                request: text,
                title: "test".into(),
                detail: "demo".into(),
                can_allow: true,
            })?;
            Ok(match rx.recv().await {
                Some(Control::Decide { allow: true, .. }) => Outcome::Completed,
                _ => Outcome::Cancelled,
            })
        }
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let _enter = rt.enter();
    let temp = tempfile::tempdir()?;
    let host = Workbench::new(
        Store::new(Connection::open_in_memory()?)?,
        vec![Arc::new(Fixture)],
    );
    let sid = host.create(&host.add_project(temp.path())?, "fixture", None)?;
    let first = host.send(sid.clone(), "first".into(), None)?.request_id;
    let wait = |key: &str| {
        rt.block_on(host.wait_request(&sid, key, Duration::from_secs(3)))
            .unwrap()
            .task
            .state
    };
    assert_eq!(wait(&first), State::Waiting);
    with_session(&temp, host.clone(), sid.clone(), |ui, desk| {
        let refresh = |ui: &mut gpui::VisualTestContext| {
            ui.update(|_, app| desk.update(app, |s, cx| s.refresh(cx)))
        };
        for text in ["remove this", "second"] {
            ui.update(|w, app| {
                desk.update(app, |s, cx| {
                    s.composer
                        .update(cx, |field, cx| field.set_value(text, w, cx));
                    cx.notify();
                })
            });
            click(ui, "queue-send");
        }
        assert_eq!(host.threads(None).unwrap()[0].queued, 2);
        click(ui, "queue-remove-0");
        let pending = host.threads(Some(&sid)).unwrap().remove(0).pending;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].text, "second");
        let second = &pending[0].request_id;
        click(ui, "stop");
        assert_eq!(wait(second), State::Paused);
        refresh(ui);
        click(ui, "queue-resume");
        assert_eq!(wait(second), State::Waiting);
        refresh(ui);
        click(ui, "approval-1-0-true");
        assert_eq!(wait(second), State::Completed);
        assert_eq!(wait(&first), State::Cancelled);
        assert_eq!(host.threads(None).unwrap()[0].queued, 0);
    })
}

#[test]
fn parallel_board_opens_and_validates_before_dispatch() -> Result<()> {
    with_answer("prior", |ui, desk| {
        click(ui, "Runs");
        click(ui, "run-launch");
        ui.update(|_, app| assert!(desk.read(app).notice.contains("输入")));
        click(ui, "run-review");
        click(ui, "run-parallel");
        click(ui, "new");
        click(ui, "Runs");
        assert!(ui.debug_bounds("run-launch").is_some());
    })
}

#[test]
fn fan_in_by_mouse_and_open_worker_conversation() -> Result<()> {
    use agent_adapter::{
        Adapter, AgentSession, Control, Descriptor, Emit, Event, OpenSession, Outcome,
    };
    use agent_one::orchestration::Phase;
    use async_trait::async_trait;
    use std::{sync::Arc, time::Duration};

    struct Fixture;
    #[async_trait]
    impl Adapter for Fixture {
        fn descriptor(&self) -> Descriptor {
            Descriptor {
                id: "codex",
                name: "Codex",
                model_selection: true,
                access: "none",
            }
        }
        async fn open(&self, _: OpenSession) -> Result<Box<dyn AgentSession>> {
            anyhow::bail!("unexpected writable session")
        }
        async fn open_configured(
            &self,
            _: OpenSession,
            read_only: bool,
        ) -> Result<Box<dyn AgentSession>> {
            assert!(read_only);
            Ok(Box::new(Fixture))
        }
    }
    #[async_trait]
    impl AgentSession for Fixture {
        fn remote_id(&self) -> &str {
            "fixture"
        }
        async fn prompt(
            &mut self,
            text: String,
            _: &mut tokio::sync::mpsc::Receiver<Control>,
            emit: Emit<'_>,
        ) -> Result<Outcome> {
            let answer = if text.contains("对照各项结果") {
                assert_eq!(text.matches("独立结论").count(), 2);
                "汇总完成"
            } else {
                "独立结论"
            };
            emit(Event::Text {
                item: "1".into(),
                text: answer.into(),
                replace: false,
            })?;
            Ok(Outcome::Completed)
        }
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let _enter = rt.enter();
    let temp = tempfile::tempdir()?;
    let host = Workbench::new(
        Store::new(Connection::open_in_memory()?)?,
        vec![Arc::new(Fixture)],
    );
    let project = host.add_project(temp.path())?;
    let sid = host.create_native(&project, &Profile::default())?;
    with_session(&temp, host.clone(), sid, |ui, desk| {
        let refresh = |ui: &mut gpui::VisualTestContext| {
            ui.update(|_, app| desk.update(app, |s, cx| s.refresh(cx)))
        };
        click(ui, "Runs");
        click(ui, "run-example");
        click(ui, "run-launch");
        let run = host.recent_runs(&project).unwrap().remove(0);
        let wait = || {
            rt.block_on(host.wait_run(&run.id, Duration::from_secs(4)))
                .unwrap()
        };
        assert_eq!(wait().state, Phase::Review);
        refresh(ui);
        click(ui, "run-pause");
        assert!(wait().paused);
        click(ui, "run-pause");
        click(ui, "run-confirm-2");
        let done = wait();
        assert_eq!(done.state, Phase::Completed);
        let final_task = done.steps[2].task.as_ref().unwrap();
        assert_eq!(final_task.answer, "汇总完成");
        refresh(ui);
        click(ui, "run-list");
        click(ui, "recent-run-0");
        click(ui, "run-open-2");
        ui.update(|_, app| {
            assert_eq!(desk.read(app).view, Page::Chat);
            assert_eq!(desk.read(app).selected_id().unwrap(), final_task.session);
        });
    })
}

#[test]
fn scheduled_receipt_survives_window_recreation() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut store = Store::new(Connection::open_in_memory()?)?;
    let sid = store.create_native(&store.project(temp.path())?, &Profile::default())?;
    let id = store.begin(&sid, "scheduled", &[])?;
    store.finish(&sid, &Ok(agent_adapter::Outcome::Completed))?;
    let state = Workspace {
        jobs: serde_json::from_value(serde_json::json!([{
            "name":"定时检查","bot":0,"prompt":"scheduled","time":"09:00","period":0,
            "active":false,"since":123,"status":"01/01 09:00 · 执行中",
            "receipt":{"session":sid,"request_id":id,"delivery":"admitted_submitted"}
        }]))?,
        ..Default::default()
    };
    store.save_settings(&state)?;
    assert!(store.settings()?.jobs[0].status.ends_with("执行中"));
    let host = Workbench::new(store, vec![]);
    with_session(&temp, host.clone(), sid, |ui, desk| {
        ui.update(|_, app| {
            desk.update(app, |s, _| {
                s.state = host.settings().unwrap();
                s.refresh_jobs();
                let state = host.settings().unwrap();
                assert!(state.jobs[0].status.ends_with("完成"));
                assert!(state.jobs[0].receipt.is_none());
                assert_eq!(state.jobs[0].since, 123);
            })
        })
    })
}

#[test]
fn edit_the_global_manager_and_create_a_specialist_by_mouse() -> Result<()> {
    with_answer("就绪", |ui, desk| {
        click(ui, "Bots");
        for (button, name, style) in [
            ("edit-0", "我的秘书", "简洁汇报，先给出结果"),
            ("add", "自动化测试员", "核对实际测试状态"),
        ] {
            click(ui, button);
            ui.update(|w, app| {
                desk.update(app, |s, cx| {
                    let fields = &s.form.as_ref().unwrap().fields;
                    fields[0].1.update(cx, |v, cx| v.set_value(name, w, cx));
                    fields[1].1.update(cx, |v, cx| v.set_value(style, w, cx));
                    cx.notify();
                })
            });
            click(ui, "submit");
        }
        ui.update(|_, app| {
            let saved = desk.read(app).host.settings().unwrap();
            assert_eq!(saved.bots[0].name, "我的秘书");
            assert_eq!(saved.bots[0].instructions, "简洁汇报，先给出结果");
            assert_eq!(saved.bots.last().unwrap().name, "自动化测试员");
        });
    })
}

#[test]
fn one_goal_runs_in_the_main_conversation() -> Result<()> {
    team_by_mouse(false)
}

#[test]
fn worktree_review_select_apply_and_undo_by_mouse() -> Result<()> {
    team_by_mouse(true)
}

fn team_by_mouse(writable: bool) -> Result<()> {
    use agent_adapter::{
        Adapter, AgentSession, Control, Descriptor, Emit, Event, OpenSession, Outcome,
    };
    use async_trait::async_trait;
    use std::{sync::Arc, time::Duration};
    struct Local(bool);
    #[async_trait]
    impl Adapter for Local {
        fn descriptor(&self) -> Descriptor {
            Descriptor {
                id: "codex",
                name: "Codex",
                model_selection: true,
                access: "none",
            }
        }
        async fn open(&self, _: OpenSession) -> Result<Box<dyn AgentSession>> {
            anyhow::bail!("unexpected write")
        }
        async fn open_configured(
            &self,
            input: OpenSession,
            ro: bool,
        ) -> Result<Box<dyn AgentSession>> {
            if !ro {
                assert!(self.0);
                std::fs::write(input.cwd.join("feature.txt"), "change\n")?;
            }
            Ok(Box::new(Local(self.0)))
        }
    }
    #[async_trait]
    impl AgentSession for Local {
        fn remote_id(&self) -> &str {
            "local"
        }
        async fn prompt(
            &mut self,
            text: String,
            rx: &mut tokio::sync::mpsc::Receiver<Control>,
            emit: Emit<'_>,
        ) -> Result<Outcome> {
            let answer = if text.contains("[team:plan]") {
                if self.0 {
                    r#"{"tasks":[{"agent":"A","prompt":"inspect","write":true}]}"#
                } else {
                    r#"{"tasks":[{"agent":"A","prompt":"inspect","write":true,"acceptance":"附证据"},{"agent":"B","prompt":"核对","after":["A"]}]}"#
                }
            } else if text.contains("[team:review]") {
                r#"{"tasks":[]}"#
            } else if text.contains("[team:verify]") {
                if self.0 {
                    r#"{"goal_passed":true,"reason":"已复核","checks":[{"step":1,"passed":true,"evidence":"成员已报告修改"}]}"#
                } else {
                    r#"{"goal_passed":true,"reason":"已复核","checks":[{"step":1,"passed":true,"evidence":"核查记录"},{"step":2,"passed":true,"evidence":"复核记录"}]}"#
                }
            } else if text.contains("[team:final]") {
                "最终答复"
            } else if text.contains("核对") {
                assert!(text.contains("独立结果"));
                "复核完成"
            } else {
                emit(Event::Text {
                    item: "progress".into(),
                    text: "正在检查项目配置".into(),
                    replace: false,
                })?;
                emit(Event::Activity {
                    item: "check".into(),
                    title: "运行检查".into(),
                    detail: String::new(),
                    status: "inProgress".into(),
                })?;
                emit(Event::ActivityDelta {
                    item: "check".into(),
                    detail: "本地检查已启动".into(),
                })?;
                emit(Event::Permission {
                    request: "req1".into(),
                    title: "tool".into(),
                    detail: "demo".into(),
                    can_allow: true,
                })?;
                assert!(
                    matches!(rx.recv().await, Some(Control::Decide{request,allow:true}) if request=="req1")
                );
                "独立结果"
            };
            emit(Event::Text {
                item: "1".into(),
                text: answer.into(),
                replace: false,
            })?;
            Ok(Outcome::Completed)
        }
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let _guard = rt.enter();
    let temp = tempfile::tempdir()?;
    let data = tempfile::tempdir()?;
    if writable {
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "core.autocrlf", "true"],
            vec![
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .current_dir(temp.path())
                    .args(args)
                    .output()?
                    .status
                    .success()
            );
        }
    }
    let host = Workbench::new(
        Store::new(Connection::open_in_memory()?)?,
        vec![Arc::new(Local(writable))],
    );
    let project = host.add_project(temp.path())?;
    let sid = host.create_native(&project, &Profile::default())?;
    with_session(&temp, host.clone(), sid, |ui, desk| {
        ui.update(|w, app| {
            desk.update(app, |s, cx| {
                s.dir = data.path().to_owned();
                s.composer.update(cx, |field, cx| {
                    field.set_value(
                        if writable {
                            "/team 检查当前项目"
                        } else {
                            "检查当前项目"
                        },
                        w,
                        cx,
                    )
                });
                cx.notify();
            })
        });
        click(ui, "send");
        let runs = host.recent_runs(&project).unwrap();
        assert_eq!(runs.len(), 1);
        let wait = || {
            rt.block_on(host.wait_run(&runs[0].id, Duration::from_secs(4)))
                .unwrap()
        };
        assert_eq!(wait().state, agent_one::orchestration::Phase::Review);
        let refresh = |ui: &mut gpui::VisualTestContext| {
            ui.update(|w, app| {
                desk.update(app, |s, cx| s.refresh(cx));
                w.draw(app).clear();
            })
        };
        refresh(ui);
        assert!(ui.debug_bounds("team-grant-1").is_some());
        let await_button = |ui: &mut gpui::VisualTestContext, name: &'static str| {
            let start = std::time::Instant::now();
            while ui.update(|_, app| desk.read(app).collaboration.review.busy())
                || ui.debug_bounds(name).is_none()
            {
                assert!(start.elapsed() < Duration::from_secs(20), "missing {name}");
                rt.block_on(async { tokio::time::sleep(Duration::from_millis(25)).await });
                ui.run_until_parked();
                refresh(ui);
            }
        };
        if writable {
            click(ui, "team-grant-1");
            await_button(ui, "team-approval-1-0-true");
        } else {
            assert!(ui.debug_bounds("team-acceptance-1").is_some());
            click(ui, "team-board");
            ui.update(|_, app| assert_eq!(desk.read(app).view, Page::Runs));
            assert!(ui.debug_bounds("goal-work-2").is_some());
            click(ui, "goal-leader");
            ui.update(|_, app| assert_eq!(desk.read(app).view, Page::Chat));
            click(ui, "team-toggle");
            assert!(ui.debug_bounds("team-dependencies-2").is_some());
            click(ui, "team-toggle");
            click(ui, "team-readonly-1");
        }
        assert_eq!(wait().state, agent_one::orchestration::Phase::Waiting);
        refresh(ui);
        assert!(ui.debug_bounds("team-stream-1").is_some());
        if !writable {
            ui.update(|w, app| {
                desk.update(app, |s, cx| {
                    s.composer
                        .update(cx, |field, cx| field.set_value("附验证依据", w, cx));
                    cx.notify();
                })
            });
            click(ui, "team-guide");
            assert_eq!(wait().team.unwrap().notes[0].text, "附验证依据");
            refresh(ui);
        }
        assert!(ui.debug_bounds("team-activity-1").is_some());
        ui.update(|_, app| {
            let s = desk.read(app);
            let leader = &s.state.threads[s.current.unwrap()];
            assert!(leader.team_running && leader.team_waiting);
        });
        assert!(ui.debug_bounds("stop").is_some());
        ui.update(|_, app| {
            assert_eq!(
                desk.read(app).collaboration.active().unwrap().id,
                runs[0].id
            );
        });
        click(ui, "team-approval-1-0-true");
        let done = wait();
        assert_eq!(done.state, agent_one::orchestration::Phase::Completed);
        refresh(ui);
        ui.update(|_, app| {
            let s = desk.read(app);
            assert_eq!(s.groups(app).iter().map(|g| g.1.len()).sum::<usize>(), 2);
        });
        if writable {
            let file = temp.path().join("feature.txt");
            assert!(!file.exists());
            click(ui, "team-changes");
            await_button(ui, "review-apply");
            click(ui, "review-file-0");
            await_button(ui, "review-file-0");
            ui.update(|_, app| assert!(!desk.read(app).collaboration.review.can_apply()));
            click(ui, "review-file-0");
            await_button(ui, "review-apply");
            assert!(!file.exists());
            click(ui, "review-apply");
            await_button(ui, "review-undo");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "change\n");
            click(ui, "review-undo");
            await_button(ui, "review-reload");
            assert!(!file.exists());
            return;
        }
        assert!(ui.debug_bounds("team-changes").is_none());
        click(ui, "Bots");
        click(ui, "specialist-edit-0");
        ui.update(|w, app| {
            desk.update(app, |s, cx| {
                s.form.as_ref().unwrap().fields[0]
                    .1
                    .update(cx, |v, cx| v.set_value("核对测试记录", w, cx));
                cx.notify();
            })
        });
        click(ui, "submit");
        assert_eq!(
            host.specialists(temp.path()).unwrap()[0].instructions,
            "核对测试记录"
        );
        click(ui, "Chat");
        click(ui, "team-board");
        assert!(ui.debug_bounds("goal-verdict").is_some());
        click(ui, "goal-copy-audit");
        ui.update(|_, cx| {
            let report = cx.read_from_clipboard().unwrap().text().unwrap();
            assert!(
                report.contains("检查当前项目")
                    && report.contains("核查记录")
                    && report.contains("复核记录")
            );
        });
        click(ui, "run-list");
        ui.update(|_, app| assert_eq!(desk.read(app).board.as_ref().unwrap().selected(), ""));
        click(ui, "recent-run-0");
        ui.update(|_, app| {
            let desk = desk.read(app);
            assert_eq!(desk.view, Page::Runs);
            assert_eq!(desk.board.as_ref().unwrap().selected(), done.id);
        });
        click(ui, "goal-open-1");
        ui.update(|_, app| {
            assert_eq!(
                desk.read(app).selected_id().unwrap(),
                done.steps[1].task.as_ref().unwrap().session
            )
        });
        click(ui, "team-leader");
        click(ui, "team-toggle");
        click(ui, "team-open-1");
        click(ui, "team-leader");
        ui.update(|_, app| {
            let s = desk.read(app);
            assert_eq!(s.view, Page::Chat);
            assert_eq!(s.selected_id().unwrap(), done.team.unwrap().leader);
            assert_eq!(
                s.state.threads[s.current.unwrap()]
                    .turns
                    .last()
                    .unwrap()
                    .answer,
                "最终答复"
            );
        });
    })
}
