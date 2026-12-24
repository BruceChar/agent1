use super::*;
use axum::{Router, body::to_bytes};
use serde_json::json;

mod runs;

fn local_app(host: &Arc<Workbench>, root: &TempDir, project: &str) -> Router {
    router(App {
        host: host.clone(),
        data: root.path().into(),
        token: "test-only".into(),
        address: "127.0.0.1:8999".into(),
        project: project.into(),
    })
}
async fn call(app: &Router, path: &str, body: Option<Value>, expected: StatusCode) -> Value {
    let request = Request::builder()
        .uri(format!("/api/{path}"))
        .method(if body.is_some() { "POST" } else { "GET" })
        .header("host", "127.0.0.1:8999")
        .header("x-agent-one", "test-only")
        .header("content-type", "application/json")
        .body(
            body.map(|v| Body::from(v.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
    let res = app.clone().oneshot(request).await.unwrap();
    assert_eq!(res.status(), expected, "{path}");
    serde_json::from_slice(&to_bytes(res.into_body(), 2_000_000).await.unwrap()).unwrap()
}

#[tokio::test]
async fn request_queue_replays_and_waits_for_the_right_turn() {
    let (dir, host, pid) = setup();
    let app = local_app(&host, &dir, &pid);
    let sid = host.create(&pid, "test", None).unwrap();
    let other = host.create(&pid, "test", None).unwrap();
    let (a, b) = (id(), id());
    let send = format!("sessions/{sid}/prompt");
    let prompt = |text: &str, key: &str| Some(json!({"text":text,"request_id":key}));
    let receipt = call(&app, &send, prompt("first", &a), StatusCode::OK).await;
    assert_eq!(receipt["request_id"], a);
    assert_eq!(receipt["delivery"], "admitted_submitted");
    wait(&host, &sid, true).await;
    let queued = call(&app, &send, prompt("second", &b), StatusCode::OK).await;
    assert_eq!(queued["delivery"], "admitted_queued");
    assert_eq!(
        queued,
        call(&app, &send, prompt("second", &b), StatusCode::OK).await
    );
    call(&app, &send, prompt("changed", &b), StatusCode::BAD_REQUEST).await;
    call(
        &app,
        &format!("sessions/{other}/prompt"),
        prompt("second", &b),
        StatusCode::BAD_REQUEST,
    )
    .await;
    let status = |key: &str| format!("sessions/{sid}/requests/{key}/wait?timeout_ms=15");
    let paused = call(&app, &status(&a), None, StatusCode::OK).await;
    assert_eq!(paused["status"], "needs_approval");
    assert_eq!(paused["approvals"][0]["id"], "first");
    let pending = call(&app, &status(&b), None, StatusCode::OK).await;
    assert_eq!(pending["status"], "timed_out");
    assert_eq!(pending["state"], "queued");
    assert!(pending["approvals"].as_array().unwrap().is_empty());
    assert!(host.archive(&sid, true).is_err());
    let approve = |key: &str| {
        host.control(
            &sid,
            Control::Decide {
                request: key.into(),
                allow: true,
            },
        )
        .unwrap()
    };
    approve("first");
    wait(&host, &sid, true).await;
    let done = call(&app, &status(&a), None, StatusCode::OK).await;
    assert_eq!(done["state"], "completed");
    assert_eq!(done["answer"], "hello world");
    assert_eq!(
        call(&app, &status(&b), None, StatusCode::OK).await["status"],
        "needs_approval"
    );
    call(
        &app,
        &format!("sessions/{other}/requests/{a}"),
        None,
        StatusCode::BAD_REQUEST,
    )
    .await;
    call(
        &app,
        &format!("sessions/{sid}/control"),
        Some(json!({"action":"cancel","request_id":a})),
        StatusCode::BAD_REQUEST,
    )
    .await;
    approve("second");
    wait(&host, &sid, false).await;
    assert_eq!(
        queued,
        call(&app, &send, prompt("second", &b), StatusCode::OK).await
    );
    assert_eq!(
        host.threads(Some(&sid))
            .unwrap()
            .iter()
            .find(|s| s.id == sid)
            .unwrap()
            .turns
            .len(),
        2
    );
}

use crate::scheduler::{MAX_PENDING, State, Verdict};

#[tokio::test]
async fn restart_interrupts_only_active_work_and_preserves_queue_and_context() -> Result<()> {
    let temp = TempDir::new()?;
    let db = temp.path().join("test.sqlite3");
    let open = || Store::new(Connection::open(&db)?);
    let mut store = open()?;
    let project = store.project(temp.path())?;
    let sid = store.create(&project, "test", None)?;
    store.remote(&sid, "stable")?;
    let original = store.begin(&sid, "before", &[])?;
    store.event(
        &sid,
        &original,
        Event::Text {
            item: "one".into(),
            text: "partial".into(),
            replace: false,
        },
    )?;
    store.event(
        &sid,
        &original,
        Event::Permission {
            request: "old".into(),
            title: "old".into(),
            detail: "test".into(),
            can_allow: true,
        },
    )?;
    store.add_outputs(&sid, &original, &["report.txt".into()])?;
    let (head, tail) = (id(), id());
    store.enqueue(&sid, &head, "next", false)?;
    store.enqueue(&sid, &tail, "last", false)?;
    drop(store);
    let host = Workbench::new(open()?, vec![Arc::new(TestAgent)]);
    let app = local_app(&host, &temp, &project);
    let action = format!("sessions/{sid}/control");
    let interrupted = host.wait_request(&sid, &original, Duration::ZERO).await?;
    assert_eq!(interrupted.status, Verdict::Interrupted);
    assert_eq!(interrupted.task.answer, "partial");
    assert_eq!(interrupted.task.outputs, ["report.txt"]);
    assert!(interrupted.task.approvals.is_empty());
    assert_eq!(
        host.wait_request(&sid, &head, Duration::ZERO).await?.status,
        Verdict::Paused
    );
    assert!(host.send(sid.clone(), "bypass".into(), None).is_err());
    assert!(host.archive(&sid, true).is_err());
    assert!(host.resume_queue(&sid, &tail).is_err());
    assert_eq!(
        host.send(sid.clone(), "before".into(), Some(original.clone()))?
            .request_id,
        original
    );
    assert_eq!(host.threads(Some(&sid))?[0].turns.len(), 1);
    call(
        &app,
        &action,
        Some(json!({"action":"remove","request_id":tail})),
        StatusCode::OK,
    )
    .await;
    call(
        &app,
        &action,
        Some(json!({"action":"resume","request_id":head})),
        StatusCode::OK,
    )
    .await;
    wait(&host, &sid, true).await;
    assert!(host.remove_queued(&sid, &head).is_err());
    assert!(
        host.control(
            &sid,
            Control::Decide {
                request: "old".into(),
                allow: true
            }
        )
        .is_err()
    );
    call(
        &app,
        &action,
        Some(json!({"action":"decide","request":"next","allow":true,"request_id":original})),
        StatusCode::BAD_REQUEST,
    )
    .await;
    call(
        &app,
        &action,
        Some(json!({"action":"decide","request":"next","allow":true,"request_id":head})),
        StatusCode::OK,
    )
    .await;
    let done = host
        .wait_request(&sid, &head, Duration::from_secs(5))
        .await?;
    assert_eq!(done.task.state, State::Completed);
    assert_eq!(done.task.answer, "hello world");
    assert!(done.task.outputs.is_empty());
    assert_eq!(host.task(&sid, &tail)?.state, State::Cancelled);
    drop(app);
    drop(host);
    let store = open()?;
    assert_eq!(store.session(&sid)?.1.resume.as_deref(), Some("stable"));
    assert_eq!(store.task(&sid, &original)?.answer, "partial");
    assert_eq!(store.task(&sid, &head)?.state, State::Completed);
    assert_eq!(store.threads(Some(&sid), |_| false)?[0].turns.len(), 2);
    Ok(())
}

#[tokio::test]
async fn cancelling_blocks_followers_and_capacity_is_bounded() -> Result<()> {
    let (_dir, host, pid) = setup();
    let sid = host.create(&pid, "test", None)?;
    let active = host.send(sid.clone(), "active".into(), None)?;
    wait(&host, &sid, true).await;
    assert!(
        host.submit_composed(
            sid.clone(),
            "with attachment".into(),
            vec!["file".into()],
            vec![]
        )
        .is_err()
    );
    assert!(
        host.send(sid.clone(), "invalid".into(), Some("*".into()))
            .is_err()
    );
    let mut keys = vec![];
    for i in 0..MAX_PENDING {
        keys.push(
            host.send(sid.clone(), format!("wait-{i}"), None)?
                .request_id,
        );
    }
    assert!(host.send(sid.clone(), "full".into(), None).is_err());
    assert_eq!(host.threads(None)?[0].queued, MAX_PENDING);
    host.control_request(&sid, Some(&active.request_id), Control::Cancel)?;
    wait(&host, &sid, false).await;
    assert_eq!(host.task(&sid, &active.request_id)?.state, State::Cancelled);
    for key in keys {
        assert_eq!(host.task(&sid, &key)?.state, State::Paused);
        host.remove_queued(&sid, &key)?;
    }
    host.archive(&sid, true)?;
    Ok(())
}

#[tokio::test]
async fn dequeue_rechecks_disabled_skill_and_does_not_skip_over_blocked_head() -> Result<()> {
    let (_dir, host, pid) = setup();
    let sid = host.create(&pid, "test", None)?;
    host.send(sid.clone(), "active".into(), None)?;
    wait(&host, &sid, true).await;
    let first = host.submit_composed(
        sid.clone(),
        "$meeting-notes summarize".into(),
        vec![],
        vec![],
    )?;
    let second = host.send(sid.clone(), "later".into(), None)?;
    let mut settings = host.settings()?;
    settings.skills[0].enabled = false;
    host.save_settings(&settings)?;
    host.control(
        &sid,
        Control::Decide {
            request: "active".into(),
            allow: true,
        },
    )?;
    wait(&host, &sid, false).await;
    let blocked = host.task(&sid, &first.request_id)?;
    assert_eq!(blocked.state, State::Paused);
    assert!(blocked.error.unwrap().contains("meeting-notes"));
    assert_eq!(host.task(&sid, &second.request_id)?.state, State::Paused);
    assert!(host.resume_queue(&sid, &first.request_id).is_err());
    host.remove_queued(&sid, &first.request_id)?;
    host.resume_queue(&sid, &second.request_id)?;
    wait(&host, &sid, true).await;
    host.control(&sid, Control::Cancel)?;
    wait(&host, &sid, false).await;
    Ok(())
}

#[test]
fn failed_task_survives_restart_and_pauses_queue() -> Result<()> {
    let dir = TempDir::new()?;
    let db = dir.path().join("failure.db");
    let mut store = Store::new(Connection::open(&db)?)?;
    let sid = store.create(&store.project(dir.path())?, "test", None)?;
    let key = store.begin(&sid, "fail", &[])?;
    let pending = id();
    store.enqueue(&sid, &pending, "later", false)?;
    store.finish(&sid, &Err(anyhow::anyhow!("test failure")))?;
    drop(store);
    let store = Store::new(Connection::open(db)?)?;
    let task = store.task(&sid, &key)?;
    assert_eq!(task.state, State::Failed);
    assert_eq!(task.error.as_deref(), Some("test failure"));
    assert_eq!(store.task_state(&sid, &pending)?, State::Paused);
    Ok(())
}

#[tokio::test]
async fn parallel_worktrees_route_approvals_and_results_independently() -> Result<()> {
    let dir = TempDir::new()?;
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo)?;
    for args in [
        vec!["init", "-b", "main"],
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
            "fixture",
        ],
    ] {
        let result = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()?;
        ensure!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let host = Workbench::new(
        Store::new(Connection::open_in_memory()?)?,
        vec![Arc::new(TestAgent)],
    );
    let pid = host.add_project(&repo)?;
    let app = local_app(&host, &dir, &pid);
    let branch = |name: &str| Some(json!({"branch":name}));
    let url = format!("projects/{pid}/worktrees");
    let a = call(&app, &url, branch("work/first"), StatusCode::OK).await;
    let b = call(&app, &url, branch("work/second"), StatusCode::OK).await;
    let (left, right) = (a["id"].as_str().unwrap(), b["id"].as_str().unwrap());
    assert_ne!(left, right);
    let path = host.project_path(left)?;
    assert_eq!(host.add_project(&path)?, left);
    std::fs::write(path.join("only-first"), "local")?;
    assert!(!host.project_path(right)?.join("only-first").exists());
    assert!(!repo.join("only-first").exists());
    let sa = host.create(left, "test", None)?;
    let sb = host.create(right, "test", None)?;
    let one = host.send(sa.clone(), "identical".into(), None)?;
    let two = host.send(sb.clone(), "identical".into(), None)?;
    let (a, b) = tokio::join!(
        host.wait_request(&sa, &one.request_id, Duration::from_secs(5)),
        host.wait_request(&sb, &two.request_id, Duration::from_secs(5))
    );
    assert_eq!(a?.status, Verdict::NeedsApproval);
    assert_eq!(b?.status, Verdict::NeedsApproval);
    let allow = || Control::Decide {
        request: "identical".into(),
        allow: true,
    };
    assert!(
        host.control_request(&sa, Some(&two.request_id), allow())
            .is_err()
    );
    host.control_request(&sa, Some(&one.request_id), allow())?;
    wait(&host, &sa, false).await;
    assert_eq!(host.task(&sb, &two.request_id)?.state, State::Waiting);
    host.control(&sb, Control::Cancel)?;
    wait(&host, &sb, false).await;
    assert_eq!(host.task(&sa, &one.request_id)?.answer, "hello world");
    assert!(host.task(&sb, &two.request_id)?.answer.is_empty());
    Ok(())
}

#[tokio::test]
async fn session_retry_requires_the_same_project_and_still_active_session() -> Result<()> {
    let (dir, host, pid) = setup();
    let app = local_app(&host, &dir, &pid);
    let sid = id();
    let create = |p: &str| Some(json!({"project":p,"adapter":"test","session_id":sid}));
    for _ in 0..2 {
        let receipt = call(&app, "sessions", create(&pid), StatusCode::OK).await;
        assert_eq!(receipt["id"], sid);
    }
    let second = TempDir::new()?;
    let other = host.add_project(second.path())?;
    call(&app, "sessions", create(&other), StatusCode::BAD_REQUEST).await;
    host.archive(&sid, true)?;
    call(&app, "sessions", create(&pid), StatusCode::BAD_REQUEST).await;
    assert_eq!(host.threads(None)?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn legacy_history_opens_without_fabricating_receipts() -> Result<()> {
    let temp = TempDir::new()?;
    let db = temp.path().join("legacy.db");
    let store = Store::new(Connection::open(&db)?)?;
    let project = store.project(temp.path())?;
    let sid = store.create(&project, "test", None)?;
    drop(store);
    let legacy = Connection::open(&db)?;
    legacy.execute_batch("DROP TABLE task_requests")?;
    legacy.execute("INSERT INTO messages(session,item,kind,text) VALUES(?1,'before','user','old question'),(?1,'before:text:1','assistant','old answer')",[&sid])?;
    drop(legacy);
    let host = Workbench::new(
        Store::new(Connection::open(&db)?)?,
        vec![Arc::new(TestAgent)],
    );
    assert_eq!(host.threads(Some(&sid))?[0].turns[0].answer, "old answer");
    assert!(host.task(&sid, "before").is_err());
    let next = host.send(sid.clone(), "new question".into(), None)?;
    wait(&host, &sid, true).await;
    host.control(&sid, Control::Cancel)?;
    wait(&host, &sid, false).await;
    assert_eq!(host.task(&sid, &next.request_id)?.state, State::Cancelled);
    assert_eq!(host.threads(Some(&sid))?[0].turns.len(), 2);
    Ok(())
}
