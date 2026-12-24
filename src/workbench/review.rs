//! One outstanding confirmation and one undo receipt per desktop process.
//! The async mutex serializes integrations without holding the database lock over Git.
use super::*;
use crate::{
    git::review::{self, Member, Plan, Preview, Receipt, Selection},
    orchestration::Phase,
};
use std::{collections::BTreeSet, path::PathBuf};

struct Pending {
    run: String,
    token: String,
    plan: Plan,
    include: Option<Vec<Selection>>,
}

#[derive(Default)]
pub(super) struct Cache {
    preview: Option<Pending>,
    applied: Option<Pending>,
}

impl Workbench {
    fn review_scope(&self, rid: &str) -> Result<(PathBuf, String, Vec<Member>)> {
        let inner = self.inner.lock().unwrap();
        let store = &inner.store;
        let run = store.run_report(rid)?;
        ensure!(run.state == Phase::Completed, "仅可审查已完成的团队任务");
        let team = run.team.context("仅限团队任务")?;
        let mut members = vec![];
        let mut seen = BTreeSet::new();
        for (step, duty) in run.steps.into_iter().zip(team.duties) {
            let Some(pid) = step.worktree else {
                continue;
            };
            ensure!(pid != run.project && duty.write, "工作树授权无效");
            if seen.insert(pid.clone()) {
                members.push(Member {
                    agent: duty.agent,
                    attempt: step.attempt,
                    path: store.path(&pid)?,
                    origin: store.origin(&pid)?,
                });
            }
        }
        Ok((store.path(&run.project)?, run.project, members))
    }

    pub async fn preview_team(
        &self,
        rid: &str,
        include: Option<Vec<Selection>>,
    ) -> Result<Preview> {
        let mut cache = self.reviews.lock().await;
        cache.preview = None;
        let (root, project, members) = self.review_scope(rid)?;
        let plan = review::prepare(root, project, &members, include.as_deref()).await?;
        let mut view = plan.view.clone();
        if plan.ready() {
            view.id = id();
            cache.preview = Some(Pending {
                run: rid.into(),
                token: view.id.clone(),
                plan,
                include,
            });
        }
        Ok(view)
    }

    pub async fn apply_team(&self, rid: &str, preview: &str) -> Result<Receipt> {
        let mut cache = self.reviews.lock().await;
        ensure!(
            cache
                .preview
                .as_ref()
                .is_some_and(|p| p.run == rid && p.token == preview),
            "预览已失效，请刷新"
        );
        let mut pending = cache.preview.take().unwrap();
        let (root, project, members) = self.review_scope(rid)?;
        let plan = review::prepare(root, project, &members, pending.include.as_deref()).await?;
        ensure!(plan == pending.plan, "改动已变化，请重新预览");
        let files = plan.apply(false).await?;
        pending.token = id();
        let receipt = Receipt {
            id: pending.token.clone(),
            files,
        };
        cache.applied = Some(pending);
        self.notify();
        Ok(receipt)
    }

    pub async fn undo_team(&self, rid: &str, receipt: &str) -> Result<()> {
        let mut cache = self.reviews.lock().await;
        ensure!(
            cache
                .applied
                .as_ref()
                .is_some_and(|p| p.run == rid && p.token == receipt),
            "撤回凭证已失效"
        );
        cache.applied.take().unwrap().plan.apply(true).await?;
        cache.preview = None;
        self.notify();
        Ok(())
    }
}
