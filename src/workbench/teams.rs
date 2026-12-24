use super::*;
use crate::{
    domain::Model,
    orchestration::{Phase, Plan, Run, StepSpec},
    store::Admission,
    team::{Goal, Team},
};
use std::path::Path;

impl Workbench {
    pub fn launch_team(self: &Arc<Self>, goal: Goal) -> Result<Run> {
        self.team_from_chat(goal, None, vec![], vec![])
    }

    pub fn team_from_chat(
        self: &Arc<Self>,
        goal: Goal,
        choice: Option<Inference>,
        refs: Vec<String>,
        picked: Vec<std::path::PathBuf>,
    ) -> Result<Run> {
        let plan = Plan {
            id: goal.id,
            project: goal.project,
            parallel: 3,
            steps: vec![StepSpec {
                prompt: goal.goal,
                after: vec![],
                gate: None,
            }],
        };
        plan.validate()?;
        let mut inner = self.inner.lock().unwrap();
        if inner.store.has_run(&plan.id)? {
            let run = inner.store.run_report(&plan.id)?;
            ensure!(
                run.team.is_some()
                    && run.project == plan.project
                    && run.steps[0].spec == plan.steps[0],
                "ID 已绑定到另一个任务"
            );
            return Ok(run);
        }
        let root = inner.store.path(&plan.project)?;
        ensure!(root.is_dir(), "项目目录不存在");
        files::prepare_picked(&root, &refs, &picked, true)?;
        let settings = inner.store.settings()?;
        let mut model = settings.model.clone();
        ensure!(model.engine == Engine::Codex, "团队协作需要选择 Codex");
        if let Some(inference) = choice.or(settings.chat_choice.clone()) {
            model.apply_inference(inference)?;
        }
        model.writable = false;
        self.codex(&model.bin)?;
        let controls = crate::directives::Directives::parse(&settings, &plan.steps[0].prompt)?;
        controls.instructions(&settings, 0)?;
        let leader = inner.store.create_native(
            &plan.project,
            &Profile {
                model: model.clone(),
                bot: controls.bot.unwrap_or(0),
            },
        )?;
        inner
            .store
            .create_plan(&plan, &model, Some(&Team::new(leader)))?;
        let report = inner.store.run_report(&plan.id)?;
        let team = report.team.as_ref().context("未找到团队")?;
        if let Err(e) = self.start_planner(&mut inner, &report, team, refs, picked) {
            inner
                .store
                .fail_step(&report.steps[0].attempt, &format!("{e:#}"))?;
        }
        self.notify();
        inner.store.run_report(&plan.id)
    }

    pub fn team_for(&self, sid: &str) -> Result<Option<Run>> {
        self.inner.lock().unwrap().store.team_for(sid)
    }

    pub(super) fn advance_team(&self, inner: &mut Inner, report: &Run) -> Result<()> {
        let mut next = report.team.clone().context("缺少团队")?;
        match next.advance(report) {
            Ok(steps) => inner.store.extend_team(report, &next, steps),
            Err((index, e)) => {
                let step = report.steps.get(index).context("缺少团队任务")?;
                inner.store.reject_output(&step.attempt, &format!("{e:#}"))
            }
        }
    }

    pub(super) fn dispatch_member(
        self: &Arc<Self>,
        inner: &mut Inner,
        run: &Run,
        team: &Team,
        index: usize,
    ) -> Result<()> {
        let step = &run.steps[index];
        let duty = &team.duties[index];
        let approved = inner.store.space(&step.attempt)?;
        let writable = approved.is_some();
        ensure!(
            !writable || (duty.write && !duty.lead_turn()),
            "无效的写入授权"
        );
        let context = team.prompt(run, index, writable)?;
        let verify = duty.stage == crate::team::Stage::Verify;
        let project = if verify {
            ensure!(!writable, "验收会话只能只读");
            run.project.clone()
        } else {
            approved
                .or(prior_space(&inner.store, run, team, index)?)
                .unwrap_or_else(|| run.project.clone())
        };
        ensure!(
            !writable || project != run.project,
            "不能向原工作区授予写权限"
        );
        let model = inner.store.run_model(&run.id)?;
        let sid = if duty.lead_turn() {
            team.leader.clone()
        } else if verify {
            inner
                .store
                .create_native(&project, &Profile { model, bot: 0 })?
        } else {
            worker_session(&mut inner.store, run, team, index, &project, model)?
        };
        ensure!(
            !inner.running.contains_key(&sid) && !inner.store.has_queue(&sid)?,
            "成员会话忙"
        );
        self.start_step(
            inner,
            sid,
            step.spec.prompt.clone(),
            Admission::Team {
                run: run.id.clone(),
                attempt: step.attempt.clone(),
                context,
                writable,
            },
        )
    }

    /// Only a separate user gesture can grant a write turn. A gate's free-form text never grants it.
    pub async fn allow_worktree(
        self: &Arc<Self>,
        rid: &str,
        attempt: &str,
        data: &Path,
    ) -> Result<Run> {
        let (root, existing) = {
            let inner = self.inner.lock().unwrap();
            let run = inner.store.run_report(rid)?;
            let (team, i) = grantable(&run, attempt)?;
            (
                inner.store.path(&run.project)?,
                prior_space(&inner.store, &run, team, i)?,
            )
        };
        crate::git::verify_worktree_root(&root).await?;
        let spaces = data.canonicalize()?.join("worktrees");
        ensure!(!spaces.starts_with(&root), "请将工作树存储目录和原项目分开");
        if spaces.exists() {
            ensure!(spaces.canonicalize()? == spaces, "工作树目录已被替换");
        }
        let (project, origin) = if let Some(pid) = existing {
            let path = self.project_path(&pid)?;
            ensure!(
                path.parent() == Some(spaces.as_path())
                    && path.is_dir()
                    && path.canonicalize()? == path,
                "该成员的工作树已不存在或路径已变化"
            );
            crate::git::verify_worktree_root(&path).await?;
            (pid, None)
        } else {
            let branch = format!("codex/team-{attempt}");
            let origin = crate::git::review::Origin::capture(&root, &branch).await?;
            let pid = self.create_worktree(&root, data, &branch).await?.0;
            origin.check_member(&self.project_path(&pid)?).await?;
            (pid, Some(origin))
        };
        let mut inner = self.inner.lock().unwrap();
        let latest = inner.store.run_report(rid)?;
        grantable(&latest, attempt)?;
        ensure!(project != latest.project, "工作树与原项目相同");
        inner
            .store
            .grant_space(attempt, &project, origin.as_ref())?;
        self.drive_run(&mut inner, rid)
    }
}

fn grantable<'a>(run: &'a Run, attempt: &str) -> Result<(&'a Team, usize)> {
    let team = run.team.as_ref().context("仅限团队任务")?;
    let i = run
        .steps
        .iter()
        .position(|s| s.attempt == attempt && s.state == Phase::Review)
        .context("任务尚未就绪或审批已失效")?;
    ensure!(
        team.duties[i].write && !run.paused && !run.state.finished(),
        "请检查写入请求及暂停状态"
    );
    Ok((team, i))
}

fn prior_space(store: &Store, run: &Run, team: &Team, index: usize) -> Result<Option<String>> {
    for i in (0..index).rev() {
        if team.duties[i].agent == team.duties[index].agent
            && let Some(pid) = store.space(&run.steps[i].attempt)?
        {
            return Ok(Some(pid));
        }
    }
    Ok(None)
}

fn worker_session(
    store: &mut Store,
    run: &Run,
    team: &Team,
    index: usize,
    project: &str,
    model: Model,
) -> Result<String> {
    let dir = store.path(project)?;
    for i in (0..index).rev() {
        if team.duties[i].agent == team.duties[index].agent
            && let Some(task) = &run.steps[i].task
            && store.session(&task.session)?.1.cwd == dir
        {
            return Ok(task.session.clone());
        }
    }
    store.create_native(project, &Profile { model, bot: 0 })
}
