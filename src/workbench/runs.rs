use super::*;
use crate::{
    directives::Directives,
    orchestration::{Action, Phase, Plan, Run, Step, Summary},
    store::Admission,
};

impl Workbench {
    pub fn launch_run(self: &Arc<Self>, plan: Plan) -> Result<Run> {
        plan.validate()?;
        let mut inner = self.inner.lock().unwrap();
        if inner.store.run_exists(&plan)? {
            let report = inner.store.run_report(&plan.id)?;
            ensure!(report.team.is_none(), "ID 已用于团队任务");
            return Ok(report);
        }
        ensure!(inner.store.path(&plan.project)?.is_dir(), "项目目录不存在");
        let settings = inner.store.settings()?;
        let mut model = settings.model.clone();
        ensure!(
            model.engine == Engine::Codex,
            "并行任务需要在引擎设置中选用 Codex"
        );
        model.writable = false;
        if let Some(choice) = settings.chat_choice.clone() {
            model.apply_inference(choice)?;
        }
        self.codex(&model.bin)?;
        for step in &plan.steps {
            Directives::parse(&settings, &step.prompt)?.instructions(&settings, 0)?;
        }
        inner.store.insert_run(&plan, &model)?;
        self.drive_run(&mut inner, &plan.id)
    }

    pub fn run_report(&self, rid: &str) -> Result<Run> {
        self.inner.lock().unwrap().store.run_report(rid)
    }

    pub fn recent_runs(&self, project: &str) -> Result<Vec<Summary>> {
        self.inner.lock().unwrap().store.recent_runs(project)
    }

    pub async fn wait_run(&self, rid: &str, duration: Duration) -> Result<Run> {
        let mut revision = self.revision.subscribe();
        let deadline = tokio::time::Instant::now() + duration.min(Duration::from_secs(30));
        loop {
            revision.borrow_and_update();
            let report = self.run_report(rid)?;
            if !matches!(report.state, Phase::Running | Phase::Cancelling)
                || tokio::time::Instant::now() >= deadline
            {
                return Ok(report);
            }
            if tokio::time::timeout_at(deadline, revision.changed())
                .await
                .is_err()
            {
                return self.run_report(rid);
            }
        }
    }

    pub fn control_run(self: &Arc<Self>, rid: &str, action: Action) -> Result<Run> {
        let mut inner = self.inner.lock().unwrap();
        let report = inner.store.run_report(rid)?;
        if matches!(action, Action::Cancel) {
            // Reserve every live channel before committing cancellation. Never cancel a later chat turn.
            let mut permits = vec![];
            for step in report.steps.iter().filter(|s| s.state.active()) {
                let task = step.task.as_ref().context("未找到正在执行的步骤")?;
                let active = inner
                    .running
                    .get(&task.session)
                    .filter(|a| a.key == task.request_id)
                    .context("任务已变更")?;
                permits.push(
                    active
                        .control
                        .try_reserve()
                        .context("Agent 控制通道暂不可用")?,
                );
            }
            inner.store.change_run(&report, &action)?;
            for permit in permits {
                permit.send(Control::Cancel);
            }
        } else {
            inner.store.change_run(&report, &action)?;
        }
        self.drive_run(&mut inner, rid)
    }

    // Completion, gate resolution and retry all enter through this same critical section.
    pub(super) fn drive_run(self: &Arc<Self>, inner: &mut Inner, rid: &str) -> Result<Run> {
        let mut report = inner.store.run_report(rid)?;
        self.notify();
        inner.pending_gates.remove(rid);
        if report.paused || report.state.finished() {
            return Ok(report);
        }
        if report.team.is_some() && report.steps.iter().all(|s| s.state == Phase::Completed) {
            self.advance_team(inner, &report)?;
            report = inner.store.run_report(rid)?;
        }
        let mut free = report
            .parallel
            .saturating_sub(report.steps.iter().filter(|s| s.state.active()).count());
        for (index, step) in report.steps.iter().enumerate() {
            if free == 0 {
                break;
            }
            if step.state != Phase::Ready {
                continue;
            }
            let result = if let Some(team) = &report.team {
                self.dispatch_member(inner, &report, team, index)
            } else {
                self.dispatch_step(inner, &report, step)
            };
            match result {
                Ok(()) => free -= 1,
                Err(e) => inner.store.fail_step(&step.attempt, &format!("{e:#}"))?,
            }
        }
        let report = inner.store.run_report(rid)?;
        if report.state == Phase::Review {
            inner.pending_gates.insert(rid.to_owned());
        }
        Ok(report)
    }

    fn dispatch_step(self: &Arc<Self>, inner: &mut Inner, run: &Run, step: &Step) -> Result<()> {
        let context = run.context(step)?;
        let model = inner.store.run_model(&run.id)?;
        ensure!(
            model.engine == Engine::Codex && !model.writable,
            "任务组仅允许只读 Codex"
        );
        let settings = inner.store.settings()?;
        let controls = Directives::parse(&settings, &step.spec.prompt)?;
        controls.instructions(&settings, 0)?;
        let bot = controls.bot.unwrap_or(0);
        let sid = inner
            .store
            .create_native(&run.project, &Profile { model, bot })?;
        self.start_step(
            inner,
            sid,
            step.spec.prompt.clone(),
            Admission::Run {
                run: run.id.clone(),
                attempt: step.attempt.clone(),
                context,
            },
        )
    }
}
