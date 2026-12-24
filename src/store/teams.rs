use super::*;
use crate::{
    domain::Bot,
    orchestration::{Phase, Plan, Run, StepSpec},
    team::{Stage, Team},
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
            CREATE TABLE IF NOT EXISTS team_specialists(
                project TEXT NOT NULL REFERENCES projects(id),
                name TEXT NOT NULL, instructions TEXT NOT NULL,
                PRIMARY KEY(project,name)
            );
        ")?;
        Ok(())
    }

    pub(crate) fn specialist_project(&self, root: &Path) -> Result<Option<String>> {
        let root = root.canonicalize().context("项目目录不存在")?;
        let path = root.to_str().context("项目路径不是 UTF-8")?;
        Ok(self
            .0
            .query_row("SELECT id FROM projects WHERE path=?", [path], |r| r.get(0))
            .optional()?)
    }

    pub(crate) fn specialists(&self, project: &str) -> Result<Vec<Bot>> {
        let mut rows = self.0.prepare(
            "SELECT name,instructions FROM team_specialists WHERE project=? ORDER BY rowid DESC",
        )?;
        Ok(rows
            .query_map([project], |r| {
                Ok(Bot {
                    name: r.get(0)?,
                    instructions: r.get(1)?,
                    ..Default::default()
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn save_specialist(
        &self,
        project: &str,
        name: &str,
        instructions: &str,
    ) -> Result<()> {
        ensure!(
            !instructions.trim().is_empty() && instructions.len() <= 4096,
            "职责不能为空或超过 4 KiB"
        );
        let changed = self.0.execute(
            "UPDATE team_specialists SET instructions=? WHERE project=? AND name=?",
            params![instructions, project, name],
        )?;
        ensure!(changed == 1, "当前项目没有该专职助手");
        Ok(())
    }

    pub(crate) fn coordination_counts(&self) -> Result<Value> {
        Ok(self.0.query_row(
            "SELECT (SELECT count(*) FROM projects),
                (SELECT count(*) FROM task_requests WHERE state='running'),
                (SELECT count(*) FROM task_requests WHERE state='queued'),
                (SELECT count(*) FROM messages WHERE kind='permission' AND status='pending')",
            [],
            |r| {
                Ok(json!({
                    "projects": r.get::<_, i64>(0)?, "running": r.get::<_, i64>(1)?,
                    "queued": r.get::<_, i64>(2)?, "waiting": r.get::<_, i64>(3)?,
                }))
            },
        )?)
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

    pub(crate) fn previous_delivery(&self, project: &str, leader: &str) -> Result<Value> {
        let rid: String = self
            .0
            .query_row(
                "SELECT t.run FROM teams t JOIN agent_runs r ON r.id=t.run
             WHERE r.project=? AND t.leader=?",
                params![project, leader],
                |r| r.get(0),
            )
            .optional()?
            .context("只能追问同一项目的主会话")?;
        let prior = self.run_report(&rid)?;
        ensure!(
            prior.state == Phase::Completed
                && prior.project == project
                && prior
                    .team
                    .as_ref()
                    .is_some_and(|t| t.leader == leader && t.finalizing()),
            "上个目标尚未完成交付"
        );
        let goal = &prior.steps[0].spec.prompt;
        let summary = prior
            .steps
            .last()
            .and_then(|step| step.task.as_ref())
            .filter(|task| task.session == leader)
            .context("找不到上次汇总")?
            .last_message();
        ensure!(!summary.trim().is_empty(), "上次汇总没有正文");
        let goal_end = goal.floor_char_boundary(2048);
        let end = summary.floor_char_boundary(8192);
        Ok(json!({
            "goal": &goal[..goal_end], "goal_truncated":goal_end < goal.len(),
            "answer": &summary[..end], "answer_truncated":end < summary.len()
        }))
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
        let settings = self.settings()?;
        let tx = self.0.transaction()?;
        tx.execute(
            "UPDATE agent_runs SET plan=? WHERE id=?",
            params![serde_json::to_string(&plan)?, run.id],
        )?;
        tx.execute(
            "UPDATE teams SET body=? WHERE run=?",
            params![serde_json::to_string(team)?, run.id],
        )?;
        for (i, duty) in team.duties.iter().enumerate().skip(start) {
            if duty.stage == Stage::Work
                && !settings.bots.iter().skip(1).any(|b| b.name == duty.agent)
            {
                // Persist only a validated role name, never the model's one-off assignment.
                tx.execute(
                    "INSERT INTO team_specialists(project,name,instructions) VALUES(?,?,?)
                     ON CONFLICT(project,name) DO NOTHING",
                    params![
                        plan.project,
                        duty.agent,
                        format!(
                            "负责{}相关工作，按验收条件提供依据和未解决的问题。",
                            duty.agent
                        )
                    ],
                )?;
            }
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
            if let Err(e) = team.check_result(index, self.task(sid, key)?.last_message()) {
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
