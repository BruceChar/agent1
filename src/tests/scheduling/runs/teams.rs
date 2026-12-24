use super::*;
use anyhow::Context;
use tokio::sync::Barrier;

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

struct Script(Arc<Barrier>);
struct Worker(String, std::path::PathBuf, bool, Arc<Barrier>);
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
            self.0.clone(),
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
        let proposal;
        let large;
        if text.contains("followup!") {
            let input: Value = serde_json::from_str(text.lines().last().unwrap())?;
            let prior = &input["previous_delivery"];
            ensure!(
                prior["goal"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("extended-report!") && s.len() <= 2048)
            );
            ensure!(
                prior["answer"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("prior report") && s.len() <= 8192)
            );
            ensure!(prior["answer_truncated"] == true && prior["goal_truncated"] == true);
            ensure!(!text.contains("do-not-send"));
        }
        if text.contains("roster!") {
            let input: Value = serde_json::from_str(text.lines().last().unwrap())?;
            let context = &input["workbench"];
            ensure!(!text.contains("private-skill") && !text.contains("private-service"));
            if text.contains("[team:plan]") || text.contains("[team:review]") {
                ensure!(context["manager"]["instructions"] == "manager-style");
                ensure!(context["counts"]["projects"].is_number());
                ensure!(text.contains("manual-role"));
                if text.contains("reuse!") {
                    ensure!(text.contains("edited-local-role"));
                }
            } else if text.contains("[team:work]") {
                ensure!(!text.contains("manager-style"));
                ensure!(text.contains("tty=true"));
                let role = &context["specialist"];
                ensure!(input["agent"] == role["name"]);
                if input["agent"] == "A" {
                    ensure!(role["instructions"] == "manual-role");
                } else if text.contains("reuse!") {
                    ensure!(role["instructions"] == "edited-local-role");
                }
            } else if text.contains("[team:verify]") {
                ensure!(context.is_null());
                ensure!(!text.contains("manager-style") && !text.contains("manual-role"));
            }
            if text.contains("isolated!") {
                ensure!(!text.contains("edited-local-role"));
            }
        }
        if text.contains("progress!") {
            emit(Event::Text {
                item: "progress".into(),
                text: "正在核对\n\n执行中".into(),
                replace: false,
            })?;
            emit(Event::Activity {
                item: "read".into(),
                title: "检查文件".into(),
                detail: "日志".repeat(800),
                status: "inProgress".into(),
            })?;
            emit(Event::ActivityDelta {
                item: "read".into(),
                detail: "最新进度".into(),
            })?;
        }
        let answer = if text.contains("[team:plan]") {
            if text.contains("invalid!") {
                r#"{"tasks":[{"agent":"outside","prompt":"x","bin":"sh"}]}"#
            } else if text.contains("custom-plan!") {
                proposal = std::fs::read_to_string(self.1.join("plan.json"))?;
                &proposal
            } else if text.contains("code!") {
                r#"{"tasks":[{"agent":"dev","prompt":"write sample","write":true}]}"#
            } else {
                r#"{"tasks":[{"agent":"A","prompt":"compare"},{"agent":"B","prompt":"verify"}]}"#
            }
        } else if text.contains("[team:verify]") {
            ensure!(self.2, "verifier must be read-only");
            ensure!(!text.contains("正在核对"), "progress polluted evidence");
            let input: Value = serde_json::from_str(text.lines().last().unwrap())?;
            let prior = input["previous_audit"].is_object();
            if prior && text.contains("readonly-repair!") {
                let evidence = &input["evidence"][0];
                ensure!(evidence["isolated_write"] == false);
                ensure!(
                    evidence["workspace_source"] == 1 && evidence["rework_of"] == 1,
                    "worktree origin missing"
                );
            }
            let reject = text.contains("reject!") || text.contains("repair!") && !prior;
            let mut checks = input["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    json!({"step":e["step"],"passed":!(reject && (e["agent"]=="A" || e["agent"]=="dev")),
                    "evidence":if reject && e["agent"]=="A" {"补充边界证据"} else {"核对完成"}})
                })
                .collect::<Vec<_>>();
            if text.contains("invalid-audit!") && !self.1.join("ready").exists() {
                checks.clear();
            }
            proposal =
                json!({"goal_passed":!reject,"reason":"逐项复核","checks":checks}).to_string();
            &proposal
        } else if text.contains("[team:final]") {
            if text.contains("repair!") {
                ensure!(text.contains("核对完成"), "missing independent verdict");
            }
            if text.contains("custom-plan!") {
                ensure!(text.contains("验收证据") && text.contains("reviewed"));
            }
            if text.contains("empty-final!") && !self.1.join("ready").exists() {
                return Ok(Outcome::Completed);
            }
            if text.contains("extended-report!") && !text.contains("followup!") {
                large = format!("prior report {} do-not-send", "资".repeat(4096));
                &large
            } else if text.contains("blank-final!") {
                " "
            } else {
                "final report"
            }
        } else if text.contains("[team:review]") {
            if text.contains("custom-plan!") {
                ensure!(text.contains("验收证据"), "missing review criteria");
                r#"{"tasks":[]}"#
            } else if text.contains("code!") || text.contains("second opinion") {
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
        } else if text.contains("custom-plan!") {
            let input: Value = serde_json::from_str(text.lines().last().unwrap())?;
            if input["rework_of"].is_number() {
                ensure!(text.contains("补充边界证据"), "missing rejection reason");
            }
            if text.contains("parallel!") && input["agent"] != "B" {
                // Neither parent can finish unless both have actually started.
                tokio::time::timeout(Duration::from_secs(3), self.3.wait()).await?;
            }
            match input["agent"].as_str().unwrap() {
                "A" if text.contains("empty-work!") && !text.contains("retry!") => "  ",
                "A" if text.contains("bad-mail!") => {
                    r#"{"answer":"cost","messages":[{"to":"unknown","kind":"ask","body":"x"}]}"#
                }
                "A" => {
                    large = "资".repeat(3000);
                    &large
                }
                "B" => {
                    ensure!(input["acceptance"] == "验收证据", "missing criteria");
                    let deps = input["dependencies"].as_array().context("missing inputs")?;
                    ensure!(deps.len() == 2, "incomplete inputs");
                    ensure!(deps[0]["agent"] == "A" && deps[0]["truncated"] == true);
                    ensure!(deps[0]["answer"] == "资".repeat(8192 / 3));
                    ensure!(deps[1]["agent"] == "C" && deps[1]["answer"] == "checked");
                    "reviewed"
                }
                _ => "checked",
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
    script_with_db(dir, Connection::open_in_memory().unwrap()).unwrap()
}

fn script_with_db(dir: &TempDir, db: Connection) -> Result<(Arc<Workbench>, String, Router)> {
    let store = Store::new(db)?;
    let pid = store.project(dir.path())?;
    let host = Workbench::new(store, vec![Arc::new(Script(Arc::new(Barrier::new(2))))]);
    let app = local_app(&host, dir, &pid);
    Ok((host, pid, app))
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
async fn followup_binds_to_a_completed_leader_in_the_same_project() -> Result<()> {
    use crate::orchestration::Phase;
    use crate::team::Goal;
    let dir = TempDir::new()?;
    let (host, pid, app) = script(&dir);
    let goal = format!("extended-report! {} do-not-send", "字".repeat(1200));
    let first = launch(&app, &pid, &goal).await;
    assert_eq!(first["state"], "completed");
    let leader = first["team"]["leader"].as_str().unwrap();
    let member = first["steps"][1]["task"]["session"].as_str().unwrap();
    let other = TempDir::new()?;
    let other_pid = host.add_project(other.path())?;
    let failed = launch(&app, &pid, "invalid!").await;
    let key = id();
    let goal = |project: &str| Goal {
        id: key.clone(),
        project: project.into(),
        goal: "followup!".into(),
    };
    let start = |project: &str, previous: &str| {
        host.team_followup(goal(project), None, vec![], vec![], previous.into())
    };
    let before = host.threads(None)?.len();
    assert!(start(&other_pid, leader).is_err());
    assert!(start(&pid, member).is_err());
    assert!(start(&pid, failed["team"]["leader"].as_str().unwrap()).is_err());
    assert_eq!(host.threads(None)?.len(), before);
    let next = start(&pid, leader)?;
    let successor = next.team.as_ref().unwrap();
    assert_ne!(successor.leader, leader);
    assert_eq!(successor.previous_leader.as_deref(), Some(leader));
    assert_eq!(start(&pid, leader)?.team.unwrap().leader, successor.leader);
    assert!(
        host.team_from_chat(goal(&pid), None, vec![], vec![])
            .is_err()
    );
    let done = host.wait_run(&next.id, Duration::from_secs(5)).await?;
    assert_eq!(done.state, Phase::Completed, "{done:?}");
    Ok(())
}

#[tokio::test]
async fn coordinator_delegates_by_role_without_granting_a_bots_capabilities() -> Result<()> {
    let dir = TempDir::new()?;
    let other = TempDir::new()?;
    let (host, pid, app) = script(&dir);
    let mut settings = host.settings()?;
    settings.bots[0].instructions = "manager-style".into();
    settings.bots[0]
        .skills
        .push(settings.skills[0].name.clone());
    settings.skills[0].body = "private-skill".into();
    settings.bots[1].name = "A".into();
    settings.bots[1].instructions = "manual-role".into();
    settings.bots[1].servers.push("private-service".into());
    host.save_settings(&settings)?;
    let first = launch(&app, &pid, "roster!").await;
    assert_eq!(first["state"], "completed", "{first}");
    let roles = host.specialists(dir.path())?;
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0].name, "B");
    assert!(roles[0].skills.is_empty() && roles[0].servers.is_empty());
    assert!(!roles[0].instructions.contains("verify"));
    assert!(host.save_specialist(dir.path(), "B", "  ").is_err());
    assert!(
        host.save_specialist(dir.path(), "B", &"x".repeat(4097))
            .is_err()
    );
    host.save_specialist(dir.path(), "B", "edited-local-role")?;
    let reused = launch(&app, &pid, "roster! reuse!").await;
    assert_eq!(reused["state"], "completed", "{reused}");
    assert_eq!(
        host.specialists(dir.path())?[0].instructions,
        "edited-local-role"
    );
    let project = host.add_project(other.path())?;
    assert!(host.specialists(other.path())?.is_empty());
    assert!(
        host.save_specialist(other.path(), "B", "wrong project")
            .is_err()
    );
    let isolated = launch(&app, &project, "roster! isolated!").await;
    assert_eq!(isolated["state"], "completed", "{isolated}");
    Ok(())
}

#[tokio::test]
async fn progress_items_do_not_override_team_protocol_or_fill_an_empty_summary() -> Result<()> {
    let dir = TempDir::new()?;
    let (host, pid, app) = script(&dir);
    let report = launch(&app, &pid, "progress!").await;
    assert_eq!(report["state"], "completed", "{report}");
    assert_eq!(report["team"]["mail"][1]["body"], "verified proof");
    let task = &report["steps"][9]["task"];
    assert_eq!(task["answer"], "正在核对\n\n执行中\n\nfinal report");
    assert!(task.get("activity").is_none());
    let run = host.run_report(report["id"].as_str().unwrap())?;
    let summary = run.steps[9].task.as_ref().unwrap();
    assert_eq!(summary.last_message(), "final report");
    assert_eq!(summary.commentary(), "正在核对\n\n执行中");
    let activity = summary.activity.as_ref().unwrap();
    assert_eq!(activity.title, "检查文件");
    assert_eq!(activity.status, "inProgress");
    assert_eq!(activity.detail.chars().count(), 1024);
    assert!(activity.detail.ends_with("最新进度"));
    let blank = launch(&app, &pid, "progress! blank-final!").await;
    assert_eq!(blank["state"], "failed");
    assert_eq!(blank["team"]["duties"][9]["stage"], "final");
    assert!(
        blank["steps"][9]["error"]
            .as_str()
            .unwrap()
            .contains("汇总")
    );
    Ok(())
}

#[tokio::test]
async fn goal_to_plan_messages_reassignment_and_final_answer() {
    let dir = TempDir::new().unwrap();
    let (host, pid, app) = script(&dir);
    let report = launch(&app, &pid, "audit").await;
    assert_eq!(report["state"], "completed", "{report}");
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 10);
    assert_eq!(steps[1]["task"]["session"], steps[4]["task"]["session"]);
    assert_eq!(steps[2]["task"]["session"], steps[3]["task"]["session"]);
    assert_eq!(steps[2]["task"]["session"], steps[6]["task"]["session"]);
    assert_eq!(steps[4]["task"]["answer"], "proof received");
    assert_eq!(report["team"]["mail"][1]["kind"], "reply");
    assert_eq!(report["team"]["duties"][8]["stage"], "verify");
    assert_eq!(steps[9]["task"]["session"], report["team"]["leader"]);
    assert_eq!(steps[9]["task"]["answer"], "final report");
    assert_eq!(host.threads(None).unwrap().len(), 4);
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

fn review_plan(dir: &TempDir, gate: bool) -> Result<()> {
    std::fs::write(
        dir.path().join("plan.json"),
        json!({"tasks":[
            {"agent":"B","prompt":"review","after":["A","C"],"acceptance":"验收证据","write":gate},
            {"agent":"C","prompt":"check"},
            {"agent":"A","prompt":"collect"}
        ]})
        .to_string(),
    )?;
    Ok(())
}

#[tokio::test]
async fn independent_audit_repairs_only_rejected_tasks_and_their_dependents() -> Result<()> {
    let dir = TempDir::new()?;
    let (_, pid, app) = script(&dir);
    review_plan(&dir, false)?;
    let r = launch(&app, &pid, "custom-plan! repair!").await;
    assert_eq!(r["state"], "completed", "{r}");
    let audits = r["team"]["audits"].as_array().context("missing audit")?;
    assert_eq!(audits.len(), 2);
    assert_eq!(audits[0]["goal_passed"], false);
    assert_eq!(audits[1]["goal_passed"], true);
    let duties = &r["team"]["duties"];
    assert_eq!(duties[6]["rework_of"], 1);
    assert_eq!(duties[7]["rework_of"], 3);
    assert_eq!(r["steps"][6]["after"], json!([5, 7, 2]));
    assert!(r["steps"][8]["task"]["session"].is_string());
    for i in [5, 8] {
        assert_eq!(duties[i]["stage"], "verify");
        for j in 0..i {
            assert_ne!(
                r["steps"][i]["task"]["session"],
                r["steps"][j]["task"]["session"]
            );
        }
    }
    assert_eq!(r["steps"][9]["task"]["answer"], "final report");
    Ok(())
}

#[tokio::test]
async fn rejected_goal_cannot_finalize_or_apply_changes() -> Result<()> {
    let dir = TempDir::new()?;
    let (host, pid, app) = script(&dir);
    review_plan(&dir, false)?;
    let r = launch(&app, &pid, "custom-plan! reject!").await;
    assert_eq!(r["state"], "rejected");
    assert_eq!(
        r["team"]["duties"].as_array().unwrap().last().unwrap()["stage"],
        "verify"
    );
    let rid = r["id"].as_str().unwrap();
    assert!(host.preview_team(rid, None).await.is_err());
    assert!(
        host.control_run(rid, crate::orchestration::Action::Resume)
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn incomplete_audit_is_retryable_without_repeating_the_workers() -> Result<()> {
    use crate::orchestration::{Action, Phase};
    let dir = TempDir::new()?;
    let (host, pid, app) = script(&dir);
    review_plan(&dir, false)?;
    let r = launch(&app, &pid, "custom-plan! invalid-audit!").await;
    assert_eq!(r["state"], "failed");
    let rid = r["id"].as_str().unwrap();
    assert!(
        host.control_run(
            rid,
            Action::Guide {
                id: id(),
                text: "change".into()
            }
        )
        .is_err()
    );
    std::fs::write(dir.path().join("ready"), "")?;
    host.control_run(
        rid,
        Action::Retry {
            attempt: r["steps"][5]["attempt"].as_str().unwrap().into(),
        },
    )?;
    let done = host.wait_run(rid, Duration::from_secs(5)).await?;
    assert_eq!(done.state, Phase::Completed);
    assert_eq!(done.steps[5].number, 2);
    assert_ne!(
        done.steps[5].task.as_ref().unwrap().session,
        r["steps"][5]["task"]["session"]
    );
    assert!(done.steps[..5].iter().all(|s| s.number == 1));
    Ok(())
}

#[tokio::test]
async fn independent_parents_run_concurrently_before_review_and_summary() -> Result<()> {
    let dir = TempDir::new()?;
    let (_, pid, app) = script(&dir);
    review_plan(&dir, false)?;
    let r = launch(&app, &pid, "custom-plan! parallel!").await;
    assert_eq!(r["state"], "completed", "{r}");
    assert_eq!(r["steps"][1]["task"]["answer"], "reviewed");
    assert_eq!(r["steps"][6]["task"]["answer"], "final report");
    Ok(())
}

#[tokio::test]
async fn dependent_review_waits_for_valid_results_then_uses_only_the_new_attempt() -> Result<()> {
    use crate::orchestration::{Action, Phase};
    let dir = TempDir::new()?;
    let data = TempDir::new()?;
    let reopen = || script_with_db(&dir, Connection::open(data.path().join("test.sqlite"))?);
    review_plan(&dir, true)?;
    for goal in ["custom-plan! bad-mail!", "custom-plan! empty-work!"] {
        let (host, pid, app) = reopen()?;
        let r = launch(&app, &pid, goal).await;
        assert_eq!(r["steps"][3]["state"], "failed", "{r}");
        assert_eq!(r["steps"][1]["state"], "blocked");
        assert_eq!(r["steps"][1]["after"], json!([0, 3, 2]));
        assert!(r["steps"][1]["task"].is_null());
        assert_eq!(r["team"]["duties"][1]["acceptance"], "验收证据");
        if goal.contains("bad-mail!") {
            continue;
        }
        let rid = r["id"].as_str().unwrap();
        host.control_run(
            rid,
            Action::Guide {
                id: id(),
                text: "retry!".into(),
            },
        )?;
        host.control_run(
            rid,
            Action::Retry {
                attempt: r["steps"][3]["attempt"].as_str().unwrap().into(),
            },
        )?;
        let ready = host.wait_run(rid, Duration::from_secs(5)).await?;
        assert_eq!(ready.steps[1].state, Phase::Review);
        drop(app);
        drop(host);
        let (host, _, _) = reopen()?;
        assert!(host.run_report(rid)?.paused);
        let resumed = host.control_run(rid, Action::Resume)?;
        assert_eq!(resumed.steps[1].state, Phase::Review);
        for i in [2, 3] {
            assert_eq!(
                resumed.steps[i].task.as_ref().unwrap().request_id,
                ready.steps[i].task.as_ref().unwrap().request_id
            );
        }
        host.control_run(
            rid,
            Action::Resolve {
                attempt: ready.steps[1].attempt.clone(),
                decision: "只读".into(),
            },
        )?;
        let done = host.wait_run(rid, Duration::from_secs(5)).await?;
        assert_eq!(done.state, Phase::Completed, "{done:?}");
        assert_eq!(done.steps[1].task.as_ref().unwrap().answer, "reviewed");
        assert_eq!(done.steps[2].number, 1);
        assert_eq!(done.steps[3].number, 2);
    }
    Ok(())
}

#[tokio::test]
async fn empty_independent_result_fails_even_while_a_peer_waits_for_approval() -> Result<()> {
    let dir = TempDir::new()?;
    let (host, pid, app) = script(&dir);
    std::fs::write(
        dir.path().join("plan.json"),
        json!({"tasks":[
            {"agent":"A","prompt":"collect"},
            {"agent":"C","prompt":"check","write":true}
        ]})
        .to_string(),
    )?;
    let r = launch(&app, &pid, "custom-plan! empty-work!").await;
    let rid = r["id"].as_str().unwrap();
    let task = &r["steps"][1]["task"];
    host.wait_request(
        task["session"].as_str().unwrap(),
        task["request_id"].as_str().unwrap(),
        Duration::from_secs(5),
    )
    .await?;
    let current = host.run_report(rid)?;
    assert_eq!(current.steps[1].state, crate::orchestration::Phase::Failed);
    assert_eq!(current.steps[2].state, crate::orchestration::Phase::Review);
    Ok(())
}

#[tokio::test]
async fn invalid_dependencies_and_criteria_reject_the_whole_wave() -> Result<()> {
    let dir = TempDir::new()?;
    let (host, pid, app) = script(&dir);
    for (parents, acceptance) in [
        (json!(["A"]), "ok"),
        (json!(["B"]), "ok"),
        (json!(["C", "C"]), "ok"),
        (json!(["unknown"]), "ok"),
        (json!([]), " "),
        (json!([]), &"x".repeat(1025)),
    ] {
        std::fs::write(
            dir.path().join("plan.json"),
            json!({"tasks":[
                {"agent":"A","prompt":"a","after":parents,"acceptance":acceptance},
                {"agent":"B","prompt":"b","after":["A"]},
                {"agent":"C","prompt":"c"}
            ]})
            .to_string(),
        )?;
        let r = launch(&app, &pid, "custom-plan!").await;
        assert_eq!(r["state"], "failed", "{r}");
        assert_eq!(r["steps"].as_array().unwrap().len(), 1);
        assert!(r["steps"][0]["error"].is_string());
    }
    assert_eq!(host.threads(None)?.len(), 6);
    Ok(())
}

#[tokio::test]
async fn empty_final_requires_retry_of_only_the_summary() -> Result<()> {
    use crate::orchestration::{Action, Phase};
    let dir = TempDir::new()?;
    let (host, pid, app) = script(&dir);
    let r = launch(&app, &pid, "empty-final!").await;
    assert_eq!(r["state"], "failed");
    let last = r["steps"].as_array().unwrap().last().unwrap();
    assert!(last["error"].is_string());
    std::fs::write(dir.path().join("ready"), "")?;
    let rid = r["id"].as_str().unwrap();
    host.control_run(
        rid,
        Action::Retry {
            attempt: last["attempt"].as_str().unwrap().into(),
        },
    )?;
    let done = host.wait_run(rid, Duration::from_secs(5)).await?;
    assert_eq!(done.state, Phase::Completed);
    let (summary, prior) = done.steps.split_last().unwrap();
    assert_eq!(summary.number, 2);
    assert_eq!(summary.task.as_ref().unwrap().answer, "final report");
    assert!(prior.iter().all(|s| s.number == 1));
    Ok(())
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
    let repair = launch(&app, &project, "code! readonly-repair!").await;
    let repair_id = repair["id"].as_str().unwrap();
    let original = repair["steps"][1]["attempt"].as_str().unwrap();
    host.allow_worktree(repair_id, original, dir.path()).await?;
    let pending = host.wait_run(repair_id, Duration::from_secs(8)).await?;
    assert_eq!(pending.state, crate::orchestration::Phase::Review);
    assert_eq!(pending.steps.len(), 5);
    assert!(pending.steps[4].worktree.is_none());
    assert!(
        host.allow_worktree(repair_id, original, dir.path())
            .await
            .is_err()
    );
    host.control_run(
        repair_id,
        crate::orchestration::Action::Resolve {
            attempt: pending.steps[4].attempt.clone(),
            decision: "只读继续".into(),
        },
    )?;
    let closed = host.wait_run(repair_id, Duration::from_secs(5)).await?;
    assert_eq!(
        closed.state,
        crate::orchestration::Phase::Completed,
        "{closed:?}"
    );
    assert!(host.preview_team(repair_id, None).await.is_err());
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
async fn unknown_recipient_fails_the_sender_only() -> Result<()> {
    let dir = TempDir::new().unwrap();
    let (host, pid, app) = script(&dir);
    let r = launch(&app, &pid, "bad-mail!").await;
    assert_eq!(r["steps"][1]["state"], "failed");
    // The sender can now fail before its independent peer has finished.
    let task = &r["steps"][2]["task"];
    host.wait_request(
        task["session"].as_str().unwrap(),
        task["request_id"].as_str().unwrap(),
        Duration::from_secs(5),
    )
    .await?;
    let report = host.run_report(r["id"].as_str().unwrap())?;
    assert_eq!(
        report.steps[2].state,
        crate::orchestration::Phase::Completed
    );
    assert!(report.team.unwrap().mail.is_empty());
    Ok(())
}

#[tokio::test]
async fn pending_write_gate_and_user_notes_survive_restart() -> Result<()> {
    let dir = TempDir::new()?;
    let reopen = || script_with_db(&dir, Connection::open(dir.path().join("test.sqlite"))?);
    let before = {
        let (owner, pid, app) = reopen()?;
        let r = launch(&app, &pid, "code! guidance!").await;
        assert!(
            owner.has_active_requests(),
            "the pending write gate needs the owner"
        );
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
    assert!(!host.has_active_requests());
    assert_eq!(pending.team.unwrap().notes.len(), 1);
    let attempt = before["steps"][1]["attempt"].as_str().unwrap();
    assert!(host.allow_worktree(rid, attempt, dir.path()).await.is_err());
    use crate::orchestration::{Action, Phase};
    host.control_run(rid, Action::Resume)?;
    assert!(host.has_active_requests());
    host.control_run(
        rid,
        Action::Resolve {
            attempt: attempt.into(),
            decision: "read".into(),
        },
    )?;
    let done = host.wait_run(rid, Duration::from_secs(5)).await?;
    assert_eq!(done.state, Phase::Completed);
    assert!(!host.has_active_requests());
    assert_eq!(
        done.steps[0].task.as_ref().unwrap().session,
        before["team"]["leader"]
    );
    Ok(())
}
