use std::{sync::Arc, time::Duration};

use agent_adapter::{
    Adapter, AgentSession, Control, Descriptor, Emit, Event, OpenSession, Outcome,
};
use anyhow::{Result, ensure};
use async_trait::async_trait;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tower::ServiceExt;

use crate::{
    api::{App, router},
    store::{Store, id},
    workbench::Workbench,
};

mod scheduling;
struct TestAgent;
struct TestSession(String);

#[async_trait]
impl Adapter for TestAgent {
    fn descriptor(&self) -> Descriptor {
        Descriptor {
            id: "test",
            name: "Test",
            model_selection: false,
            access: "none",
        }
    }
    async fn open(&self, opts: OpenSession) -> Result<Box<dyn AgentSession>> {
        ensure!(opts.cwd.is_absolute(), "cwd must be absolute");
        Ok(Box::new(TestSession(opts.resume.unwrap_or_else(id))))
    }
}

#[async_trait]
impl AgentSession for TestSession {
    fn remote_id(&self) -> &str {
        &self.0
    }
    async fn prompt(
        &mut self,
        text: String,
        rx: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        emit(Event::Permission {
            request: text.clone(),
            title: "execute".into(),
            detail: "pwd".into(),
            can_allow: true,
        })?;
        match rx.recv().await.unwrap() {
            Control::Cancel => Ok(Outcome::Cancelled),
            Control::Decide { request, allow } => {
                assert_eq!(text, request);
                assert!(allow);
                for (piece, replace) in [("hello", false), (" world", false), ("hello world", true)]
                {
                    emit(Event::Text {
                        item: "1".into(),
                        text: piece.into(),
                        replace,
                    })?;
                }
                Ok(Outcome::Completed)
            }
        }
    }
}

fn setup() -> (TempDir, Arc<Workbench>, String) {
    let temp = TempDir::new().unwrap();
    let store = Store::new(Connection::open_in_memory().unwrap()).unwrap();
    let pid = store.project(temp.path()).unwrap();
    let host = Workbench::new(store, vec![Arc::new(TestAgent)]);
    (temp, host, pid)
}

async fn wait(host: &Workbench, sid: &str, waiting: bool) -> Value {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut since = None;
        loop {
            let state = host.snapshot(Some(sid), since).await.unwrap();
            let s = state["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == sid)
                .unwrap();
            if s["waiting"] == waiting && s["running"] == waiting {
                return state;
            }
            since = state["revision"].as_u64();
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn parallel_sessions_isolate_approvals_and_cancellation() {
    let (_temp, host, pid) = setup();
    assert!(host.create(&pid, "missing", None).is_err());
    assert!(host.create(&pid, "test", Some("unused")).is_err());
    let a = host.create(&pid, "test", None).unwrap();
    let b = host.create(&pid, "test", None).unwrap();
    host.submit(a.clone(), "a".into()).unwrap();
    host.submit(b.clone(), "b".into()).unwrap();
    assert!(host.submit(a.clone(), "duplicate".into()).is_err());
    assert!(host.archive(&a, true).is_err());
    wait(&host, &a, true).await;
    wait(&host, &b, true).await;
    let decide = || Control::Decide {
        request: "a".into(),
        allow: true,
    };
    assert!(host.control(&b, decide()).is_err());
    host.control(&a, decide()).unwrap();
    assert!(host.control(&a, decide()).is_err());
    host.control(&b, Control::Cancel).unwrap();
    let state = wait(&host, &a, false).await;
    let messages = state["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["status"], "allowed");
    assert_eq!(messages[2]["text"], "hello world");
    let state = wait(&host, &b, false).await;
    assert_eq!(state["messages"][1]["status"], "expired");
    assert_eq!(state["messages"][2]["kind"], "info");
    host.archive(&a, true).unwrap();
    assert!(host.submit(a.clone(), "archived".into()).is_err());
    host.archive(&a, false).unwrap();
    host.submit(a.clone(), "again".into()).unwrap();
    wait(&host, &a, true).await;
    host.control(
        &a,
        Control::Decide {
            request: "again".into(),
            allow: true,
        },
    )
    .unwrap();
    assert_eq!(
        wait(&host, &a, false).await["messages"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
}

#[test]
fn reopen_keeps_session_but_expires_orphaned_permissions() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("sessions.sqlite3");
    let mut store = Store::new(Connection::open(&db).unwrap()).unwrap();
    let pid = store.project(temp.path()).unwrap();
    let sid = store.create(&pid, "test", None).unwrap();
    store.remote(&sid, "remote-id").unwrap();
    store.begin(&sid, "one", &[]).unwrap();
    store
        .event(
            &sid,
            "t",
            Event::Permission {
                request: "r".into(),
                title: "".into(),
                detail: "".into(),
                can_allow: false,
            },
        )
        .unwrap();
    assert!(store.decide(&sid, "r", true).is_err());
    drop(store);
    let store = Store::new(Connection::open(db).unwrap()).unwrap();
    assert_eq!(store.latest_project().unwrap().unwrap(), pid);
    assert_eq!(
        store.session(&sid).unwrap().1.resume.as_deref(),
        Some("remote-id")
    );
    assert_eq!(
        store.snapshot(Some(&sid), |_| false).unwrap()["messages"][1]["status"],
        "expired"
    );
    assert!(store.decide(&sid, "r", false).is_err());
}

#[tokio::test]
async fn api_requires_local_host_origin_and_launch_token() {
    let (temp, host, project) = setup();
    let addr = "127.0.0.1:9999";
    let origin = "http://127.0.0.1:9999";
    let app = router(App {
        host,
        data: temp.path().to_owned(),
        token: "valid".into(),
        address: addr.into(),
        project,
    });
    for (host, src, token, expected) in [
        (addr, origin, "valid", StatusCode::OK),
        (addr, origin, "", StatusCode::FORBIDDEN),
        (addr, "https://example.org", "valid", StatusCode::FORBIDDEN),
        ("example.org", origin, "valid", StatusCode::FORBIDDEN),
    ] {
        let req = Request::builder()
            .uri("/api/state")
            .header("host", host)
            .header("origin", src)
            .header("x-agent-one", token)
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), expected);
    }
}

#[test]
fn inference_compatibility_and_engine_scope() -> Result<()> {
    use crate::domain::{Engine, Inference, Model, Workspace};
    let mut old = serde_json::to_value(Workspace::default())?;
    old.as_object_mut().unwrap().remove("chat_choice");
    old["model"].as_object_mut().unwrap().remove("effort");
    let mut state: Workspace = serde_json::from_value(old)?;
    assert!(state.chat_choice.is_none() && state.model.effort.is_none());
    let choice = Inference {
        provider: None,
        model: "primary".into(),
        effort: Some("high".into()),
    };
    state.chat_choice = Some(choice.clone());
    state.set_model(state.model.clone());
    assert_eq!(state.chat_choice, Some(choice.clone()));
    for engine in [Engine::Acp, Engine::Dsh, Engine::Http] {
        assert!(choice.validate(engine).is_err());
    }
    state.set_model(Model {
        engine: Engine::Http,
        ..Default::default()
    });
    assert!(state.chat_choice.is_none());
    assert!(state.model.apply_inference(choice).is_err());
    assert!(state.model.apply_inference(Inference::default()).is_err());
    state.model.apply_inference(Inference {
        provider: None,
        model: "local/model".into(),
        effort: None,
    })?;
    assert_eq!(state.model.model, "local/model");
    Ok(())
}

fn fixture_codex(dir: &TempDir) -> Result<std::path::PathBuf> {
    let bin = dir
        .path()
        .join(format!("codex{}", std::env::consts::EXE_SUFFIX));
    ensure!(
        std::process::Command::new("rustc")
            .args(["--edition=2024", "fixtures/codex.rs", "-o"])
            .arg(&bin)
            .status()?
            .success(),
        "fixture build"
    );
    Ok(bin)
}

#[tokio::test]
async fn native_codex_readonly_resume_and_write_approval() -> Result<()> {
    use crate::domain::{Inference, Model, Profile};
    use agent_adapter::Codex;
    use std::fs;
    let dir = TempDir::new()?;
    let bin = fixture_codex(&dir)?;
    let root = dir.path().join("project");
    fs::create_dir(&root)?;
    fs::write(root.join("brief.md"), "fixture-1234")?;
    fs::write(root.join("example.png"), b"\x89PNG\r\n\x1a\nabcd")?;
    let db = dir.path().join("sessions.sqlite3");
    let open = || -> Result<_> {
        Ok(Workbench::new(
            Store::new(Connection::open(&db)?)?,
            vec![Arc::new(Codex(bin.clone()))],
        ))
    };
    let host = open()?;
    let project = host.add_project(&root)?;
    let catalog = host.codex_models(&root, "", Some("lab")).await?;
    assert!(!catalog.login_required);
    assert!(host.codex_models(&root, "", None).await?.login_required);
    assert_eq!(catalog.default_provider.as_deref(), Some("lab"));
    assert_eq!(
        catalog.providers,
        [
            ("lab".to_owned(), "Lab".to_owned()),
            ("local".to_owned(), "Local".to_owned())
        ]
    );
    assert_eq!(catalog.options.len(), 2);
    assert_eq!(catalog.default_model(), Some("compact"));
    assert_eq!(catalog.configured_effort.as_deref(), Some("low"));
    assert_eq!(catalog.find("").unwrap().efforts, ["low"]);
    assert!(catalog.find("secret").is_none());
    let primary = catalog.find("primary").unwrap();
    assert_eq!(primary.name, "Primary");
    assert_eq!(primary.efforts, ["low", "high"]);
    assert_eq!(primary.default_effort.as_deref(), Some("low"));
    let mut settings = host.settings()?;
    settings.bots[1].name = "Notes".into();
    host.save_settings(&settings)?;
    let profile = Profile {
        bot: 1,
        model: Model::default(),
    };
    let sid = host.create_native(&project, &profile)?;
    let refs = vec!["brief.md".to_owned(), "example.png".to_owned()];
    assert!(
        host.submit_input(sid.clone(), "bad".into(), vec!["../private".into()])
            .is_err()
    );
    host.submit_input(sid.clone(), "hello".into(), refs.clone())?;
    let state = wait(&host, &sid, false).await;
    assert_eq!(state["messages"][0]["text"], "hello");
    assert_eq!(state["messages"][1]["text"], "first", "{state}");
    assert_eq!(state["messages"].as_array().unwrap().len(), 2);
    let t = host.threads(Some(&sid))?.pop().unwrap();
    assert_eq!(t.turns[0].references, refs);
    assert!(t.turns[0].events.is_empty() && !t.model.writable);
    let output = crate::files::export(&root, &t.turns[0].answer)?;
    host.add_outputs(&sid, &t.turns[0].id, &[output.clone(), output.clone()])?;
    let choice = |model: &str, effort: &str| Inference {
        provider: (model == "compact").then(|| "lab".into()),
        model: model.into(),
        effort: Some(effort.into()),
    };
    host.set_inference(&sid, choice("primary", "high"))?;
    host.submit(sid.clone(), "next-turn".into())?;
    wait(&host, &sid, false).await;
    let t = host.threads(Some(&sid))?.pop().unwrap();
    assert_eq!(t.turns[1].answer, "second");
    assert_eq!(t.model.inference(), choice("primary", "high"));
    host.set_inference(&sid, choice("compact", "low"))?;
    drop(host);

    let host = open()?;
    assert!(host.settings()?.threads.is_empty());
    assert_eq!(host.settings()?.bots[1].name, "Notes");
    assert!(host.settings()?.chat_choice.is_none());
    let restored = host.threads(None)?.pop().unwrap();
    assert_eq!(restored.model.inference(), choice("compact", "low"));
    assert!(!restored.model.writable);
    host.submit(sid.clone(), "continue".into())?;
    wait(&host, &sid, false).await;
    let t = host.threads(Some(&sid))?.pop().unwrap();
    assert_eq!(t.bot, 1);
    assert_eq!(t.turns.len(), 3);
    assert_eq!(t.turns[0].outputs, [output]);
    assert_eq!(t.turns[2].answer, "resumed");
    assert!(!root.join("result.md").exists());
    host.archive(&sid, true)?;
    assert!(host.threads(None)?[0].archived);
    assert!(host.set_inference(&sid, choice("primary", "high")).is_err());
    let mut write = profile;
    write.model.writable = true;
    let writable = host.create_native(&project, &write)?;
    host.submit(writable.clone(), "write".into())?;
    wait(&host, &writable, true).await;
    let t = host
        .threads(Some(&writable))?
        .into_iter()
        .find(|t| t.id == writable)
        .unwrap();
    assert!(t.waiting && t.running);
    assert!(
        host.set_inference(&writable, choice("primary", "high"))
            .is_err()
    );
    let request = t.turns[0].events[0]["id"].as_str().unwrap().to_owned();
    host.control(
        &writable,
        Control::Decide {
            request,
            allow: true,
        },
    )?;
    wait(&host, &writable, false).await;
    let t = host
        .threads(Some(&writable))?
        .into_iter()
        .find(|t| t.id == writable)
        .unwrap();
    assert_eq!(t.turns[0].events[0]["status"], "allowed");
    assert_eq!(t.turns[0].outputs, ["result.md"]);
    assert_eq!(fs::read_to_string(root.join("result.md"))?, "approved");
    let picked = dir.path().join("outside.md");
    fs::write(&picked, "outside-marker")?;
    let prompt = "@研究助手 /plan $meeting-notes directive-check";
    host.submit_composed(
        writable.clone(),
        prompt.into(),
        vec![],
        vec![picked.canonicalize()?],
    )?;
    wait(&host, &writable, false).await;
    let t = host
        .threads(Some(&writable))?
        .into_iter()
        .find(|t| t.id == writable)
        .unwrap();
    assert!(t.model.writable);
    assert_eq!(t.bot, 1);
    assert_eq!(t.turns[1].question, prompt);
    assert_eq!(t.turns[1].references, ["外部文件:outside.md"]);
    assert_eq!(t.turns[1].answer, "planned");
    Ok(())
}

/// Executes the installed Codex app-server with an isolated home and local
/// Responses fixture. No user credentials or cloud model required.
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires local Codex CLI and a loopback listener"]
async fn codex_local_round_trip() -> Result<()> {
    use agent_adapter::{Codex, OpenSession};
    use axum::{Router, routing::post};
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt, sync::Mutex};
    use tokio::net::TcpListener;

    let dir = TempDir::new()?;
    let home = dir.path().join("home");
    fs::create_dir(&home)?;
    let repo = dir.path().join("project");
    fs::create_dir(&repo)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let app = Router::new().route("/v1/responses",post(async || {
        let item = json!({"type":"message","id":"msg_local","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"local reply"}]});
        let events = [
            json!({"type":"response.created","response":{"id":"resp_local","status":"in_progress"}}),
            json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":"msg_local","role":"assistant","content":[]}}),
            json!({"type":"response.output_text.delta","item_id":"msg_local","output_index":0,"content_index":0,"delta":"local reply"}),
            json!({"type":"response.output_item.done","output_index":0,"item":item}),
            json!({"type":"response.completed","response":{"id":"resp_local","status":"completed","output":[item]}}),
        ];
        let stream = events.iter().map(|e|format!("data: {e}\n\n")).collect::<String>();
        ([("Content-Type","text/event-stream")],stream)
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    fs::write(
        home.join("config.toml"),
        format!(
            r#"
model = "gpt-5.1-codex"
model_provider = "local_fixture"
[model_providers.local_fixture]
name = "local_fixture"
base_url = "http://{address}/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
"#
        ),
    )?;
    let wrapper = dir.path().join("codex-test");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
export CODEX_HOME="$(dirname "$0")/home"
unset OPENAI_API_KEY CODEX_API_KEY
exec codex "$@"
"#,
    )?;
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700))?;
    let adapter = Codex(wrapper);
    let mut resume = None;
    for text in ["hello", "resume"] {
        let opts = OpenSession {
            cwd: repo.canonicalize()?,
            resume: resume.clone(),
            provider: None,
            model: None,
        };
        let mut agent = tokio::time::timeout(Duration::from_secs(20), adapter.open(opts)).await??;
        if let Some(ref id) = resume {
            assert_eq!(agent.remote_id(), id);
        }
        resume = Some(agent.remote_id().to_owned());
        let (_tx, mut rx) = mpsc::channel(1);
        let messages = Mutex::new(Vec::new());
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            agent.prompt(text.into(), &mut rx, &|e| {
                if let Event::Text { text, .. } = e {
                    messages.lock().unwrap().push(text);
                }
                Ok(())
            }),
        )
        .await??;
        assert_eq!(result, Outcome::Completed);
        assert!(
            messages
                .into_inner()
                .unwrap()
                .iter()
                .any(|t| t == "local reply")
        );
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn app_server_routes_early_events_and_expires_withdrawn_approvals() -> Result<()> {
    use crate::domain::Profile;
    let dir = TempDir::new()?;
    let host = Workbench::new(
        Store::new(Connection::open_in_memory()?)?,
        vec![Arc::new(agent_adapter::Codex(fixture_codex(&dir)?))],
    );
    let project = host.add_project(dir.path())?;
    let mut profile = Profile::default();
    profile.model.writable = true;
    profile.model.model = "protocol-v2".into();
    let sid = host.create_native(&project, &profile)?;
    host.submit(sid.clone(), "stream".into())?;
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let t = host.threads(Some(&sid))?.pop().unwrap();
            if t.turns[0].events.iter().any(|e| e["text"] == "second") {
                break;
            }
            ensure!(
                t.running,
                "turn ended before the current approval: {}",
                t.turns[0].status
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    let t = host.threads(Some(&sid))?.pop().unwrap();
    let turn = &t.turns[0];
    assert_eq!(turn.answer, "第一段第二段");
    assert!(
        turn.events
            .iter()
            .any(|e| e["title"] == "demo" && e["text"] == "abc中文" && e["status"] == "completed")
    );
    assert!(
        turn.events
            .iter()
            .any(|e| e["text"].as_str().is_some_and(|s| s.contains("验证协议")))
    );
    let permissions: Vec<_> = turn
        .events
        .iter()
        .filter(|e| e["kind"] == "permission")
        .collect();
    assert_eq!(permissions.len(), 2);
    assert_eq!(permissions[0]["status"], "expired");
    assert_eq!(permissions[1]["can_allow"], false);
    let decide = |i: usize, allow| {
        host.control(
            &sid,
            Control::Decide {
                request: permissions[i]["id"].as_str().unwrap().into(),
                allow,
            },
        )
    };
    assert!(decide(0, true).is_err());
    assert!(decide(1, true).is_err());
    decide(1, false)?;
    wait(&host, &sid, false).await;
    assert_eq!(host.threads(Some(&sid))?[0].turns[0].status, "完成");
    Ok(())
}

#[tokio::test]
async fn app_server_interrupt_targets_confirmed_turn_and_ignores_late_rpc_errors() -> Result<()> {
    let dir = TempDir::new()?;
    let codex = agent_adapter::Codex(fixture_codex(&dir)?);
    let mut session = codex
        .open(OpenSession {
            cwd: dir.path().into(),
            resume: None,
            provider: None,
            model: Some("protocol-v2".into()),
        })
        .await?;
    let (tx, mut rx) = mpsc::channel(4);
    tx.send(Control::Cancel).await?;
    let outcome = tokio::time::timeout(
        Duration::from_secs(6),
        session.prompt("stop-now".into(), &mut rx, &|_| Ok(())),
    )
    .await??;
    assert_eq!(outcome, Outcome::Cancelled);
    let err = tokio::time::timeout(
        Duration::from_secs(6),
        session.prompt("next".into(), &mut rx, &|_| Ok(())),
    )
    .await?
    .unwrap_err();
    assert!(err.to_string().contains("quota exhausted"), "{err:#}");
    Ok(())
}

#[tokio::test]
async fn app_server_refuses_mismatched_resume_and_wider_sandbox() -> Result<()> {
    let dir = TempDir::new()?;
    let codex = agent_adapter::Codex(fixture_codex(&dir)?);
    for (id, readonly) in [("wrong-resume", false), ("unsafe-sandbox", true)] {
        let opts = OpenSession {
            cwd: dir.path().into(),
            resume: Some(id.into()),
            provider: None,
            model: None,
        };
        assert!(
            codex.open_configured(opts, readonly).await.is_err(),
            "unexpected session {id}"
        );
    }
    Ok(())
}
