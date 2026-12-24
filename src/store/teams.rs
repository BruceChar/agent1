use super::*;
use crate::{
    orchestration::{Plan, Run, StepSpec},
    team::Team,
};

impl Store {
    pub(crate) fn has_run(&self, rid: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE id=?)",
            [rid],
            |r| r.get(0),
        )?)
    }
    pub(super) fn init_teams(&self) -> Result<()> {
        self.0.execute_batch("
            CREATE TABLE IF NOT EXISTS teams(
                run TEXT PRIMARY KEY REFERENCES agent_runs(id),
                leader TEXT UNIQUE NOT NULL REFERENCES sessions(id),body TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS team_spaces(
                attempt TEXT PRIMARY KEY REFERENCES run_attempts(id),project TEXT NOT NULL REFERENCES projects(id)
            );
            CREATE TABLE IF NOT EXISTS team_origins(
                project TEXT PRIMARY KEY REFERENCES projects(id), origin TEXT NOT NULL
            );
        ")?;
        Ok(())
    }

    pub(super) fn load_team(&self, rid: &str) -> Result<Option<Team>> {
        let raw: Option<String> = self
            .0
            .query_row("SELECT body FROM teams WHERE run=?", [rid], |r| r.get(0))
            .optional()?;
        Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
    }

    pub(crate) fn team_for(&self, sid: &str) -> Result<Option<Run>> {
        let rid: Option<String> = self
            .0
            .query_row(
                "SELECT run FROM teams WHERE leader=?1 UNION ALL
             SELECT a.run FROM task_requests t JOIN run_attempts a ON a.request=t.id
             JOIN teams c ON c.run=a.run WHERE t.session=?1 LIMIT 1",
                [sid],
                |r| r.get(0),
            )
            .optional()?;
        rid.map(|id| self.run_report(&id)).transpose()
    }

    pub(crate) fn check_team_idle(&self, sid: &str) -> Result<()> {
        if let Some(team) = self.team_for(sid)? {
            ensure!(
                team.state.finished() && !team.steps.iter().any(|s| s.state.active()),
                "团队正在协作，请先完成或停止任务组"
            );
        }
        Ok(())
    }

    pub(crate) fn extend_team(&mut self, run: &Run, team: &Team, new: Vec<StepSpec>) -> Result<()> {
        let start = run.steps.len();
        let mut steps: Vec<_> = run.steps.iter().map(|s| s.spec.clone()).collect();
        steps.extend(new);
        let plan = Plan {
            id: run.id.clone(),
            project: run.project.clone(),
            parallel: run.parallel,
            steps,
        };
        plan.validate()?;
        ensure!(plan.steps.len() == team.duties.len(), "任务数与分工不一致");
        let tx = self.0.transaction()?;
        tx.execute(
            "UPDATE agent_runs SET plan=? WHERE id=?",
            params![serde_json::to_string(&plan)?, run.id],
        )?;
        tx.execute(
            "UPDATE teams SET body=? WHERE run=?",
            params![serde_json::to_string(team)?, run.id],
        )?;
        for i in start..plan.steps.len() {
            tx.execute(
                "INSERT INTO run_attempts(id,run,step,number) VALUES(?,?,?,1)",
                params![id(), run.id, i],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // Record the validation verdict in the receipt transaction, before any downstream gate opens.
    pub(super) fn check_team_result(&self, sid: &str, key: &str) -> Result<()> {
        let binding: Option<(String, usize, String)> = self.0.query_row(
            "SELECT a.id,a.step,t.body FROM run_attempts a JOIN teams t ON t.run=a.run WHERE a.request=?",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?;
        if let Some((attempt, index, body)) = binding {
            let team: Team = serde_json::from_str(&body)?;
            if let Err(e) = team.check_result(index, &self.task(sid, key)?.answer) {
                self.reject_output(&attempt, &format!("{e:#}"))?;
            }
        }
        Ok(())
    }

    pub(crate) fn reject_output(&self, attempt: &str, error: &str) -> Result<()> {
        ensure!(
            self.0.execute(
                "UPDATE run_attempts SET error=? WHERE id=? AND request IS NOT NULL",
                params![error, attempt]
            )? == 1,
            "无效的团队回合"
        );
        Ok(())
    }

    pub(crate) fn origin(&self, project: &str) -> Result<crate::git::review::Origin> {
        let raw: String = self
            .0
            .query_row(
                "SELECT origin FROM team_origins WHERE project=?",
                [project],
                |row| row.get(0),
            )
            .optional()?
            .context("早期工作树没有授权基准，请在成员会话中手动检查")?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub(crate) fn grant_space(
        &mut self,
        attempt: &str,
        project: &str,
        origin: Option<&crate::git::review::Origin>,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        if let Some(origin) = origin {
            tx.execute(
                "INSERT INTO team_origins VALUES(?,?)",
                params![project, serde_json::to_string(origin)?],
            )?;
        }
        tx.execute(
            "INSERT INTO team_spaces VALUES(?,?)",
            params![attempt, project],
        )?;
        ensure!(tx.execute("UPDATE run_attempts SET decision='本轮使用独立工作树' WHERE id=? AND decision IS NULL",
            [attempt])?==1,"本轮已经确认");
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn space(&self, attempt: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row(
                "SELECT project FROM team_spaces WHERE attempt=?",
                [attempt],
                |r| r.get(0),
            )
            .optional()?)
    }
}
