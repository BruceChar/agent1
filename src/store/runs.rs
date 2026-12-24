use super::*;
use crate::orchestration::{Action, Phase, Plan, Run, Step, Summary};

impl Store {
    pub(super) fn init_runs(&self) -> Result<()> {
        self.0.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS agent_runs (
                id TEXT PRIMARY KEY, project TEXT NOT NULL REFERENCES projects(id),
                plan TEXT NOT NULL, model TEXT NOT NULL, paused INTEGER NOT NULL DEFAULT 0,
                cancelled INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS project_runs ON agent_runs(project);
            CREATE TABLE IF NOT EXISTS run_attempts (
                id TEXT PRIMARY KEY, run TEXT NOT NULL REFERENCES agent_runs(id),
                step INTEGER NOT NULL, number INTEGER NOT NULL, decision TEXT, error TEXT,
                request TEXT UNIQUE REFERENCES task_requests(id),
                UNIQUE(run,step,number)
            );
            UPDATE agent_runs SET paused=1 WHERE cancelled=0 AND paused=0;
        ",
        )?;
        Ok(())
    }

    pub(crate) fn run_exists(&self, plan: &Plan) -> Result<bool> {
        let old: Option<String> = self
            .0
            .query_row("SELECT plan FROM agent_runs WHERE id=?", [&plan.id], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(raw) = old {
            ensure!(
                serde_json::from_str::<Plan>(&raw)? == *plan,
                "任务 ID 已绑定到其他计划"
            );
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn insert_run(&mut self, plan: &Plan, model: &Model) -> Result<()> {
        self.create_plan(plan, model, None)
    }

    pub(crate) fn create_plan(
        &mut self,
        plan: &Plan,
        model: &Model,
        team: Option<&crate::team::Team>,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute(
            "INSERT INTO agent_runs(id,project,plan,model) VALUES(?,?,?,?)",
            params![
                plan.id,
                plan.project,
                serde_json::to_string(plan)?,
                serde_json::to_string(model)?
            ],
        )?;
        if let Some(t) = team {
            tx.execute(
                "INSERT INTO teams(run,leader,body) VALUES(?,?,?)",
                params![plan.id, t.leader, serde_json::to_string(t)?],
            )?;
        }
        for i in 0..plan.steps.len() {
            tx.execute(
                "INSERT INTO run_attempts(id,run,step,number) VALUES(?,?,?,1)",
                params![id(), plan.id, i],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn run_model(&self, rid: &str) -> Result<Model> {
        let model: String =
            self.0
                .query_row("SELECT model FROM agent_runs WHERE id=?", [rid], |r| {
                    r.get(0)
                })?;
        Ok(serde_json::from_str(&model)?)
    }

    pub(crate) fn recent_runs(&self, project: &str) -> Result<Vec<Summary>> {
        let mut stmt = self.0.prepare(
            "SELECT id,substr(json_extract(plan,'$.steps[0].prompt'),1,60),
             EXISTS(SELECT 1 FROM teams WHERE run=agent_runs.id) FROM agent_runs
            WHERE project=? ORDER BY rowid DESC LIMIT 100",
        )?;
        let rows = stmt.query_map([project], |r| {
            Ok(Summary {
                id: r.get(0)?,
                title: r.get(1)?,
                is_team: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn run_report(&self, rid: &str) -> Result<Run> {
        let (raw, paused, cancelled): (String, bool, bool) = self
            .0
            .query_row(
                "SELECT plan,paused,cancelled FROM agent_runs WHERE id=?",
                [rid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .context("找不到任务组")?;
        let plan: Plan = serde_json::from_str(&raw)?;
        plan.validate()?;
        let mut stmt = self.0.prepare(
            "
            SELECT a.step,a.id,a.number,a.decision,a.error,t.session,t.id,w.project FROM run_attempts a
            LEFT JOIN team_spaces w ON w.attempt=a.id
            LEFT JOIN task_requests t ON t.id=a.request WHERE a.run=? AND
            a.number=(SELECT max(number) FROM run_attempts WHERE run=a.run AND step=a.step)
            ORDER BY a.step",
        )?;
        let mut rows = stmt.query([rid])?;
        let mut steps = Vec::with_capacity(plan.steps.len());
        for (i, spec) in plan.steps.into_iter().enumerate() {
            let row = rows.next()?.context("缺少步骤记录")?;
            ensure!(row.get::<_, usize>(0)? == i, "步骤顺序有误");
            let task = if let Some(sid) = row.get::<_, Option<String>>(5)? {
                Some(self.task(&sid, &row.get::<_, String>(6)?)?)
            } else {
                None
            };
            steps.push(Step {
                spec,
                attempt: row.get(1)?,
                number: row.get(2)?,
                decision: row.get(3)?,
                worktree: row.get(7)?,
                error: row.get(4)?,
                task,
                state: Phase::Blocked,
            });
        }
        let mut report = Run {
            team: self.load_team(rid)?,
            id: plan.id,
            project: plan.project,
            parallel: plan.parallel,
            steps,
            paused,
            state: Phase::Running,
        };
        report.classify(cancelled);
        Ok(report)
    }

    pub(crate) fn fail_step(&self, attempt: &str, message: &str) -> Result<()> {
        ensure!(
            self.0.execute(
                "UPDATE run_attempts SET error=? WHERE id=? AND request IS NULL",
                params![message, attempt]
            )? == 1,
            "无法记录步骤失败"
        );
        Ok(())
    }

    pub(crate) fn change_run(&self, run: &Run, action: &Action) -> Result<()> {
        ensure!(!run.state.finished(), "任务组已结束或正在停止");
        let current = |attempt: &str| {
            run.steps
                .iter()
                .enumerate()
                .find(|(_, s)| s.attempt == attempt)
                .context("步骤已变更，请刷新")
        };
        match action {
            Action::Guide { id, text } => {
                crate::scheduler::validate_id(id)?;
                let mut team = run.team.clone().context("仅团队任务可以追加说明")?;
                if let Some(old) = team.notes.iter().find(|m| m.id == *id) {
                    ensure!(old.text == *text, "说明 ID 已用于其他内容");
                    return Ok(());
                }
                ensure!(
                    !team.finalizing() && !team.verifying(),
                    "正在验收或汇总，请在完成后追问"
                );
                ensure!(
                    team.notes.len() < 8 && !text.trim().is_empty() && text.len() <= 2048,
                    "最多追加 8 条说明，每条 2 KiB"
                );
                team.notes.push(crate::team::Note {
                    id: id.clone(),
                    text: text.clone(),
                });
                self.0.execute(
                    "UPDATE teams SET body=? WHERE run=?",
                    params![serde_json::to_string(&team)?, run.id],
                )?;
            }
            Action::Pause | Action::Resume => {
                self.0.execute(
                    "UPDATE agent_runs SET paused=? WHERE id=?",
                    params![matches!(action, Action::Pause), run.id],
                )?;
            }
            Action::Cancel => {
                self.0
                    .execute("UPDATE agent_runs SET cancelled=1 WHERE id=?", [&run.id])?;
            }
            Action::Resolve { attempt, decision } => {
                let (_, step) = current(attempt)?;
                ensure!(step.state == Phase::Review, "该步骤尚未就绪或已经确认");
                ensure!(
                    !decision.trim().is_empty() && decision.len() <= 4096,
                    "确认意见不能为空或超过 4 KiB"
                );
                self.0.execute(
                    "UPDATE run_attempts SET decision=? WHERE id=?",
                    params![decision, attempt],
                )?;
            }
            Action::Retry { attempt } => {
                let (i, step) = current(attempt)?;
                ensure!(step.state.retryable(), "只能重试失败、停止或中断的步骤");
                self.0.execute(
                    "INSERT INTO run_attempts(id,run,step,number) VALUES(?,?,?,?)",
                    params![id(), run.id, i, step.number + 1],
                )?;
            }
        }
        Ok(())
    }
}
