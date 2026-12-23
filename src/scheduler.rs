//! Local adaptation of Orca's send receipt and wait verdict. See THIRD_PARTY_NOTICES.md.
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

pub(crate) const MAX_PENDING: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    AdmittedQueued,
    AdmittedSubmitted,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Receipt {
    pub session: String,
    pub request_id: String,
    pub delivery: Delivery,
}

impl Receipt {
    pub(crate) fn new(session: &str, request_id: String, queued: bool) -> Self {
        Self {
            session: session.into(),
            request_id,
            delivery: if queued {
                Delivery::AdmittedQueued
            } else {
                Delivery::AdmittedSubmitted
            },
        }
    }
}

pub(crate) fn validate_id(key: &str) -> Result<()> {
    ensure!(
        Uuid::try_parse(key).is_ok_and(|u| u.get_version_num() == 4 && u.to_string() == key),
        "请求 ID 需为小写 UUID v4"
    );
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub struct Pending {
    pub request_id: String,
    pub text: String,
    pub paused: bool,
    pub reason: Option<String>,
    #[serde(skip)]
    pub(crate) composed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Queued,
    Running,
    Waiting,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Paused,
}

#[derive(Debug, Serialize)]
pub struct Task {
    pub session: String,
    pub request_id: String,
    pub state: State,
    pub text: String,
    pub answer: String,
    pub outputs: Vec<String>,
    pub error: Option<String>,
    pub approvals: Vec<Value>,
}

impl Task {
    pub fn terminal(&self) -> bool {
        matches!(
            self.state,
            State::Completed | State::Cancelled | State::Failed | State::Interrupted
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Done,
    NeedsApproval,
    Paused,
    TimedOut,
    Interrupted,
}

#[derive(Debug, Serialize)]
pub struct WaitResult {
    pub status: Verdict,
    #[serde(flatten)]
    pub task: Task,
}

impl WaitResult {
    pub(crate) fn new(task: Task) -> Self {
        // A request only finishes on evidence from its own turn, never on session idleness.
        let status = match task.state {
            State::Queued | State::Running => Verdict::TimedOut,
            State::Waiting => Verdict::NeedsApproval,
            State::Paused => Verdict::Paused,
            State::Interrupted => Verdict::Interrupted,
            State::Completed | State::Cancelled | State::Failed => Verdict::Done,
        };
        Self { status, task }
    }
}
