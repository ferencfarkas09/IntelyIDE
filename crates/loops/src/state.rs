//! The persisted state of one run. It is rewritten after every step, so a run resumes after a restart exactly where it was.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::approval::ApprovalMode;
use crate::model::RunBudget;

pub const STATE_SCHEMA: u32 = 1;
/// Characters of a deliverable's summary kept in the state (the full text is in the deliverable file).
pub const MAX_SUMMARY_CHARS: usize = 4000;
/// Characters of failing output or a reviewer's note a return edge carries.
pub const MAX_FEEDBACK_CHARS: usize = 8000;
/// Events kept in the state for the run view.
pub const MAX_EVENTS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum NodeStatus {
    /// Not reached yet (or reset by a return or a re-run).
    Idle,
    Ready,
    Running,
    WaitingGate,
    WaitingDeliver,
    Succeeded,
    /// Failed, or rejected by a gate.
    Failed,
    /// Every way in was dead: a branch that was never taken.
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Success,
    Failure,
    Approved,
    Rejected,
}

impl Outcome {
    pub fn is_negative(self) -> bool {
        matches!(self, Outcome::Failure | Outcome::Rejected)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum EdgeState {
    /// The source finished with an outcome this edge follows.
    Arrived,
    /// The source finished and this edge is not followed.
    Dead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum FailReason {
    /// A step failed and no edge, and no return attempt, was left to take.
    Unhandled,
    /// A gate was rejected and nothing followed.
    Rejected,
    BudgetTokens,
    BudgetTime,
    /// The person declined the delivery.
    DeliverDeclined,
    /// A delivery had nothing to deliver.
    NothingToDeliver,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum RunStatus {
    Running,
    Paused,
    Done,
    Failed {
        node: Option<String>,
        reason: FailReason,
    },
    Cancelled,
}

impl RunStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            RunStatus::Done | RunStatus::Failed { .. } | RunStatus::Cancelled
        )
    }
}

/// One immutable version of a step's result, stored at `<state>/loops/runs/<runid>/<step>/v<N>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct DeliverableMeta {
    pub version: u32,
    /// Lower-case hex SHA-256 of the file's bytes.
    pub hash: String,
    pub bytes: u32,
    pub summary: String,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub created_ms: u64,
}

/// The failing output or reviewer's note a return edge hands to its target. Untrusted: it only ever reaches the target
/// inside an untrusted-data block (prompt) or one environment variable (script).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Feedback {
    pub from: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct NodeState {
    pub status: NodeStatus,
    /// How often the step was started in this run (kept over returns and re-runs).
    pub attempts: u32,
    pub last_outcome: Option<Outcome>,
    pub versions: Vec<DeliverableMeta>,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub tokens: u64,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub duration_ms: u64,
    pub feedback: Option<Feedback>,
    pub error: Option<String>,
    /// The person's note at a gate.
    pub note: Option<String>,
}

impl NodeState {
    pub fn new() -> Self {
        NodeState {
            status: NodeStatus::Idle,
            attempts: 0,
            last_outcome: None,
            versions: vec![],
            tokens: 0,
            duration_ms: 0,
            feedback: None,
            error: None,
            note: None,
        }
    }
    pub fn latest(&self) -> Option<&DeliverableMeta> {
        self.versions.last()
    }
}

impl Default for NodeState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct RunEvent {
    pub seq: u32,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub at_ms: u64,
    pub node: Option<String>,
    /// A short code: `started`, `step-started`, `step-finished:success`, `return:<edge>`, `paused`, `resumed`, `cancelled`,
    /// `rerun`, `failed:<reason>`, `done`, `delivery-requested`, `delivered`, `declined`, `recovered`.
    pub what: String,
}

/// What a person is asked to confirm before anything leaves the loop. Raised by a `deliver` step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct DeliverRequest {
    pub request_id: String,
    pub run_id: String,
    pub node_id: String,
    pub title: String,
    pub from_step: String,
    pub version: u32,
    pub content_hash: String,
    pub summary: String,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub created_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct RunState {
    pub schema: u32,
    pub run_id: String,
    pub loop_id: String,
    /// SHA-256 of the loop definition stored with the run (`def.json`). A run always uses its own snapshot.
    pub def_hash: String,
    pub inputs: BTreeMap<String, String>,
    /// The user's own approval setting when the run started.
    pub user_mode: ApprovalMode,
    /// The loop's mode narrowed by the user's: no step may be wider.
    pub run_mode: ApprovalMode,
    pub status: RunStatus,
    /// The loop's budget narrowed by the caller's.
    pub budget: RunBudget,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub tokens_used: u64,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub elapsed_ms: u64,
    /// Totals when the current pass began (start, or the last re-run); the budget is measured from here.
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub baseline_tokens: u64,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub baseline_elapsed_ms: u64,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub started_ms: u64,
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub updated_ms: u64,
    pub nodes: BTreeMap<String, NodeState>,
    /// Forward edges that have been settled.
    pub edges: BTreeMap<String, EdgeState>,
    /// How often each return edge was taken.
    pub returns: BTreeMap<String, u8>,
    pub pending_deliver: Option<DeliverRequest>,
    /// Nonces of the gesture tokens already spent.
    pub spent_gestures: Vec<String>,
    pub next_seq: u32,
    pub events: Vec<RunEvent>,
}
