//! Typed proposals from Codex. Only Rust assigns identities, recipients, sessions and permissions.
use crate::orchestration::{Run, StepSpec};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod prompts;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    pub id: String,
    pub project: String,
    pub goal: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Plan,
    Work,
    Mail,
    Review,
    Final,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Duty {
    pub stage: Stage,
    pub agent: String,
    pub write: bool,
}

impl Duty {
    fn lead(stage: Stage) -> Self {
        Self {
            stage,
            agent: "主控".into(),
            write: false,
        }
    }
    pub fn lead_turn(&self) -> bool {
        matches!(self.stage, Stage::Plan | Stage::Review | Stage::Final)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Send,
    Ask,
    Delegate,
    Reply,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Letter {
    pub from: String,
    pub to: String,
    pub kind: Kind,
    pub body: String,
    pub source: usize,
    pub target: Option<usize>,
    pub reply_to: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Team {
    pub leader: String,
    #[serde(default)]
    pub notes: Vec<Note>,
    pub duties: Vec<Duty>,
    pub mail: Vec<Letter>,
    start: usize,
    round: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    tasks: Vec<Job>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    agent: String,
    prompt: String,
    #[serde(default)]
    write: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    answer: String,
    messages: Vec<Outgoing>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Outgoing {
    to: String,
    kind: Kind,
    body: String,
}

fn unfence(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix("\x60\x60\x60json")
        .or_else(|| text.strip_prefix("\x60\x60\x60"))
        .and_then(|s| s.strip_suffix("\x60\x60\x60"))
        .map_or(text, str::trim)
}

fn step(prompt: &str, after: Vec<usize>, write: bool) -> StepSpec {
    StepSpec {
        prompt: prompt.into(),
        after,
        gate: write.then(|| "需要独立 Git 工作树的本轮写入权限".into()),
    }
}

impl Team {
    pub(crate) fn new(leader: String) -> Self {
        Self {
            leader,
            notes: vec![],
            duties: vec![Duty::lead(Stage::Plan)],
            mail: vec![],
            start: 0,
            round: 0,
        }
    }

    pub fn finalizing(&self) -> bool {
        self.duties.last().is_some_and(|d| d.stage == Stage::Final)
    }

    fn agents(&self) -> BTreeSet<String> {
        self.duties
            .iter()
            .filter(|d| !d.lead_turn())
            .map(|d| d.agent.clone())
            .collect()
    }

    /// A wave is appended atomically with its mail. A crash can never replay just its messages.
    pub(crate) fn advance(&mut self, run: &Run) -> Result<Vec<StepSpec>, (usize, anyhow::Error)> {
        if let Some(duty) = self.duties.get(self.start)
            && !duty.lead_turn()
        {
            let stage = duty.stage;
            let agents = self.agents();
            for i in self.start..run.steps.len() {
                self.collect(run, stage, i, &agents).map_err(|e| (i, e))?;
            }
        }
        self.expand(run).map_err(|e| (self.start, e))
    }

    fn expand(&mut self, run: &Run) -> Result<Vec<StepSpec>> {
        let n = run.steps.len();
        ensure!(
            self.duties.len() == n && self.start < n && n < 16,
            "团队进度与任务记录不匹配"
        );
        let stage = self.duties[self.start].stage;
        let mut steps = vec![];
        if matches!(stage, Stage::Plan | Stage::Review) {
            let text = &run.steps[self.start]
                .task
                .as_ref()
                .context("缺少主控结果")?
                .answer;
            ensure!(text.len() <= 32768, "主控分工超过 32 KiB");
            let proposal: Proposal =
                serde_json::from_str(unfence(text)).context("主控分工格式无效，请重试")?;
            ensure!(
                proposal.tasks.len() <= 3 && (stage == Stage::Review || !proposal.tasks.is_empty()),
                "每轮应分配 1 到 3 个任务"
            );
            let mut names = BTreeSet::new();
            ensure!(n + proposal.tasks.len() < 16, "本组任务已达到上限");
            for job in proposal.tasks {
                ensure!(
                    job.agent != "主控"
                        && !job.agent.is_empty()
                        && job.agent.len() <= 64
                        && job
                            .agent
                            .chars()
                            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
                        && names.insert(job.agent.clone()),
                    "成员名称无效或同一轮重复"
                );
                ensure!(
                    !job.prompt.trim().is_empty() && job.prompt.len() <= 4096,
                    "分工内容为空或超过 4 KiB"
                );
                steps.push(step(&job.prompt, vec![self.start], job.write));
                self.duties.push(Duty {
                    stage: Stage::Work,
                    agent: job.agent,
                    write: job.write,
                });
            }
            self.round += 1;
        } else {
            let targets: BTreeSet<_> = self
                .mail
                .iter()
                .filter(|m| m.target.is_none())
                .map(|m| m.to.clone())
                .collect();
            if !targets.is_empty() {
                ensure!(n + targets.len() < 16, "剩余回合不足以投递全部消息");
                for agent in targets {
                    let mut deps = BTreeSet::new();
                    for mail in self
                        .mail
                        .iter_mut()
                        .filter(|m| m.target.is_none() && m.to == agent)
                    {
                        deps.insert(mail.source);
                        mail.target = Some(n + steps.len());
                    }
                    steps.push(step(
                        "处理来自团队的消息",
                        deps.into_iter().collect(),
                        false,
                    ));
                    self.duties.push(Duty {
                        stage: Stage::Mail,
                        agent,
                        write: false,
                    });
                }
            } else if self.round < 3 && n + 2 < 16 {
                self.duties.push(Duty::lead(Stage::Review));
                steps.push(step("复核结果并调整分工", (0..n).collect(), false));
            }
        }
        if steps.is_empty() {
            self.duties.push(Duty::lead(Stage::Final));
            steps.push(step("汇总团队结论", (0..n).collect(), false));
        }
        self.start = n;
        Ok(steps)
    }

    fn collect(
        &mut self,
        run: &Run,
        stage: Stage,
        i: usize,
        agents: &BTreeSet<String>,
    ) -> Result<()> {
        let text = &run.steps[i].task.as_ref().context("缺少成员结果")?.answer;
        let from = &self.duties[i].agent;
        if stage == Stage::Mail {
            let mut replies = vec![];
            for (index, m) in self.mail.iter().enumerate().filter(|(_, m)| {
                m.target == Some(i) && matches!(m.kind, Kind::Ask | Kind::Delegate)
            }) {
                ensure!(!text.trim().is_empty(), "成员未返回答复");
                replies.push(Letter {
                    from: from.clone(),
                    to: m.from.clone(),
                    kind: Kind::Reply,
                    body: text[..text.floor_char_boundary(4096)].into(),
                    source: i,
                    target: None,
                    reply_to: Some(index),
                });
            }
            self.mail.extend(replies);
            return Ok(());
        }
        // Only a complete typed envelope can request delivery. Ordinary answers stay data.
        let Ok(report) = serde_json::from_str::<Report>(unfence(text)) else {
            return Ok(());
        };
        ensure!(
            !report.answer.trim().is_empty() && report.messages.len() <= 2,
            "成员答复为空或消息过多"
        );
        ensure!(
            report.messages.is_empty() || run.steps.len() + 2 * agents.len() < 16,
            "协作已到收尾阶段，请直接返回工作结果"
        );
        for msg in report.messages {
            ensure!(
                msg.kind != Kind::Reply && &msg.to != from && agents.contains(&msg.to),
                "收件人不存在或消息类型无效"
            );
            ensure!(
                !msg.body.trim().is_empty() && msg.body.len() <= 2048,
                "消息不能为空或超过 2 KiB"
            );
            self.mail.push(Letter {
                from: from.clone(),
                to: msg.to,
                kind: msg.kind,
                body: msg.body,
                source: i,
                target: None,
                reply_to: None,
            });
        }
        Ok(())
    }
}
