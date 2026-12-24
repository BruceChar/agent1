//! Local adaptation of Orca's send receipt and wait verdict. See THIRD_PARTY_NOTICES.md.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub(crate) const MAX_PENDING: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    AdmittedQueued,
    AdmittedSubmitted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub request_id: String,
    pub text: String,
    pub paused: bool,
    pub reason: Option<String>,
    #[serde(skip)]
    pub composed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Serialize, Deserialize)]
pub struct Task {
    pub session: String,
    pub request_id: String,
    pub state: State,
    pub text: String,
    pub answer: String,
    #[serde(skip)]
    pub last_start: usize,
    #[serde(skip)]
    pub activity: Option<Activity>,
    pub outputs: Vec<String>,
    pub error: Option<String>,
    pub approvals: Vec<Value>,
}

/// A bounded preview of the latest tool item for the native conversation.
#[derive(Debug, Serialize, Deserialize)]
pub struct Activity {
    pub title: String,
    pub detail: String,
    pub status: String,
}

impl Task {
    /// The last assistant item, including its accumulated deltas.
    pub fn last_message(&self) -> &str {
        self.answer.get(self.last_start..).unwrap_or_default()
    }

    /// Earlier assistant items, without the separator before the last one.
    pub fn commentary(&self) -> &str {
        self.answer
            .get(..self.last_start)
            .and_then(|s| s.strip_suffix("\n\n"))
            .unwrap_or_default()
    }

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
