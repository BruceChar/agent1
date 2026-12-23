use super::{Desk, Page, Profile, Result, Root, Theme, ThemeMode, Workbench, Workspace};
use agent_adapter::ModelOption;
use agent_one::domain::Inference;
use agent_one::store::Store;
use gpui::{AppContext, TestAppContext};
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
            d.catalog.data.options = vec![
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
            d.open(Some(0), w, cx);
            assert_eq!(d.state.root, initial);
            assert_eq!(d.selection(), lite);
            let defaults = d.codex_defaults().unwrap();
            assert_eq!(defaults.model, "full");
            assert_eq!(defaults.effort.as_deref(), Some("low"));
            d.save_choice(defaults.clone()).unwrap();
            assert_eq!(d.selection(), defaults);
            d.catalog.data.configured_effort = Some("high".into());
            assert_eq!(d.codex_defaults(), Some(high.clone()));
            assert_eq!(host.settings().unwrap().chat_choice, Some(high));
            assert_eq!(d.explorer.refs, ["reference.md"]);
            assert_eq!(d.composer.read(cx).value().as_ref(), "草稿");
            cx.notify();
        });
        w.draw(cx).clear();
    })?;
    app.quit();
    Ok(())
}
