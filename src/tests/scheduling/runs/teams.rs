use super::*;

#[tokio::test]
async fn teams_need_a_goal_and_a_known_project() {
    let dir = TempDir::new().unwrap();
    let (host, pid) = local(&dir);
    let app = local_app(&host, &dir, &pid);
    for (project, goal) in [(pid, "   "), (id(), "review")] {
        call(
            &app,
            "teams",
            Some(json!({"id":id(),"project":project,"goal":goal})),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    assert!(host.threads(None).unwrap().is_empty());
}

struct Script;
struct Worker(String, std::path::PathBuf, bool);
#[async_trait]
impl Adapter for Script {
    fn descriptor(&self) -> Descriptor {
        ReadOnly.descriptor()
    }
    async fn open(&self, _: OpenSession) -> Result<Box<dyn AgentSession>> {
        anyhow::bail!("sandbox required")
    }
    async fn open_configured(&self, opts: OpenSession, ro: bool) -> Result<Box<dyn AgentSession>> {
        Ok(Box::new(Worker(
            opts.resume.unwrap_or_else(id),
            opts.cwd,
            ro,
        )))
    }
}

#[async_trait]
impl AgentSession for Worker {
    fn remote_id(&self) -> &str {
        &self.0
    }
    async fn prompt(
        &mut self,
        text: String,
        _: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        let answer = if text.contains("[team:plan]") {
            if text.contains("invalid!") {
                r#"{"tasks":[{"agent":"outside","prompt":"x","bin":"sh"}]}"#
            } else if text.contains("code!") {
                r#"{"tasks":[{"agent":"dev","prompt":"write sample","write":true}]}"#
            } else {
                r#"{"tasks":[{"agent":"A","prompt":"compare"},{"agent":"B","prompt":"verify"}]}"#
            }
        } else if text.contains("[team:final]") {
            "final report"
        } else if text.contains("[team:review]") {
            if text.contains("code!") || text.contains("second opinion") {
                r#"{"tasks":[]}"#
            } else {
                r#"{"tasks":[{"agent":"B","prompt":"check again"}]}"#
            }
        } else if text.contains("[team:mail]") {
            if text.contains("need proof") {
                "verified proof"
            } else if text.contains("verified proof") {
                "proof received"
            } else {
                anyhow::bail!("undelivered mail")
            }
        } else if text.contains("bad-mail!") && text.contains("compare") {
            r#"{"answer":"cost","messages":[{"to":"unknown","kind":"delegate","body":"off team"}]}"#
        } else if text.contains("write sample") {
            if text.contains("guidance!") {
                ensure!(text.contains("local input"), "missing user update");
            }
            if !self.2 {
                std::fs::write(self.1.join("review.txt"), "isolated")?;
            }
            "code result"
        } else if text.contains("check again") {
            "second opinion"
        } else if text.contains("compare") {
            r#"{"answer":"cost","messages":[{"to":"B","kind":"ask","body":"need proof"}]}"#
        } else {
            "evidence"
        };
        emit(Event::Text {
            item: "item".into(),
            text: answer.into(),
            replace: false,
        })?;
        Ok(Outcome::Completed)
    }
}

fn script(dir: &TempDir) -> (Arc<Workbench>, String, Router) {
    let store = Store::new(Connection::open_in_memory().unwrap()).unwrap();
    let pid = store.project(dir.path()).unwrap();
    let host = Workbench::new(store, vec![Arc::new(Script)]);
    let app = local_app(&host, dir, &pid);
    (host, pid, app)
}

async fn launch(app: &Router, pid: &str, goal: &str) -> Value {
    let req = json!({"id":id(),"project":pid,"goal":goal});
    let run = call(app, "teams", Some(req.clone()), StatusCode::OK).await;
    let again = call(app, "teams", Some(req), StatusCode::OK).await;
    assert_eq!(run["team"]["leader"], again["team"]["leader"]);
    call(
        app,
        &format!("runs/{}/wait?timeout_ms=5000", run["id"].as_str().unwrap()),
        None,
        StatusCode::OK,
    )
    .await
}

#[tokio::test]
async fn goal_to_plan_messages_reassignment_and_final_answer() {
    let dir = TempDir::new().unwrap();
    let (host, pid, app) = script(&dir);
    let report = launch(&app, &pid, "audit").await;
    assert_eq!(report["state"], "completed", "{report}");
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 9);
    assert_eq!(steps[1]["task"]["session"], steps[4]["task"]["session"]);
    assert_eq!(steps[2]["task"]["session"], steps[3]["task"]["session"]);
    assert_eq!(steps[2]["task"]["session"], steps[6]["task"]["session"]);
    assert_eq!(steps[4]["task"]["answer"], "proof received");
    assert_eq!(report["team"]["mail"][1]["kind"], "reply");
    assert_eq!(steps[8]["task"]["session"], report["team"]["leader"]);
    assert_eq!(steps[8]["task"]["answer"], "final report");
    assert_eq!(host.threads(None).unwrap().len(), 3);
}

#[tokio::test]
async fn invalid_coordinator_output_stops_without_side_effects() {
    let dir = TempDir::new().unwrap();
    let (host, pid, app) = script(&dir);
    let report = launch(&app, &pid, "invalid!").await;
    assert_eq!(report["state"], "failed");
    assert!(report["steps"][0]["error"].is_string());
    assert_eq!(host.threads(None).unwrap().len(), 1);
}

#[tokio::test]
async fn writes_require_a_separate_grant_and_stay_in_the_worktree() -> Result<()> {
    let dir = TempDir::new()?;
    let root = dir.path().join("project");
    std::fs::create_dir(&root)?;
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
        ensure!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()?
                .status
                .success(),
            "fixture setup failed"
        );
    }
    let (host, _, app) = script(&dir);
    let nested = root.join("subproject");
    std::fs::create_dir(&nested)?;
    let nested_project = host.add_project(&nested)?;
    let blocked = launch(&app, &nested_project, "code!").await;
    let sub_run = blocked["id"].as_str().unwrap();
    let sub_attempt = blocked["steps"][1]["attempt"].as_str().unwrap();
    assert!(
        host.allow_worktree(sub_run, sub_attempt, dir.path())
            .await
            .is_err()
    );
    host.control_run(sub_run, crate::orchestration::Action::Cancel)?;
    let project = host.add_project(&root)?;
    let r = launch(&app, &project, "code!").await;
    assert_eq!(r["state"], "review");
    assert!(
        host.send(
            r["team"]["leader"].as_str().unwrap().into(),
            "overwrite".into(),
            None
        )
        .is_err()
    );
    let attempt = r["steps"][1]["attempt"].as_str().unwrap();
    let rid = r["id"].as_str().unwrap();
    host.control_run(
        rid,
        crate::orchestration::Action::Resolve {
            attempt: attempt.into(),
            decision: "allow write".into(),
        },
    )?;
    let first = host.wait_run(rid, Duration::from_secs(5)).await?;
    assert_eq!(first.state, crate::orchestration::Phase::Completed);
    assert!(!root.join("review.txt").exists());
    assert!(!dir.path().join("worktrees").exists());
    let r = launch(&app, &project, "code!").await;
    let rid = r["id"].as_str().unwrap();
    let grant = format!("runs/{rid}/worktree");
    let body = Some(json!({"attempt":r["steps"][1]["attempt"]}));
    call(
        &app,
        &grant,
        Some(json!({"attempt":attempt})),
        StatusCode::BAD_REQUEST,
    )
    .await;
    call(&app, &grant, body.clone(), StatusCode::OK).await;
    call(&app, &grant, body, StatusCode::BAD_REQUEST).await;
    let second = host.wait_run(rid, Duration::from_secs(5)).await?;
    assert_eq!(second.state, crate::orchestration::Phase::Completed);
    let worker = &second.steps[1].task.as_ref().unwrap().session;
    let thread = host
        .threads(None)?
        .into_iter()
        .find(|t| &t.id == worker)
        .unwrap();
    assert!(!thread.model.writable);
    assert_eq!(
        std::fs::read_to_string(thread.root.join("review.txt"))?,
        "isolated"
    );
    assert!(!root.join("review.txt").exists());
    assert!(
        thread
            .root
            .starts_with(dir.path().join("worktrees").canonicalize()?)
    );
    let preview = format!("runs/{rid}/preview");
    let apply = format!("runs/{rid}/apply");
    let undo = format!("runs/{rid}/undo");
    call(
        &app,
        &preview,
        Some(json!({"include":[{"attempt":"unknown","path":"../x"}]})),
        StatusCode::BAD_REQUEST,
    )
    .await;
    let review = call(&app, &preview, Some(json!({})), StatusCode::OK).await;
    assert!(review["diff"].as_str().unwrap().contains("+isolated"));
    assert!(!root.join("review.txt").exists());
    let grant = Some(json!({"preview":review["id"]}));
    std::fs::write(thread.root.join("review.txt"), "changed after preview")?;
    call(&app, &apply, grant, StatusCode::BAD_REQUEST).await;
    assert!(!root.join("review.txt").exists());
    let reviewed = call(&app, &preview, Some(json!({})), StatusCode::OK).await;
    let grant = Some(json!({"preview":reviewed["id"]}));
    let receipt = call(&app, &apply, grant.clone(), StatusCode::OK).await;
    call(&app, &apply, grant, StatusCode::BAD_REQUEST).await;
    assert_eq!(
        std::fs::read_to_string(root.join("review.txt"))?,
        "changed after preview"
    );
    let reverse = Some(json!({"receipt":receipt["id"]}));
    call(&app, &undo, reverse.clone(), StatusCode::OK).await;
    call(&app, &undo, reverse, StatusCode::BAD_REQUEST).await;
    assert!(!root.join("review.txt").exists());
    assert!(thread.root.join("review.txt").exists());
    Ok(())
}

#[tokio::test]
async fn unknown_recipient_fails_the_sender_only() {
    let dir = TempDir::new().unwrap();
    let (_, pid, app) = script(&dir);
    let r = launch(&app, &pid, "bad-mail!").await;
    assert_eq!(r["steps"][1]["state"], "failed");
    assert_eq!(r["steps"][2]["state"], "completed");
    assert_eq!(r["team"]["mail"], json!([]));
}

#[tokio::test]
async fn pending_write_gate_and_user_notes_survive_restart() -> Result<()> {
    let dir = TempDir::new()?;
    let reopen = || -> Result<_> {
        let store = Store::new(Connection::open(dir.path().join("test.sqlite"))?)?;
        let pid = store.project(dir.path())?;
        let host = Workbench::new(store, vec![Arc::new(Script)]);
        let app = local_app(&host, &dir, &pid);
        Ok((host, pid, app))
    };
    let before = {
        let (_, pid, app) = reopen()?;
        let r = launch(&app, &pid, "code! guidance!").await;
        let control = format!("runs/{}/control", r["id"].as_str().unwrap());
        let note = Some(json!({"action":"guide","id":id(),"text":"local input"}));
        for _ in 0..2 {
            call(&app, &control, note.clone(), StatusCode::OK).await;
        }
        r
    };
    let (host, _, _) = reopen()?;
    let rid = before["id"].as_str().unwrap();
    let pending = host.run_report(rid)?;
    assert!(pending.paused);
    assert_eq!(pending.team.unwrap().notes.len(), 1);
    let attempt = before["steps"][1]["attempt"].as_str().unwrap();
    assert!(host.allow_worktree(rid, attempt, dir.path()).await.is_err());
    use crate::orchestration::{Action, Phase};
    host.control_run(rid, Action::Resume)?;
    host.control_run(
        rid,
        Action::Resolve {
            attempt: attempt.into(),
            decision: "read".into(),
        },
    )?;
    let done = host.wait_run(rid, Duration::from_secs(5)).await?;
    assert_eq!(done.state, Phase::Completed);
    assert_eq!(
        done.steps[0].task.as_ref().unwrap().session,
        before["team"]["leader"]
    );
    Ok(())
}
