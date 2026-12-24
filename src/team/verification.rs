//! The scheduler owns the checklist and repair graph. The verifier can only judge evidence.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub step: usize,
    pub passed: bool,
    pub evidence: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub goal_passed: bool,
    pub reason: String,
    pub checks: Vec<Check>,
}

impl Team {
    pub fn last_audit(&self) -> Option<&Audit> {
        self.audits.as_ref()?.last()
    }

    pub fn verifying(&self) -> bool {
        self.duties.last().is_some_and(|d| d.stage == Stage::Verify)
    }

    pub fn current_work(&self, index: usize) -> bool {
        self.duties
            .get(index)
            .is_some_and(|d| d.stage == Stage::Work)
            && !self.duties.iter().any(|d| d.rework_of == Some(index))
    }

    pub fn workspace_source(&self, run: &Run, index: usize) -> Option<usize> {
        (0..=index).rev().find(|&i| {
            run.steps[i].worktree.is_some() && self.duties[i].agent == self.duties[index].agent
        })
    }

    // A worktree is shared across the same member's turns. Never offer a rejected
    // write via a different turn when its replacement was only granted read access.
    pub fn reviewable(&self, run: &Run, index: usize) -> bool {
        let Some(pid) = &run.steps[index].worktree else {
            return false;
        };
        self.current_work(index)
            && !self.duties.iter().enumerate().any(|(i, d)| {
                d.rework_of
                    .is_some_and(|old| run.steps[old].worktree.as_ref() == Some(pid))
                    && run.steps[i].worktree.as_ref() != Some(pid)
            })
    }

    // Reserve the final answer, and for new runs also the independent verdict.
    pub(super) fn slots_left(&self) -> usize {
        (15 - usize::from(self.audits.is_some())).saturating_sub(self.duties.len())
    }

    pub(super) fn final_step(&mut self) -> StepSpec {
        let n = self.duties.len();
        self.duties.push(Duty::lead(Stage::Final));
        step("汇总团队结论", (0..n).collect(), false)
    }

    pub(super) fn parse_audit(&self, text: &str) -> Result<Audit> {
        ensure!(text.len() <= 32768, "验收答复超过 32 KiB");
        let audit: Audit = serde_json::from_str(unfence(text)).context("验收格式无效，请重试")?;
        let valid = |s: &str| !s.trim().is_empty() && s.len() <= 2048;
        ensure!(valid(&audit.reason), "验收理由为空或超过 2 KiB");
        let mut pending: BTreeSet<_> = (0..self.duties.len())
            .filter(|&i| self.current_work(i))
            .collect();
        ensure!(!pending.is_empty(), "缺少可验收的工作任务");
        for check in &audit.checks {
            ensure!(pending.remove(&check.step), "验收步骤重复或不属于当前任务");
            ensure!(valid(&check.evidence), "验收证据为空或超过 2 KiB");
            ensure!(
                !audit.goal_passed || check.passed,
                "目标通过与任务驳回相矛盾"
            );
        }
        ensure!(pending.is_empty(), "验收未覆盖全部任务");
        Ok(audit)
    }

    pub(super) fn apply_audit(&mut self, run: &Run) -> Result<Vec<StepSpec>> {
        let n = self.duties.len();
        let answer = run.steps[self.start]
            .task
            .as_ref()
            .context("缺少验收答复")?
            .last_message();
        let audit = self.parse_audit(answer)?;
        let passed = audit.goal_passed;
        let mut redo: BTreeSet<_> = audit
            .checks
            .iter()
            .filter(|c| !c.passed)
            .map(|c| c.step)
            .collect();
        let audits = self.audits.as_mut().context("缺少独立验收记录")?;
        audits.push(audit);
        let repeated = audits.len() > 1;
        if passed {
            self.start = n;
            return Ok(vec![self.final_step()]);
        }

        // Include dependents even if the original proposal listed them before their parents.
        loop {
            let before = redo.len();
            for (i, s) in run.steps.iter().enumerate() {
                if self.current_work(i) && s.spec.after.iter().any(|j| redo.contains(j)) {
                    redo.insert(i);
                }
            }
            if before == redo.len() {
                break;
            }
        }
        let owners: BTreeSet<_> = redo.iter().map(|&i| &self.duties[i].agent).collect();
        let stop = if repeated {
            Some("返工后复验仍未通过")
        } else if redo.is_empty() {
            Some("目标未通过，缺少可单独返工的任务")
        } else if redo.len() > self.slots_left() {
            Some("剩余步骤不足以完成返工和复验")
        } else if redo.len() > 3 || owners.len() != redo.len() {
            Some("返工超出单轮分工范围")
        } else {
            None
        };
        if let Some(reason) = stop {
            self.rejection = Some(reason.into());
            return Ok(vec![]);
        }
        let mut specs = vec![];
        for &original in &redo {
            let mut duty = self.duties[original].clone();
            duty.rework_of = Some(original);
            let old = &run.steps[original].spec;
            let mut after = vec![self.start];
            for &j in &old.after {
                if self.duties[j].stage == Stage::Work {
                    after.push(redo.iter().position(|&k| k == j).map_or(j, |p| n + p));
                }
            }
            specs.push(step(&old.prompt, after, duty.write));
            self.duties.push(duty);
        }
        self.start = n;
        Ok(specs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn audit_requires_unique_complete_current_evidence() {
        let mut team = Team::new("lead".into());
        team.duties.push(Duty {
            stage: Stage::Work,
            agent: "A".into(),
            write: false,
            acceptance: None,
            rework_of: None,
        });
        let valid = json!({"step":1,"passed":true,"evidence":"proof"});
        let audit =
            |checks| json!({"goal_passed":true,"reason":"checked","checks":checks}).to_string();
        assert!(team.parse_audit(&audit(json!([valid]))).is_ok());
        for bad in [
            json!([valid, valid]),
            json!([{"step":0,"passed":true,"evidence":"wrong"}]),
            json!([{"step":1,"passed":false,"evidence":"missing"}]),
            json!([{"step":1,"passed":true,"evidence":"  "}]),
            json!([{"step":1,"passed":true,"evidence":"字".repeat(683)}]),
            json!([{"step":1,"passed":true,"evidence":"ok","write":true}]),
        ] {
            assert!(team.parse_audit(&audit(bad)).is_err());
        }
    }

    #[test]
    fn historical_runs_keep_their_original_budget_and_no_audit() {
        let old: Team = serde_json::from_value(json!({
            "leader":"lead","duties":[{"stage":"plan","agent":"主控","write":false}],
            "mail":[],"start":0,"round":0
        }))
        .unwrap();
        assert!(old.audits.is_none());
        assert_eq!(old.slots_left(), 14);
        assert_eq!(Team::new("new".into()).slots_left(), 13);
    }
}
