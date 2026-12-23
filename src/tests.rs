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
    tokio::time::timeout(Duration::from_secs(3), async {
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
