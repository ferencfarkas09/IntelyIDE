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
/// Versions of one step kept in `state.json`. Older versions stay on disk as files (`<step>/v<N>`), they are only no longer
/// listed, so a long run cannot grow its state past the size a state may be read back at.
pub const MAX_VERSIONS_KEPT: usize = 16;
/// Characters of the summary kept for a version that is no longer the latest (the latest keeps [`MAX_SUMMARY_CHARS`]).
pub const OLD_SUMMARY_CHARS: usize = 240;
/// A stored counter (attempts, sequence numbers, versions) at or above this is not something this crate wrote: a damaged or
/// hand-edited state is refused, so no counter can overflow while a run goes on.
pub const COUNTER_LIMIT: u32 = 1 << 30;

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
    /// `rerun`, `failed:<reason>`, `done`, `gate-opened`, `delivery-requested`,
    /// `delivery-authorized` (a gesture was spent and the "delivering" mark saved), `delivery-reopened` (the person said an
    /// interrupted delivery did not happen, so a new click is needed), `delivered`, `declined`, `recovered`, and
    /// `mode-tightened` (the user's approval setting was stricter than the run's saved one when it was opened or resumed).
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
    /// The id of the delivery request whose gesture was spent and whose effect may be under way. Saved BEFORE the IDE acts;
    /// a run that finds it set after a restart waits for the person's decision.
    #[serde(default)]
    pub delivering: Option<String>,
    /// Nonces of the gesture tokens already spent.
    pub spent_gestures: Vec<String>,
    pub next_seq: u32,
    pub events: Vec<RunEvent>,
    /// Counts the saves of this state. A save succeeds only when the stored state is the one this one was made from (see
    /// `Store::save_state`), so two handles on one run cannot both act on the same decision.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(type = f64))]
    pub revision: u64,
}

impl RunState {
    /// Checks a state read from storage against the loop it belongs to, so a damaged or hand-edited file is an error the
    /// caller can show and not a panic half way through a run.
    pub fn validate_against(
        &self,
        def: &crate::model::LoopDef,
        run_id: &str,
    ) -> Result<(), String> {
        use crate::model::{EdgeKind, NodeSpec};
        let bad = |m: String| -> Result<(), String> { Err(m) };
        if self.schema != STATE_SCHEMA {
            return bad(format!("state schema {} is not supported", self.schema));
        }
        if self.run_id != run_id {
            return bad("the state belongs to another run".into());
        }
        if self.loop_id != def.id {
            return bad("the state belongs to another loop".into());
        }
        if self.nodes.len() != def.nodes.len() {
            return bad("the state does not list the loop's steps".into());
        }
        if self.next_seq >= COUNTER_LIMIT || self.revision >= u64::MAX / 2 {
            return bad("a counter of the state is out of range".into());
        }
        if self.baseline_tokens > self.tokens_used || self.baseline_elapsed_ms > self.elapsed_ms {
            return bad("the budget baseline is above the totals".into());
        }
        for n in &def.nodes {
            let Some(st) = self.nodes.get(&n.id) else {
                return bad(format!("no state for step {}", n.id));
            };
            if st.attempts >= COUNTER_LIMIT
                || st.versions.iter().any(|v| v.version >= COUNTER_LIMIT)
            {
                return bad(format!("step {} has a counter out of range", n.id));
            }
            for (i, v) in st.versions.iter().enumerate() {
                if v.version as usize <= i || (i > 0 && v.version <= st.versions[i - 1].version) {
                    return bad(format!("step {} has versions out of order", n.id));
                }
            }
            match (st.status, &n.spec) {
                (NodeStatus::WaitingGate, NodeSpec::HumanGate(_)) => {}
                (NodeStatus::WaitingGate, _) => {
                    return bad(format!("step {} waits at a gate but is not one", n.id))
                }
                (NodeStatus::WaitingDeliver, NodeSpec::Deliver(_)) => {
                    if self.pending_deliver.as_ref().map(|r| r.node_id.as_str())
                        != Some(n.id.as_str())
                    {
                        return bad(format!(
                            "step {} waits to deliver without a pending request",
                            n.id
                        ));
                    }
                }
                (NodeStatus::WaitingDeliver, _) => {
                    return bad(format!(
                        "step {} waits to deliver but is not a delivery",
                        n.id
                    ))
                }
                _ => {}
            }
        }
        if let Some(r) = &self.pending_deliver {
            let Some(node) = def.node(&r.node_id) else {
                return bad("the pending delivery names an unknown step".into());
            };
            let NodeSpec::Deliver(d) = &node.spec else {
                return bad("the pending delivery is not at a delivery step".into());
            };
            if r.run_id != self.run_id || r.from_step != d.from {
                return bad("the pending delivery does not match its step".into());
            }
            let known = self.nodes.get(&r.from_step).is_some_and(|n| {
                n.versions
                    .iter()
                    .any(|v| v.version == r.version && v.hash == r.content_hash)
            });
            if !known {
                return bad("the pending delivery names a result that is not recorded".into());
            }
            if self.nodes.get(&r.node_id).map(|n| n.status) != Some(NodeStatus::WaitingDeliver) {
                return bad("the pending delivery's step is not waiting".into());
            }
        } else if self.delivering.is_some() {
            return bad("a delivery is marked as under way without a pending request".into());
        }
        if self.delivering.is_some() && self.spent_gestures.is_empty() {
            return bad("a delivery is marked as under way but no gesture was spent".into());
        }
        if let Some(d) = &self.delivering {
            if self.pending_deliver.as_ref().map(|r| &r.request_id) != Some(d) {
                return bad("the delivery mark does not match the pending request".into());
            }
        }
        for (id, st) in &self.edges {
            let Some(e) = def.edge(id) else {
                return bad(format!("the state settles an unknown edge {id}"));
            };
            let _ = st;
            if e.kind == EdgeKind::Return {
                return bad(format!("the state settles the return edge {id}"));
            }
        }
        for (id, n) in &self.returns {
            match def.edge(id) {
                Some(e) if e.kind == EdgeKind::Return && *n <= e.max_attempts.unwrap_or(0) => {}
                _ => {
                    return bad(format!(
                        "the state counts returns on {id}, which is not a return edge it allows"
                    ))
                }
            }
        }
        Ok(())
    }
}
