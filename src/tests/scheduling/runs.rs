use super::*;
mod teams;

struct ReadOnly;

#[async_trait]
impl Adapter for ReadOnly {
    fn descriptor(&self) -> Descriptor {
        Descriptor {
            id: "codex",
            model_selection: true,
            ..TestAgent.descriptor()
        }
    }
    async fn open(&self, _: OpenSession) -> Result<Box<dyn AgentSession>> {
        anyhow::bail!("unexpected writable worker")
    }
    async fn open_configured(
        &self,
        opts: OpenSession,
        read_only: bool,
    ) -> Result<Box<dyn AgentSession>> {
        ensure!(read_only, "expected read-only");
        TestAgent.open(opts).await
    }
}

fn plan(project: &str) -> Value {
    json!({"id":id(),"project":project,"parallel":2,"steps":[
        {"prompt":"@研究助手 检查证据"},
        {"prompt":"/review 校验假设"},
        {"prompt":"汇总","after":[0,1],"gate":"是否同意？"}
    ]})
}

async fn settle(host: &Workbench, step: &Value, allow: bool) -> String {
    let t = &step["task"];
    let sid = t["session"].as_str().unwrap();
    let key = t["request_id"].as_str().unwrap();
    let result = host
        .wait_request(sid, key, Duration::from_secs(5))
        .await
        .unwrap();
    let request = result.task.approvals[0]["id"].as_str().unwrap().to_string();
    host.control_request(
        sid,
        Some(key),
        if allow {
            Control::Decide {
                request: request.clone(),
                allow: true,
            }
        } else {
            Control::Cancel
        },
    )
    .unwrap();
    wait(host, sid, false).await;
    request
}

#[tokio::test]
async fn dispatches_in_parallel_then_waits_for_a_human_before_fan_in() {
    let (dir, _, _) = setup();
    let store = Store::new(Connection::open_in_memory().unwrap()).unwrap();
    let pid = store.project(dir.path()).unwrap();
    let host = Workbench::new(store, vec![Arc::new(ReadOnly)]);
    let app = local_app(&host, &dir, &pid);
    let spec = plan(&pid);
    let path = format!("runs/{}", spec["id"].as_str().unwrap());
    let launch = call(&app, "runs", Some(spec.clone()), StatusCode::OK).await;
    let again = call(&app, "runs", Some(spec.clone()), StatusCode::OK).await;
    let steps = &launch["steps"];
    assert_eq!(steps[0]["attempt"], again["steps"][0]["attempt"]);
    assert_ne!(steps[0]["task"]["session"], steps[1]["task"]["session"]);
    assert_eq!(steps[2]["state"], "blocked");
    let mut conflict = spec;
    conflict["parallel"] = json!(1);
    call(&app, "runs", Some(conflict), StatusCode::BAD_REQUEST).await;
    assert!(settle(&host, &steps[1], true).await.contains("只读检查"));
    assert!(
        settle(&host, &steps[0], true)
            .await
            .contains("说明证据与反例")
    );
    let ready = call(&app, &format!("{path}/wait"), None, StatusCode::OK).await;
    assert_eq!(ready["state"], "review");
    assert!(ready["steps"][2]["task"].is_null());
    let decision =
        json!({"action":"resolve","attempt":steps[2]["attempt"],"decision":"按来源合并"});
    let control = format!("{path}/control");
    let last = call(&app, &control, Some(decision.clone()), StatusCode::OK).await;
    call(&app, &control, Some(decision), StatusCode::BAD_REQUEST).await;
    let prompt = settle(&host, &last["steps"][2], true).await;
    assert_eq!(prompt.matches("hello world").count(), 2);
    assert!(prompt.contains("按来源合并"));
    let done = call(&app, &path, None, StatusCode::OK).await;
    assert_eq!(done["state"], "completed");
    assert_eq!(done["steps"][2]["task"]["answer"], "hello world");
}

fn local(dir: &TempDir) -> (Arc<Workbench>, String) {
    let store = Store::new(Connection::open(dir.path().join("state.db")).unwrap()).unwrap();
    let project = store.project(dir.path()).unwrap();
    (Workbench::new(store, vec![Arc::new(ReadOnly)]), project)
}

#[tokio::test]
async fn invalid_graphs_never_start_workers() {
    let dir = TempDir::new().unwrap();
    let (host, pid) = local(&dir);
    let app = local_app(&host, &dir, &pid);
    for after in [json!([0]), json!([2]), json!([1, 1]), json!([3])] {
        let mut bad = plan(&pid);
        bad["steps"][0]["after"] = after;
        call(&app, "runs", Some(bad), StatusCode::BAD_REQUEST).await;
    }
    for cap in [0, 5] {
        let mut bad = plan(&pid);
        bad["parallel"] = json!(cap);
        call(&app, "runs", Some(bad), StatusCode::BAD_REQUEST).await;
    }
    assert!(host.threads(None).unwrap().is_empty());
    assert!(host.recent_runs(&pid).unwrap().is_empty());
}

#[tokio::test]
async fn pause_limits_new_admission_and_cancel_cannot_target_later_chat() {
    let dir = TempDir::new().unwrap();
    let (host, pid) = local(&dir);
    let app = local_app(&host, &dir, &pid);
    let mut spec = plan(&pid);
    spec["parallel"] = json!(1);
    let path = format!("runs/{}", spec["id"].as_str().unwrap());
    let control = format!("{path}/control");
    let launch = call(&app, "runs", Some(spec), StatusCode::OK).await;
    assert_eq!(launch["steps"][1]["state"], "ready");
    call(
        &app,
        &control,
        Some(json!({"action":"pause"})),
        StatusCode::OK,
    )
    .await;
    let first = &launch["steps"][0];
    settle(&host, first, true).await;
    let sid = first["task"]["session"].as_str().unwrap();
    let later = host.send(sid.to_owned(), "followup".into(), None).unwrap();
    wait(&host, sid, true).await;
    let paused = call(&app, &path, None, StatusCode::OK).await;
    assert_eq!(paused["state"], "paused");
    assert!(paused["steps"][1]["task"].is_null());
    let resumed = call(
        &app,
        &control,
        Some(json!({"action":"resume"})),
        StatusCode::OK,
    )
    .await;
    let second = resumed["steps"][1]["task"]["session"].as_str().unwrap();
    wait(&host, second, true).await;
    call(
        &app,
        &control,
        Some(json!({"action":"cancel"})),
        StatusCode::OK,
    )
    .await;
    let stopped = call(&app, &format!("{path}/wait"), None, StatusCode::OK).await;
    assert_eq!(stopped["state"], "cancelled");
    assert_eq!(stopped["steps"][2]["state"], "cancelled");
    assert_eq!(
        host.task(sid, &later.request_id).unwrap().state,
        crate::scheduler::State::Waiting
    );
    host.control(sid, Control::Cancel).unwrap();
    wait(&host, sid, false).await;
    call(
        &app,
        &control,
        Some(json!({"action":"resume"})),
        StatusCode::BAD_REQUEST,
    )
    .await;
}

#[test]
fn restart_preserves_results_expires_approvals_and_requires_manual_retry() {
    let dir = TempDir::new().unwrap();
    let reopen = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    };
    let (path, old) = reopen().block_on(async {
        let (host, pid) = local(&dir);
        let app = local_app(&host, &dir, &pid);
        let spec = plan(&pid);
        let path = format!("runs/{}", spec["id"].as_str().unwrap());
        let launch = call(&app, "runs", Some(spec), StatusCode::OK).await;
        settle(&host, &launch["steps"][0], true).await;
        let second = launch["steps"][1].clone();
        wait(&host, second["task"]["session"].as_str().unwrap(), true).await;
        (path, second)
    });
    reopen().block_on(async {
        let (host, pid) = local(&dir);
        let app = local_app(&host, &dir, &pid);
        let control = format!("{path}/control");
        let old_report = call(&app, &path, None, StatusCode::OK).await;
        assert_eq!(old_report["state"], "paused");
        assert_eq!(old_report["steps"][0]["task"]["answer"], "hello world");
        assert_eq!(old_report["steps"][1]["state"], "interrupted");
        assert_eq!(old_report["steps"][1]["task"]["approvals"], json!([]));
        let retry = json!({"action":"retry","attempt":old["attempt"]});
        let paused = call(&app, &control, Some(retry.clone()), StatusCode::OK).await;
        assert!(paused["steps"][1]["task"].is_null());
        call(&app, &control, Some(retry), StatusCode::BAD_REQUEST).await;
        let fresh = call(
            &app,
            &control,
            Some(json!({"action":"resume"})),
            StatusCode::OK,
        )
        .await;
        assert_eq!(fresh["steps"][1]["number"], 2);
        assert_ne!(fresh["steps"][1]["task"]["session"], old["task"]["session"]);
        settle(&host, &fresh["steps"][1], true).await;
        let done = call(&app, &path, None, StatusCode::OK).await;
        assert_eq!(done["state"], "review");
        assert_eq!(host.threads(None).unwrap().len(), 3);
    });
}
