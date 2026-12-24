use super::*;
use crate::{
    directives::Directives,
    domain::{Bot, Model},
    orchestration::{Phase, Plan, Run, StepSpec},
    store::Admission,
    team::{Goal, Stage, Team},
};
use std::path::Path;

impl Workbench {
    pub fn specialists(&self, root: &Path) -> Result<Vec<Bot>> {
        let inner = self.inner.lock().unwrap();
        let Some(project) = inner.store.specialist_project(root)? else {
            return Ok(vec![]);
        };
        inner.store.specialists(&project)
    }

    pub fn save_specialist(&self, root: &Path, name: &str, instructions: &str) -> Result<()> {
        let inner = self.inner.lock().unwrap();
        let project = inner
            .store
            .specialist_project(root)?
            .context("项目尚未登记")?;
        inner.store.save_specialist(&project, name, instructions)?;
        self.notify();
        Ok(())
    }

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
        self.begin_goal(goal, choice, refs, picked, None)
    }

    pub fn team_followup(
        self: &Arc<Self>,
        goal: Goal,
        choice: Option<Inference>,
        refs: Vec<String>,
        picked: Vec<std::path::PathBuf>,
        previous: String,
    ) -> Result<Run> {
        self.begin_goal(goal, choice, refs, picked, Some(previous))
    }

    fn begin_goal(
        self: &Arc<Self>,
        goal: Goal,
        choice: Option<Inference>,
        refs: Vec<String>,
        picked: Vec<std::path::PathBuf>,
        previous_leader: Option<String>,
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
                run.team
                    .as_ref()
                    .is_some_and(|t| t.previous_leader == previous_leader)
                    && run.project == plan.project
                    && run.steps[0].spec == plan.steps[0],
                "ID 已绑定到另一个任务"
            );
            return Ok(run);
        }
        if let Some(leader) = &previous_leader {
            inner.store.previous_delivery(&plan.project, leader)?;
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
        let controls = Directives::parse(&settings, &plan.steps[0].prompt)?;
        explicit_instructions(settings, &controls)?;
        let leader = inner.store.create_native(
            &plan.project,
            &Profile {
                model: model.clone(),
                bot: 0,
            },
        )?;
        let mut team = Team::new(leader);
        team.previous_leader = previous_leader;
        inner.store.create_plan(&plan, &model, Some(&team))?;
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

    pub async fn check_member_worktree(&self, project: &str, path: &Path) -> Result<()> {
        let origin = {
            let inner = self.inner.lock().unwrap();
            ensure!(inner.store.path(project)? == path, "工作树路径已变化");
            inner.store.origin(project)?
        };
        origin.check_member(path).await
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
        let context = team_prompt(&inner.store, run, team, index, writable)?;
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
            self.check_member_worktree(&pid, &path).await?;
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

// Team roles are not permission grants. Only explicit user directives may load a Bot's skills.
pub(super) fn explicit_instructions(
    mut settings: Workspace,
    controls: &Directives,
) -> Result<String> {
    let unbound = settings.bots.len();
    settings.bots.push(Bot::default());
    controls.instructions(&settings, unbound)
}

pub(super) fn team_prompt(
    store: &Store,
    run: &Run,
    team: &Team,
    index: usize,
    writable: bool,
) -> Result<String> {
    let duty = &team.duties[index];
    let mut context = Value::Null;
    if duty.stage != Stage::Verify {
        let settings = store.settings()?;
        let brief = |bot: &Bot, limit| {
            let end = bot.instructions.floor_char_boundary(limit);
            json!({"name":bot.name,"instructions":&bot.instructions[..end],"truncated":end < bot.instructions.len()})
        };
        if duty.lead_turn() {
            context = json!({"manager":brief(&settings.bots[0],4096)});
        }
        if duty.stage != Stage::Final {
            let local = store.specialists(&run.project)?;
            let mut roster = local.iter().chain(settings.bots.iter().skip(1));
            if duty.lead_turn() {
                let mut names = std::collections::BTreeSet::new();
                let specialists = roster
                    .filter(|b| b.name.len() <= 64 && names.insert(&b.name))
                    .take(48)
                    .map(|b| brief(b, 512))
                    .collect::<Vec<_>>();
                context["specialists"] = json!(specialists);
                context["counts"] = store.coordination_counts()?;
            } else if let Some(bot) = roster.find(|b| b.name == duty.agent) {
                context = json!({"specialist":brief(bot,4096)});
            }
        }
    }
    let previous = team
        .previous_leader
        .as_ref()
        .map(|leader| store.previous_delivery(&run.project, leader))
        .transpose()?;
    team.prompt(run, index, writable, context, previous)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn worktree_grant_does_not_follow_a_different_branch_at_the_same_path() -> Result<()> {
        let root = tempfile::tempdir()?;
        let data = tempfile::tempdir()?;
        let root_path = root.path().canonicalize()?;
        let git = |path: &Path, args: &[&str]| -> Result<()> {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(path)
                .output()?;
            ensure!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(())
        };
        git(&root_path, &["init", "-b", "main"])?;
        git(
            &root_path,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "test",
            ],
        )?;
        let mut store = Store::new(rusqlite::Connection::open_in_memory()?)?;
        let plan = Plan {
            id: id(),
            project: store.project(&root_path)?,
            parallel: 1,
            steps: vec![StepSpec {
                prompt: "sample".into(),
                after: vec![],
                gate: Some("write".into()),
            }],
        };
        store.insert_run(&plan, &Model::default())?;
        let attempt = &store.run_report(&plan.id)?.steps[0].attempt;
        let branch = "codex/member";
        let origin = crate::git::review::Origin::capture(&root_path, branch).await?;
        let path = data.path().join("member");
        git(
            &root_path,
            &[
                "worktree",
                "add",
                "-b",
                branch,
                path.to_str().unwrap(),
                "HEAD",
            ],
        )?;
        let path = path.canonicalize()?;
        let project = store.project(&path)?;
        store.grant_space(attempt, &project, Some(&origin))?;
        let host = Workbench::new(store, vec![]);
        host.check_member_worktree(&project, &path).await?;
        git(&path, &["branch", "-m", "swapped"])?;
        assert!(host.check_member_worktree(&project, &path).await.is_err());
        Ok(())
    }
}
