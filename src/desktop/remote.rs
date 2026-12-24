//! Desktop-only calls over the inherited runtime pipe.
use agent_adapter::{Control, ModelCatalog};
use agent_one::{
    domain::{Bot, Inference, Profile, Thread, Workspace},
    git::review::{Preview, Receipt as Applied, Selection},
    orchestration::{Action, Plan, Run, Summary},
    scheduler::{Activity, Pending, Receipt, Task},
    team::Goal,
    workbench::Workbench,
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(not(test))]
pub(crate) struct Remote(pub(super) super::ipc::Client);

// One list defines both the typed client and the server allowlist. "as" denotes
// an owned argument lent to the Workbench. "=> data" additionally binds that
// argument to the runtime directory before any worktree operation.
macro_rules! calls {
    (@owned $ty:ty as $owned:ty) => { $owned };
    (@owned $ty:ty) => { $ty };
    (@borrow $arg:ident as $owned:ty) => { &$arg };
    (@borrow $arg:ident) => { $arg };
    (@run sync $call:expr) => { $call? };
    (@run async $call:expr) => { $call.await? };
    (@client sync $name:ident ($($arg:ident: $ty:ty),*) -> $ret:ty $([$decode:ident])?) => {
        pub(super) fn $name(&self, $($arg:$ty),*) -> Result<$ret> {
            let value = self.0.call(stringify!($name), ($($arg,)*))?;
            $(let value = $decode(value)?;)?
            Ok(value)
        }
    };
    (@client async $name:ident ($($arg:ident: $ty:ty),*) -> $ret:ty $([$decode:ident])?) => {
        pub(super) async fn $name(&self, $($arg:$ty),*) -> Result<$ret> {
            let value = self.0.call_async(stringify!($name), ($($arg,)*)).await?;
            $(let value = $decode(value)?;)?
            Ok(value)
        }
    };
    ($($mode:ident $name:ident ($($arg:ident: $ty:ty $(as $owned:ty)?),*) -> $ret:ty
        $([$encode:ident, $decode:ident])? $(=> $runtime_dir:ident)?;)*) => {
        #[cfg(not(test))]
        impl Remote {
            pub(super) fn revision(&self) -> u64 {
                self.0.call("revision", ()).unwrap_or_default()
            }
            $(calls!(@client $mode $name($($arg: $ty),*) -> $ret $([$decode])?);)*
        }

        pub(super) async fn dispatch(host: &Arc<Workbench>, method: &str, args: Value, dir: &Path) -> Result<Value> {
            match method {
                "revision" => {
                    let () = serde_json::from_value(args)?;
                    Ok(Value::from(host.revision()))
                }
                $(stringify!($name) => {
                    let ($($arg,)*) : ($(calls!(@owned $ty $(as $owned)?),)*) =
                        Deserialize::deserialize(&args)?;
                    $(ensure!($runtime_dir.as_os_str() == dir.as_os_str(), "工作树数据目录与运行时不符");)?
                    let result: $ret = calls!(@run $mode host.$name($(calls!(@borrow $arg $(as $owned)?)),*));
                    $(let result = $encode(result);)?
                    Ok(serde_json::to_value(result)?)
                })*
                _ => bail!("未知的桌面请求"),
            }
        }
    };
}

calls! {
    sync settings() -> Workspace;
    sync save_settings(state: &Workspace as Workspace) -> ();
    sync projects() -> Vec<PathBuf>;
    sync project_path(project: &str) -> PathBuf;
    sync add_project(path: &Path as PathBuf) -> String;
    sync specialists(root: &Path as PathBuf) -> Vec<Bot>;
    sync save_specialist(root: &Path as PathBuf, name: &str, instructions: &str) -> ();
    sync create_native(project: &str, profile: &Profile as Profile) -> String;
    sync set_inference(sid: &str, choice: Inference) -> ();
    sync add_outputs(sid: &str, item: &str, paths: &[String] as Vec<String>) -> ();
    sync archive(sid: &str, archived: bool) -> ();
    sync threads(sid: Option<&str>) -> Vec<Thread> [pack_threads, unpack_threads];
    sync send(sid: String, text: String, key: Option<String>) -> Receipt;
    sync submit_composed(sid: String, text: String, refs: Vec<String>, picked: Vec<PathBuf>) -> Receipt;
    sync task(sid: &str, key: &str) -> Task [pack_task, unpack_task];
    sync control_request(sid: &str, key: Option<&str>, control: Control) -> ();
    sync resume_queue(sid: &str, key: &str) -> ();
    sync remove_queued(sid: &str, key: &str) -> ();
    sync recent_runs(project: &str) -> Vec<Summary>;
    sync launch_run(plan: Plan) -> Run [pack_run, unpack_run];
    sync run_report(rid: &str) -> Run [pack_run, unpack_run];
    sync control_run(rid: &str, action: Action) -> Run [pack_run, unpack_run];
    sync team_for(sid: &str) -> Option<Run> [pack_team, unpack_team];
    sync team_from_chat(goal: Goal, choice: Option<Inference>, refs: Vec<String>, picked: Vec<PathBuf>) -> Run [pack_run, unpack_run];
    sync team_followup(goal: Goal, choice: Option<Inference>, refs: Vec<String>, picked: Vec<PathBuf>, previous: String) -> Run [pack_run, unpack_run];
    async codex_models(root: &Path as PathBuf, bin: &str, provider: Option<&str>) -> ModelCatalog;
    async create_worktree(root: &Path as PathBuf, data: &Path as PathBuf, branch: &str) -> (String, PathBuf) => data;
    async allow_worktree(rid: &str, attempt: &str, data: &Path as PathBuf) -> Run [pack_run, unpack_run] => data;
    async preview_team(rid: &str, include: Option<Vec<Selection>>) -> Preview;
    async apply_team(rid: &str, preview: &str) -> Applied;
    async undo_team(rid: &str, receipt: &str) -> ();
}

// These fields deliberately stay out of Web responses and saved settings.
#[derive(Serialize, Deserialize)]
struct NativeThread {
    thread: Thread,
    team_member: bool,
    team_running: bool,
    team_waiting: bool,
    queued: usize,
    pending: Vec<(Pending, bool)>,
    steps: Vec<Option<usize>>,
}

fn pack_threads(threads: Vec<Thread>) -> Vec<NativeThread> {
    threads
        .into_iter()
        .map(|mut thread| NativeThread {
            team_member: thread.team_member,
            team_running: thread.team_running,
            team_waiting: thread.team_waiting,
            queued: thread.queued,
            pending: std::mem::take(&mut thread.pending)
                .into_iter()
                .map(|p| {
                    let composed = p.composed;
                    (p, composed)
                })
                .collect(),
            steps: thread.turns.iter().map(|t| t.team_step).collect(),
            thread,
        })
        .collect()
}

fn unpack_threads(rows: Vec<NativeThread>) -> Result<Vec<Thread>> {
    rows.into_iter()
        .map(|row| {
            let mut thread = row.thread;
            thread.team_member = row.team_member;
            thread.team_running = row.team_running;
            thread.team_waiting = row.team_waiting;
            thread.queued = row.queued;
            thread.pending = row
                .pending
                .into_iter()
                .map(|(mut pending, composed)| {
                    pending.composed = composed;
                    pending
                })
                .collect();
            ensure!(thread.turns.len() == row.steps.len(), "会话与回合数量不符");
            for (turn, step) in thread.turns.iter_mut().zip(row.steps) {
                turn.team_step = step;
            }
            Ok(thread)
        })
        .collect()
}

#[derive(Serialize, Deserialize)]
struct NativeTask {
    task: Task,
    last_start: usize,
    activity: Option<Activity>,
}

fn pack_task(mut task: Task) -> NativeTask {
    NativeTask {
        last_start: task.last_start,
        activity: task.activity.take(),
        task,
    }
}

fn unpack_task(row: NativeTask) -> Result<Task> {
    let mut task = row.task;
    ensure!(
        task.answer.is_char_boundary(row.last_start),
        "任务消息位置无效"
    );
    task.last_start = row.last_start;
    task.activity = row.activity;
    Ok(task)
}

#[derive(Serialize, Deserialize)]
struct NativeRun {
    run: Run,
    tasks: Vec<Option<NativeTask>>,
}

fn pack_run(mut run: Run) -> NativeRun {
    let tasks = run
        .steps
        .iter_mut()
        .map(|s| s.task.take().map(pack_task))
        .collect();
    NativeRun { run, tasks }
}

fn unpack_run(row: NativeRun) -> Result<Run> {
    let mut run = row.run;
    ensure!(run.steps.len() == row.tasks.len(), "步骤与任务数量不符");
    for (step, task) in run.steps.iter_mut().zip(row.tasks) {
        step.task = task.map(unpack_task).transpose()?;
    }
    Ok(run)
}

fn pack_team(run: Option<Run>) -> Option<NativeRun> {
    run.map(pack_run)
}

fn unpack_team(row: Option<NativeRun>) -> Result<Option<Run>> {
    row.map(unpack_run).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_one::{
        domain::Turn,
        git::review::Choice,
        orchestration::{Phase, Step, StepSpec},
        scheduler::State,
        store::Store,
    };
    use serde_json::{from_value, json, to_value};

    #[test]
    fn native_state_roundtrips_without_exposing_private_fields_in_web_json() -> Result<()> {
        let thread = Thread {
            team_running: true,
            team_waiting: true,
            queued: 1,
            pending: vec![Pending {
                request_id: "queued".into(),
                text: "下一项".into(),
                paused: false,
                reason: None,
                composed: true,
            }],
            turns: vec![Turn {
                team_step: Some(2),
                ..Turn::default()
            }],
            ..Thread::default()
        };
        let task = Task {
            session: "member".into(),
            request_id: "work".into(),
            state: State::Running,
            text: "执行任务".into(),
            answer: "进度\n\n结论".into(),
            last_start: "进度\n\n".len(),
            activity: Some(Activity {
                title: "检查".into(),
                detail: "最新输出".into(),
                status: "inProgress".into(),
            }),
            outputs: vec![],
            error: None,
            approvals: vec![],
        };
        assert!(to_value(&thread)?.get("team_running").is_none());
        assert!(to_value(&task)?.get("activity").is_none());
        let threads = unpack_threads(from_value(to_value(pack_threads(vec![thread]))?)?)?;
        let thread = &threads[0];
        assert!(thread.team_running && thread.team_waiting && thread.queued == 1);
        assert!(thread.pending[0].composed);
        assert_eq!(thread.turns[0].team_step, Some(2));
        let run = Run {
            team: None,
            id: "run".into(),
            project: "project".into(),
            parallel: 1,
            paused: false,
            steps: vec![Step {
                spec: StepSpec {
                    prompt: "检查".into(),
                    after: vec![],
                    gate: None,
                },
                attempt: "step".into(),
                number: 1,
                decision: None,
                worktree: None,
                task: Some(task),
                error: None,
                state: Phase::Running,
            }],
            state: Phase::Running,
        };
        let mut response = to_value(pack_team(Some(run)))?;
        let run = unpack_team(from_value(response.clone())?)?.unwrap();
        let task = run.steps[0].task.as_ref().unwrap();
        assert_eq!(task.last_message(), "结论");
        assert_eq!(task.activity.as_ref().unwrap().detail, "最新输出");
        response["tasks"][0]["last_start"] = json!(1);
        assert!(unpack_team(from_value(response)?).is_err());
        Ok(())
    }

    #[test]
    fn preview_survives_transport_with_only_file_selections() -> Result<()> {
        let preview = Preview {
            id: "preview".into(),
            project: "project".into(),
            branch: "feature".into(),
            choices: vec![Choice {
                file: Selection {
                    attempt: "dev".into(),
                    path: "README.md".into(),
                },
                agent: "文档".into(),
                status: "M".into(),
                selected: true,
            }],
            conflicts: vec![],
            skipped: 0,
            warning: None,
            diff: "diff".into(),
        };
        assert_eq!(from_value::<Preview>(to_value(&preview)?)?, preview);
        Ok(())
    }

    #[tokio::test]
    async fn only_known_methods_with_typed_parameters_reach_the_workbench() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let host = Workbench::new(Store::new(rusqlite::Connection::open_in_memory()?)?, vec![]);
        let dir = temp.path();
        assert!(dispatch(&host, "create", json!([]), dir).await.is_err());
        assert!(
            dispatch(&host, "add_project", json!([12]), dir)
                .await
                .is_err()
        );
        assert!(
            dispatch(&host, "add_project", json!([dir, false]), dir)
                .await
                .is_err()
        );
        assert!(host.projects()?.is_empty());
        let project = dispatch(&host, "add_project", json!([dir]), dir).await?;
        let sid = dispatch(
            &host,
            "create_native",
            json!([project, Profile::default()]),
            dir,
        )
        .await?;
        let threads = unpack_threads(from_value(
            dispatch(&host, "threads", json!([sid]), dir).await?,
        )?)?;
        assert_eq!(threads[0].id, sid);
        assert_eq!(
            dispatch(&host, "revision", Value::Null, dir).await?,
            host.revision()
        );
        Ok(())
    }

    #[tokio::test]
    async fn worktree_locations_are_bound_to_the_runtime_data_directory() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let foreign = dir.join("other");
        let host = Workbench::new(Store::new(rusqlite::Connection::open_in_memory()?)?, vec![]);
        for (method, args) in [
            ("allow_worktree", json!(["missing-run", "invalid", foreign])),
            ("create_worktree", json!([dir, foreign, ""])),
        ] {
            let error = dispatch(&host, method, args, dir).await.unwrap_err();
            assert_eq!(error.to_string(), "工作树数据目录与运行时不符");
            assert!(!foreign.exists());
        }
        Ok(())
    }
}
