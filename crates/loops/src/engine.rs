//! The engine: a deterministic state machine over a validated loop. It never starts a process, opens a socket or touches a
//! repository. Everything outside it goes through the traits below, which the IDE implements (and tests fake). The state is
//! saved after every step, so a restart resumes where the run was. Agent and approval steps wait for the IDE: while it is
//! closed a runner answers [`RunnerError::IdeUnavailable`] and the step simply stays ready.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::approval::{effective_mode, ApprovalMode};
use crate::graph::Graph;
use crate::model::*;
use crate::state::*;
use crate::store::{sha256_hex, Store, StoreError};
use crate::template::{self, Lookup, VarRef};
use crate::ui_gate::{DeliverPermit, GestureToken};
use crate::validate::{find_regions, require_valid, Issue, Region};

/// How long a gesture token stays valid after the person's click.
pub const GESTURE_TTL_MS: u64 = 60_000;
/// Spent gesture nonces kept in the state.
pub const MAX_SPENT_GESTURES: usize = 64;
/// Characters of a step's full output kept in its deliverable file. The file as a whole is also kept within
/// [`MAX_DELIVERABLE_BYTES`] (what a stored file may be read back at), so multibyte or escaped text is cut further: a result
/// that can be stored can always be read.
pub const MAX_STORED_OUTPUT_CHARS: usize = 2_000_000;
/// The most a deliverable file may hold: the same limit a stored file is read back at.
pub const MAX_DELIVERABLE_BYTES: usize = crate::store::MAX_READ_BYTES as usize;
/// Characters of one variable a step receives.
pub const MAX_VARIABLE_CHARS: usize = 20_000;

// ---------------------------------------------------------------------------------------------------------------- ports

pub trait Clock {
    fn now_ms(&self) -> u64;
}

/// What the IDE is asked to run for an agent step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRequest {
    pub run_id: String,
    pub node_id: String,
    pub attempt: u32,
    /// The rendered prompt: variables are inside untrusted-data blocks.
    pub prompt: String,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub place: Place,
    /// The mode the step must run in. Never wider than the user's setting.
    pub mode: ApprovalMode,
    pub timeout_secs: u32,
    pub token_budget: u32,
    pub writes: Vec<String>,
    /// Set when the run is cancelled; a runner stops the step soon after.
    pub cancel: CancelToken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentOutcome {
    pub success: bool,
    pub summary: String,
    /// The full result, when it is longer than the summary.
    pub output: Option<String>,
    pub tokens: u64,
    pub duration_ms: u64,
    pub error: Option<String>,
}

/// What the IDE is asked to run for a script step. `argv` and `stdin` are used as they are; the process gets exactly `env`
/// (plus what the runner adds to make a process work) and is never started through a shell the engine chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptRequest {
    pub run_id: String,
    pub node_id: String,
    pub attempt: u32,
    pub argv: Vec<String>,
    pub stdin: Option<String>,
    pub env: Vec<(String, String)>,
    pub timeout_secs: u32,
    /// The mode this script runs under (never wider than the user's setting). `readOnly` runs no script at all.
    pub mode: ApprovalMode,
    /// Paths the loop declares this script writes (informational: the engine cannot see what a program does).
    pub writes: Vec<String>,
    pub cancel: CancelToken,
}

/// A flag the IDE sets (from any thread) to stop a running step; the engine hands a clone to every request.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    /// Takes the flag back. For the host only, and only after the engine REFUSED a cancel it had set the flag for (a
    /// delivery began in between): a flag left set would cancel the run silently when it is reopened.
    pub fn clear(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl PartialEq for CancelToken {
    fn eq(&self, other: &Self) -> bool {
        self.is_cancelled() == other.is_cancelled()
    }
}
impl Eq for CancelToken {}

/// The answer of the person (or the IDE's own policy) to "run this script?" in Ask mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptConfirm {
    Allowed,
    Denied,
    /// Not answered yet; the engine asks again on the next tick.
    Pending,
    Unavailable,
}

/// The hash a person confirms: run, step, attempt, mode, program and arguments, input, environment (names and values), the
/// paths the step declares it writes, and the time limit. Every field is length-prefixed, so no value can imitate the
/// boundary between two fields (`A="1\x01B=2"` is not `A=1, B=2`).
pub fn script_request_hash(r: &ScriptRequest) -> String {
    fn field(s: &mut String, v: &str) {
        s.push_str(&v.len().to_string());
        s.push(':');
        s.push_str(v);
        s.push(';');
    }
    fn count(s: &mut String, tag: char, n: usize) {
        s.push(tag);
        s.push_str(&n.to_string());
        s.push('#');
    }
    let mut s = String::from("intely-loops/script-request/2\n");
    field(&mut s, &r.run_id);
    field(&mut s, &r.node_id);
    field(&mut s, &format!("{:?}", r.mode));
    field(&mut s, &r.timeout_secs.to_string());
    field(&mut s, &r.attempt.to_string());
    count(&mut s, 'a', r.argv.len());
    for a in &r.argv {
        field(&mut s, a);
    }
    match &r.stdin {
        Some(t) => {
            count(&mut s, 'i', 1);
            field(&mut s, t);
        }
        None => count(&mut s, 'i', 0),
    }
    count(&mut s, 'e', r.env.len());
    for (k, v) in &r.env {
        field(&mut s, k);
        field(&mut s, v);
    }
    count(&mut s, 'w', r.writes.len());
    for w in &r.writes {
        field(&mut s, w);
    }
    sha256_hex(s.as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptOutcome {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunnerError {
    /// The IDE (or the place the step must run) is not there now. The step stays ready; nothing is lost.
    #[error("the IDE is not available")]
    IdeUnavailable,
    /// The step could not run at all. It counts as a failed step.
    #[error("{0}")]
    Failed(String),
}

pub trait AgentRunner {
    fn run(&mut self, req: &AgentRequest) -> Result<AgentOutcome, RunnerError>;
    /// The user's approval setting NOW, when the host can tell. The engine narrows its stored setting to it before every
    /// agent step (never widens), so a setting tightened while a run is live reaches the next step.
    fn current_user_mode(&self) -> Option<ApprovalMode> {
        None
    }
}

pub trait ScriptRunner {
    /// Like [`AgentRunner::current_user_mode`], read before every script step.
    fn current_user_mode(&self) -> Option<ApprovalMode> {
        None
    }
    /// Called in `ask` mode before every run, with the hash of exactly what would run ([`script_request_hash`]). Put the
    /// question in front of the person on the first call and answer `Pending` until they decide.
    fn confirm(&mut self, req: &ScriptRequest, request_hash: &str) -> ScriptConfirm;
    fn run(&mut self, req: &ScriptRequest) -> Result<ScriptOutcome, RunnerError>;
}

/// A step of an earlier node, as a gate shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct StepSummary {
    pub node_id: String,
    pub version: u32,
    pub hash: String,
    pub summary: String,
}

/// What a person is asked at a gate. `request_id` is stable for one arrival at the gate, so asking again is idempotent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct GateRequest {
    pub request_id: String,
    pub run_id: String,
    pub node_id: String,
    pub message: String,
    pub steps: Vec<StepSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateAnswer {
    Pending,
    Approved {
        note: Option<String>,
    },
    Rejected {
        note: Option<String>,
    },
    /// The IDE is not there to ask.
    Unavailable,
}

pub trait GateWaiter {
    /// Called on every tick while the gate waits. The first call for a `request_id` should put the question in front of the
    /// person (the Needs-You inbox); later calls only look for the answer.
    fn poll(&mut self, req: &GateRequest) -> GateAnswer;
}

/// Everything a tick may use.
pub struct Ports<'a> {
    pub store: &'a mut dyn Store,
    pub clock: &'a dyn Clock,
    pub agents: &'a mut dyn AgentRunner,
    pub scripts: &'a mut dyn ScriptRunner,
    pub gates: &'a mut dyn GateWaiter,
}

// ---------------------------------------------------------------------------------------------------------------- errors

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error("storage: {0}")]
    Store(#[from] StoreError),
    #[error("the loop is not valid")]
    InvalidDef(Vec<Issue>),
    #[error("input `{id}`: {reason}")]
    BadInput { id: String, reason: String },
    #[error("a run id is 1 to 32 characters of a-z, 0-9 and -")]
    BadRunId,
    #[error("cannot {op} a run that is {status}")]
    InvalidState { op: &'static str, status: String },
    #[error("no step `{0}` in this loop")]
    UnknownNode(String),
    #[error("the run's own copy of the loop no longer matches the recorded hash")]
    DefChanged,
    #[error("a step asked for a wider approval mode than the user's setting")]
    ModeWidened,
    #[error("that gesture does not belong to the pending delivery")]
    GestureMismatch,
    #[error("that gesture was already used")]
    GestureSpent,
    #[error("that gesture is too old; ask the person again")]
    GestureExpired,
    #[error("there is no delivery waiting")]
    NoDelivery,
    #[error("a delivery is already under way; its result must be recorded or decided first")]
    DeliveryInProgress,
    #[error("stored run data is inconsistent: {0}")]
    Inconsistent(String),
}

// ---------------------------------------------------------------------------------------------------------------- params

#[derive(Debug, Clone)]
pub struct StartParams {
    pub run_id: String,
    pub inputs: BTreeMap<String, String>,
    /// The user's own approval setting. The loop and its steps can only narrow it.
    pub user_mode: ApprovalMode,
    /// A cap the caller adds to the loop's own budget; the smaller of each pair applies.
    pub extra_budget: RunBudget,
}

/// What a tick did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tick {
    /// A step ran and finished with this outcome.
    Ran { node: String, outcome: Outcome },
    /// A gate is open and nobody answered yet.
    Waiting { node: String },
    /// The IDE was needed and is not there; the step stays ready.
    WaitingForIde { node: String },
    /// A delivery waits for the person's click (see `ui_gate`).
    AwaitingDeliver(DeliverRequest),
    /// A delivery was authorised and its result is not recorded yet. After a restart this needs the person's decision
    /// (`resolve_interrupted_delivery`).
    DeliveryInProgress(DeliverRequest),
    /// Paused, or nothing to do.
    Idle,
    /// The run ended (this tick or earlier).
    Finished(RunStatus),
}

/// What the person says about a delivery that was under way when the run stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptedDelivery {
    /// It did happen.
    Delivered { reference: String },
    /// It did not happen; ask again (a new click is needed).
    NotDelivered,
    /// Leave it; the delivery is declined.
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliverOutcome {
    /// The IDE did what the person confirmed; `reference` says what (a branch name, a path); it is only recorded.
    Delivered {
        reference: String,
    },
    Declined,
}

/// Something that waits for a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NeedsYou {
    Gate { request: GateRequest },
    Delivery { request: DeliverRequest },
}

// ---------------------------------------------------------------------------------------------------------------- engine

pub struct Engine {
    def: LoopDef,
    state: RunState,
    regions: Vec<Region>,
    cancel: CancelToken,
}

struct Vars<'a> {
    state: &'a RunState,
}

impl Lookup for Vars<'_> {
    fn get(&self, v: &VarRef) -> String {
        match v {
            VarRef::Input(i) => self.state.inputs.get(i).cloned().unwrap_or_default(),
            VarRef::StepSummary(s) => self
                .state
                .nodes
                .get(s)
                .and_then(|n| n.latest())
                .map(|m| m.summary.clone())
                .unwrap_or_default(),
        }
    }
}

fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// The last `max` characters (the end of a log is what says why it failed).
fn tail(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        s.chars().skip(n - max).collect()
    }
}

fn def_hash(def: &LoopDef) -> String {
    sha256_hex(
        serde_json::to_string(def)
            .expect("a loop serialises")
            .as_bytes(),
    )
}

impl Engine {
    // ------------------------------------------------------------------------------------------------------ start / open

    /// Validates the loop and the inputs, writes the run to storage and makes the start step ready.
    pub fn start(
        store: &mut dyn Store,
        clock: &dyn Clock,
        def: LoopDef,
        p: StartParams,
    ) -> Result<Engine, EngineError> {
        require_valid(&def).map_err(EngineError::InvalidDef)?;
        if !valid_id(&p.run_id) {
            return Err(EngineError::BadRunId);
        }
        let inputs = resolve_inputs(&def, &p.inputs)?;
        let start = def
            .start()
            .ok_or_else(|| EngineError::InvalidDef(vec![Issue::NoStart]))?
            .id
            .clone();
        let now = clock.now_ms();
        let budget = RunBudget {
            max_tokens: min_opt(def.budget.max_tokens, p.extra_budget.max_tokens),
            max_seconds: min_opt(def.budget.max_seconds, p.extra_budget.max_seconds),
        };
        let run_mode = effective_mode(p.user_mode, def.approval, None);
        let mut nodes = BTreeMap::new();
        for n in &def.nodes {
            nodes.insert(n.id.clone(), NodeState::new());
        }
        nodes.get_mut(&start).expect("the start exists").status = NodeStatus::Ready;
        let state = RunState {
            schema: STATE_SCHEMA,
            run_id: p.run_id,
            loop_id: def.id.clone(),
            def_hash: def_hash(&def),
            inputs,
            user_mode: p.user_mode,
            run_mode,
            status: RunStatus::Running,
            budget,
            tokens_used: 0,
            elapsed_ms: 0,
            baseline_tokens: 0,
            baseline_elapsed_ms: 0,
            started_ms: now,
            updated_ms: now,
            nodes,
            edges: BTreeMap::new(),
            returns: BTreeMap::new(),
            pending_deliver: None,
            delivering: None,
            spent_gestures: vec![],
            next_seq: 0,
            events: vec![],
            revision: 0,
        };
        store.create_run(&state, &def)?;
        let regions = find_regions(&def);
        let mut e = Engine {
            def,
            state,
            regions,
            cancel: CancelToken::new(),
        };
        e.event(clock, None, "started");
        e.save(store, clock)?;
        Ok(e)
    }

    /// Loads a run after a restart. A step that was running when the IDE stopped is made ready again.
    ///
    /// `user_mode` is the user's approval setting NOW. A run only ever gets stricter: its saved setting is narrowed to the
    /// current one, so tightening the setting while a run was stopped takes effect when it resumes, and loosening it does not.
    pub fn open(
        store: &mut dyn Store,
        clock: &dyn Clock,
        run_id: &str,
        user_mode: ApprovalMode,
    ) -> Result<Engine, EngineError> {
        let mut state = store.load_state(run_id)?;
        let def = store.load_def(run_id)?;
        if def_hash(&def) != state.def_hash {
            return Err(EngineError::DefChanged);
        }
        require_valid(&def).map_err(EngineError::InvalidDef)?;
        state
            .validate_against(&def, run_id)
            .map_err(EngineError::Inconsistent)?;
        let narrowed = state.user_mode.min(user_mode);
        let tightened = narrowed != state.user_mode;
        state.user_mode = narrowed;
        state.run_mode = effective_mode(narrowed, def.approval, None);
        let regions = find_regions(&def);
        let mut e = Engine {
            def,
            state,
            regions,
            cancel: CancelToken::new(),
        };
        let interrupted: Vec<String> = e
            .state
            .nodes
            .iter()
            .filter(|(_, n)| n.status == NodeStatus::Running)
            .map(|(id, _)| id.clone())
            .collect();
        if tightened {
            e.event(clock, None, "mode-tightened");
        }
        if !interrupted.is_empty() || tightened {
            for id in &interrupted {
                e.state.nodes.get_mut(id).expect("listed").status = NodeStatus::Ready;
                e.event(clock, Some(id), "recovered");
            }
            e.save(store, clock)?;
        }
        Ok(e)
    }

    pub fn state(&self) -> &RunState {
        &self.state
    }

    pub fn def(&self) -> &LoopDef {
        &self.def
    }

    // ------------------------------------------------------------------------------------------------------ control

    pub fn pause(&mut self, store: &mut dyn Store, clock: &dyn Clock) -> Result<(), EngineError> {
        match self.state.status {
            RunStatus::Running => {
                self.state.status = RunStatus::Paused;
                self.event(clock, None, "paused");
                self.save(store, clock)
            }
            _ => Err(self.bad("pause")),
        }
    }

    /// Resumes a paused run under the user's approval setting NOW (`user_mode`). Like [`Engine::open`] it only ever narrows: a
    /// setting that was tightened while the run was paused takes effect for every step that runs after the resume, and a
    /// looser one changes nothing.
    pub fn resume(
        &mut self,
        store: &mut dyn Store,
        clock: &dyn Clock,
        user_mode: ApprovalMode,
    ) -> Result<(), EngineError> {
        match self.state.status {
            RunStatus::Paused => {
                let narrowed = self.state.user_mode.min(user_mode);
                if narrowed != self.state.user_mode {
                    self.state.user_mode = narrowed;
                    self.state.run_mode = effective_mode(narrowed, self.def.approval, None);
                    self.event(clock, None, "mode-tightened");
                }
                self.state.status = RunStatus::Running;
                self.event(clock, None, "resumed");
                self.save(store, clock)
            }
            _ => Err(self.bad("resume")),
        }
    }

    /// A flag to hand to the IDE: setting it (from any thread) stops the running step soon and ends the run as cancelled.
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    pub fn cancel(&mut self, store: &mut dyn Store, clock: &dyn Clock) -> Result<(), EngineError> {
        if self.state.status.is_terminal() {
            return Err(self.bad("cancel"));
        }
        // An authorised delivery may be under way: the effect may already have happened, so the mark is never cleared here.
        // The person says what happened first (`resolve_interrupted_delivery`, or the IDE's `complete_deliver`), then the run
        // can be cancelled.
        if self.state.delivering.is_some() {
            return Err(EngineError::DeliveryInProgress);
        }
        self.cancel.cancel();
        self.state.status = RunStatus::Cancelled;
        self.state.pending_deliver = None;
        for n in self.state.nodes.values_mut() {
            if matches!(
                n.status,
                NodeStatus::Running
                    | NodeStatus::Ready
                    | NodeStatus::WaitingGate
                    | NodeStatus::WaitingDeliver
            ) {
                n.status = NodeStatus::Idle;
            }
        }
        self.event(clock, None, "cancelled");
        self.save(store, clock)
    }

    /// Runs `node` and everything after it again. Earlier results and every stored version are kept; new results get new
    /// version numbers. The run budget applies from here, the totals are kept. A cancelled run cannot be re-run.
    pub fn rerun_from(
        &mut self,
        store: &mut dyn Store,
        clock: &dyn Clock,
        node: &str,
    ) -> Result<(), EngineError> {
        if self.state.status == RunStatus::Cancelled {
            return Err(self.bad("re-run"));
        }
        if self.state.delivering.is_some() {
            return Err(EngineError::DeliveryInProgress);
        }
        let g = Graph::new(&self.def);
        let i = g
            .index(node)
            .ok_or_else(|| EngineError::UnknownNode(node.to_string()))?;
        let mut set = g.reach(i);
        set.insert(i);
        let ids = reset_set(&self.def, &mut self.state, &g, &set, true);
        self.reset_nodes(&ids);
        self.state.nodes.get_mut(node).expect("known").status = NodeStatus::Ready;
        self.state.baseline_tokens = self.state.tokens_used;
        self.state.baseline_elapsed_ms = self.state.elapsed_ms;
        // a paused run stays paused: only a person's resume starts it again
        if self.state.status != RunStatus::Paused {
            self.state.status = RunStatus::Running;
        }
        self.event(clock, Some(node), "rerun");
        self.save(store, clock)
    }

    /// Everything that waits for a person right now.
    pub fn needs_you(&self) -> Vec<NeedsYou> {
        let mut v = Vec::new();
        if self.state.status != RunStatus::Running && self.state.status != RunStatus::Paused {
            return v;
        }
        for n in &self.def.nodes {
            if self.state.nodes[&n.id].status == NodeStatus::WaitingGate {
                if let Some(r) = self.gate_request(&n.id) {
                    v.push(NeedsYou::Gate { request: r });
                }
            }
        }
        // while a delivery is under way there is nothing to click: the person's decision is about what happened to it
        if self.state.delivering.is_none() {
            if let Some(r) = &self.state.pending_deliver {
                v.push(NeedsYou::Delivery { request: r.clone() });
            }
        }
        v
    }

    // ------------------------------------------------------------------------------------------------------ delivery

    /// First phase of a delivery: checks the person's gesture, spends it and saves the "delivering" mark. The IDE does what the
    /// person confirmed only AFTER this returns, then reports the result with [`Engine::complete_deliver`]. The gesture is
    /// single-use, bound to this run's pending request and its content hash, and valid for [`GESTURE_TTL_MS`] after the click
    /// (that limit applies here, before anything happens; the permit it returns does not expire). The engine delivers nothing
    /// itself.
    pub fn authorize_deliver(
        &mut self,
        store: &mut dyn Store,
        clock: &dyn Clock,
        token: GestureToken,
    ) -> Result<DeliverPermit, EngineError> {
        if self.state.status != RunStatus::Running {
            return Err(self.bad("deliver"));
        }
        let req = self
            .state
            .pending_deliver
            .clone()
            .ok_or(EngineError::NoDelivery)?;
        if self.state.delivering.is_some() {
            return Err(EngineError::DeliveryInProgress);
        }
        if token.run_id() != req.run_id
            || token.request_id() != req.request_id
            || token.content_hash() != req.content_hash
        {
            return Err(EngineError::GestureMismatch);
        }
        if self.state.spent_gestures.iter().any(|n| n == token.nonce()) {
            return Err(EngineError::GestureSpent);
        }
        let now = clock.now_ms();
        if now.saturating_sub(token.minted_ms()) > GESTURE_TTL_MS
            || token.minted_ms() > now.saturating_add(1000)
        {
            return Err(EngineError::GestureExpired);
        }
        // the deliverable must still be exactly what the person was shown
        store.read_deliverable(&req.run_id, &req.from_step, req.version, &req.content_hash)?;
        let backup = self.state.clone();
        let nonce = token.nonce().to_string();
        self.state.spent_gestures.push(nonce.clone());
        if self.state.spent_gestures.len() > MAX_SPENT_GESTURES {
            let drop = self.state.spent_gestures.len() - MAX_SPENT_GESTURES;
            self.state.spent_gestures.drain(..drop);
        }
        self.state.delivering = Some(req.request_id.clone());
        let node = req.node_id.clone();
        self.event(clock, Some(&node), "delivery-authorized");
        if let Err(e) = self.save(store, clock) {
            // nothing was saved, so nothing is authorised: the IDE must not act, and this handle is as it was
            self.state = backup;
            return Err(e);
        }
        Ok(DeliverPermit::new(req.run_id, req.request_id, nonce))
    }

    /// Second phase: records what the IDE did. The permit is consumed. Works while the run is running or paused (the effect
    /// already happened, so its result must be recorded); a paused run stays paused.
    pub fn complete_deliver(
        &mut self,
        store: &mut dyn Store,
        clock: &dyn Clock,
        permit: DeliverPermit,
        outcome: DeliverOutcome,
    ) -> Result<(), EngineError> {
        if !matches!(self.state.status, RunStatus::Running | RunStatus::Paused) {
            return Err(self.bad("complete a delivery of"));
        }
        let req = self
            .state
            .pending_deliver
            .clone()
            .ok_or(EngineError::NoDelivery)?;
        // the permit must be the one issued for the authorisation that is under way NOW: the nonce it carries is the one the
        // latest authorisation spent, so a permit from before a reopened delivery cannot complete the new one
        if self.state.delivering.as_deref() != Some(req.request_id.as_str())
            || permit.run_id() != req.run_id
            || permit.request_id() != req.request_id
            || self.state.spent_gestures.last().map(String::as_str) != Some(permit.nonce())
        {
            return Err(EngineError::GestureMismatch);
        }
        self.finish_delivery(clock, &req, outcome);
        self.save(store, clock)
    }

    /// After a restart (or a crash) a delivery may have been under way without a recorded result. Nothing is retried by
    /// itself: the person says what happened.
    pub fn resolve_interrupted_delivery(
        &mut self,
        store: &mut dyn Store,
        clock: &dyn Clock,
        decision: InterruptedDelivery,
    ) -> Result<(), EngineError> {
        if !matches!(self.state.status, RunStatus::Running | RunStatus::Paused) {
            return Err(self.bad("resolve a delivery of"));
        }
        let req = self
            .state
            .pending_deliver
            .clone()
            .ok_or(EngineError::NoDelivery)?;
        if self.state.delivering.is_none() {
            return Err(EngineError::NoDelivery);
        }
        match decision {
            InterruptedDelivery::Delivered { reference } => {
                self.finish_delivery(clock, &req, DeliverOutcome::Delivered { reference })
            }
            InterruptedDelivery::Declined => {
                self.finish_delivery(clock, &req, DeliverOutcome::Declined)
            }
            // nothing left the loop: ask again, which needs a new gesture
            InterruptedDelivery::NotDelivered => {
                self.state.delivering = None;
                self.event(clock, Some(&req.node_id), "delivery-reopened");
            }
        }
        self.save(store, clock)
    }

    fn finish_delivery(
        &mut self,
        clock: &dyn Clock,
        req: &DeliverRequest,
        outcome: DeliverOutcome,
    ) {
        self.state.pending_deliver = None;
        self.state.delivering = None;
        let node = req.node_id.clone();
        match outcome {
            DeliverOutcome::Delivered { reference } => {
                let n = self.state.nodes.get_mut(&node).expect("known");
                n.status = NodeStatus::Succeeded;
                n.last_outcome = Some(Outcome::Success);
                n.note = Some(cut(&reference, 200));
                self.event(clock, Some(&node), "delivered");
            }
            DeliverOutcome::Declined => {
                let n = self.state.nodes.get_mut(&node).expect("known");
                n.status = NodeStatus::Failed;
                n.last_outcome = Some(Outcome::Failure);
                self.event(clock, Some(&node), "declined");
                self.state.status = RunStatus::Failed {
                    node: Some(node.clone()),
                    reason: FailReason::DeliverDeclined,
                };
                self.event(clock, Some(&node), "failed:deliverDeclined");
            }
        }
        self.finish_if_idle(clock);
    }

    // ------------------------------------------------------------------------------------------------------ tick

    /// Does the next piece of work: runs one ready step, or asks a waiting gate. Saves the state before and after a step.
    pub fn tick(&mut self, p: &mut Ports) -> Result<Tick, EngineError> {
        // a delivery under way is not cancelled from under the IDE (see `cancel`): the run waits for its result
        if self.cancel.is_cancelled()
            && !self.state.status.is_terminal()
            && self.state.delivering.is_none()
        {
            self.cancel(p.store, p.clock)?;
        }
        match &self.state.status {
            RunStatus::Paused => return Ok(Tick::Idle),
            s if s.is_terminal() => return Ok(Tick::Finished(s.clone())),
            _ => {}
        }
        if let Some(r) = &self.state.pending_deliver {
            return Ok(if self.state.delivering.is_some() {
                Tick::DeliveryInProgress(r.clone())
            } else {
                Tick::AwaitingDeliver(r.clone())
            });
        }
        if let Some(fail) = self.budget_exceeded() {
            self.state.status = RunStatus::Failed {
                node: None,
                reason: fail,
            };
            self.event(p.clock, None, &format!("failed:{}", reason_code(fail)));
            self.save(p.store, p.clock)?;
            return Ok(Tick::Finished(self.state.status.clone()));
        }
        // 1. a ready step, in the loop's own order
        let ready = self
            .def
            .nodes
            .iter()
            .find(|n| self.state.nodes[&n.id].status == NodeStatus::Ready)
            .map(|n| n.id.clone());
        if let Some(id) = ready {
            return self.run_node(&id, p);
        }
        // 2. open gates
        let waiting: Vec<String> = self
            .def
            .nodes
            .iter()
            .filter(|n| self.state.nodes[&n.id].status == NodeStatus::WaitingGate)
            .map(|n| n.id.clone())
            .collect();
        let mut first_waiting = None;
        for id in waiting {
            let req = self.gate_request(&id).expect("a gate has a request");
            match p.gates.poll(&req) {
                GateAnswer::Pending => {
                    first_waiting.get_or_insert(id);
                }
                GateAnswer::Unavailable => return Ok(Tick::WaitingForIde { node: id }),
                GateAnswer::Approved { note } => {
                    self.state.nodes.get_mut(&id).expect("known").note =
                        note.map(|n| cut(&n, MAX_FEEDBACK_CHARS));
                    self.finish_node(&id, Outcome::Approved, None, p.clock);
                    self.save(p.store, p.clock)?;
                    return Ok(Tick::Ran {
                        node: id,
                        outcome: Outcome::Approved,
                    });
                }
                GateAnswer::Rejected { note } => {
                    let note = note.map(|n| cut(&n, MAX_FEEDBACK_CHARS));
                    self.state.nodes.get_mut(&id).expect("known").note = note.clone();
                    self.finish_node(
                        &id,
                        Outcome::Rejected,
                        Some(note.unwrap_or_else(|| {
                            "The reviewer rejected the result without a note.".into()
                        })),
                        p.clock,
                    );
                    self.save(p.store, p.clock)?;
                    return Ok(Tick::Ran {
                        node: id,
                        outcome: Outcome::Rejected,
                    });
                }
            }
        }
        if let Some(node) = first_waiting {
            return Ok(Tick::Waiting { node });
        }
        // 3. nothing is ready or waiting: the run is over
        if self.finish_if_idle(p.clock) {
            self.save(p.store, p.clock)?;
            return Ok(Tick::Finished(self.state.status.clone()));
        }
        Ok(Tick::Idle)
    }

    /// Ticks until the run waits for something outside (a gate, a delivery, the IDE), is paused or ends.
    pub fn drive(&mut self, p: &mut Ports) -> Result<Tick, EngineError> {
        for _ in 0..10_000 {
            match self.tick(p)? {
                Tick::Ran { .. } => continue,
                other => return Ok(other),
            }
        }
        Err(EngineError::Inconsistent(
            "a run did not settle within 10000 steps".into(),
        ))
    }

    fn run_node(&mut self, id: &str, p: &mut Ports) -> Result<Tick, EngineError> {
        let node = self.def.node(id).expect("listed").clone();
        match &node.spec {
            NodeSpec::Agent(a) => self.run_agent(id, a, p),
            NodeSpec::Script(s) => self.run_script(id, s, p),
            NodeSpec::Join(_) => {
                let incomplete = self
                    .state
                    .nodes
                    .get_mut(id)
                    .expect("known")
                    .error
                    .take()
                    .is_some();
                {
                    let n = self.state.nodes.get_mut(id).expect("known");
                    n.attempts = n.attempts.saturating_add(1);
                }
                let outcome = if incomplete {
                    Outcome::Failure
                } else {
                    Outcome::Success
                };
                if incomplete {
                    self.state.nodes.get_mut(id).expect("known").error =
                        Some("a branch did not succeed".into());
                }
                self.finish_node(
                    id,
                    outcome,
                    incomplete.then(|| "A parallel branch did not succeed.".to_string()),
                    p.clock,
                );
                self.save(p.store, p.clock)?;
                Ok(Tick::Ran {
                    node: id.to_string(),
                    outcome,
                })
            }
            NodeSpec::HumanGate(_) => {
                let n = self.state.nodes.get_mut(id).expect("known");
                n.status = NodeStatus::WaitingGate;
                n.attempts = n.attempts.saturating_add(1);
                self.event(p.clock, Some(id), "gate-opened");
                self.save(p.store, p.clock)?;
                // ask at once, so the question is in front of the person after one tick
                self.tick(p)
            }
            NodeSpec::Deliver(d) => self.raise_delivery(id, d, p),
        }
    }

    /// Narrows the stored user setting to `mode` (never widens). Returns whether it changed; the caller saves.
    fn narrow_to(&mut self, mode: ApprovalMode, clock: &dyn Clock) -> bool {
        let narrowed = self.state.user_mode.min(mode);
        if narrowed == self.state.user_mode {
            return false;
        }
        self.state.user_mode = narrowed;
        self.state.run_mode = effective_mode(narrowed, self.def.approval, None);
        self.event(clock, None, "mode-tightened");
        true
    }

    /// The user's approval setting is `user_mode` NOW: a stricter one applies from the next step of a live run (and a
    /// re-run), a looser one changes nothing.
    pub fn narrow_user_mode(
        &mut self,
        store: &mut dyn Store,
        clock: &dyn Clock,
        user_mode: ApprovalMode,
    ) -> Result<(), EngineError> {
        if self.narrow_to(user_mode, clock) {
            self.save(store, clock)?;
        }
        Ok(())
    }

    fn run_agent(&mut self, id: &str, a: &AgentSpec, p: &mut Ports) -> Result<Tick, EngineError> {
        if let Some(m) = p.agents.current_user_mode() {
            if self.narrow_to(m, p.clock) {
                self.save(p.store, p.clock)?;
            }
        }
        let mode = effective_mode(self.state.user_mode, self.def.approval, a.approval);
        if !mode.narrows(self.state.user_mode) {
            return Err(EngineError::ModeWidened);
        }
        let tokens = template::parse(&a.prompt).expect("validated");
        let feedback = self.state.nodes[id].feedback.clone();
        let label;
        let extra: Vec<(&str, &str)> = match &feedback {
            Some(f) => {
                label = format!("returned-feedback from {}", f.from);
                vec![(label.as_str(), f.text.as_str())]
            }
            None => vec![],
        };
        let prompt = template::render_prompt(
            &tokens,
            &Vars { state: &self.state },
            MAX_VARIABLE_CHARS,
            &extra,
        );
        let attempt = self.state.nodes[id].attempts + 1;
        // a step never gets more than what is left of the run's budget
        let (timeout_secs, token_budget) = self.clamp_limits(a.timeout_secs, a.token_budget);
        let req = AgentRequest {
            run_id: self.state.run_id.clone(),
            node_id: id.to_string(),
            attempt,
            prompt,
            role: a.role.clone(),
            provider: a.provider.clone(),
            model: a.model.clone(),
            place: a.place.clone(),
            mode,
            timeout_secs,
            token_budget,
            writes: a.writes.clone(),
            cancel: self.cancel.clone(),
        };
        self.mark_running(id, p)?;
        let t0 = p.clock.now_ms();
        let result = p.agents.run(&req);
        let wall = p.clock.now_ms().saturating_sub(t0);
        let out = match result {
            Err(RunnerError::IdeUnavailable) => {
                self.unstart(id);
                self.save(p.store, p.clock)?;
                return Ok(Tick::WaitingForIde {
                    node: id.to_string(),
                });
            }
            Err(RunnerError::Failed(m)) => AgentOutcome {
                success: false,
                summary: cut(&m, MAX_SUMMARY_CHARS),
                output: None,
                tokens: 0,
                duration_ms: 0,
                error: Some(m),
            },
            Ok(o) => o,
        };
        let over_budget = out.tokens > token_budget as u64;
        let mut error = out.error.clone();
        let success = out.success && !over_budget;
        if over_budget && out.success {
            error = Some("the step used more tokens than its budget".into());
        }
        let content = json_bytes(
            &out.summary,
            out.output.as_deref(),
            &[("tokens", out.tokens.to_string())],
        );
        self.put_version(id, &content, &out.summary, p)?;
        // the clock is the engine's own: a runner that under-reports its time does not get free time
        self.account(id, out.tokens, out.duration_ms.max(wall));
        if let Some(t) = self.cancelled_during_step(p)? {
            return Ok(t);
        }
        let fb = (!success).then(|| error.clone().unwrap_or_else(|| out.summary.clone()));
        let n = self.state.nodes.get_mut(id).expect("known");
        n.error = error;
        let outcome = if success {
            Outcome::Success
        } else {
            Outcome::Failure
        };
        self.finish_node(id, outcome, fb, p.clock);
        self.save(p.store, p.clock)?;
        Ok(Tick::Ran {
            node: id.to_string(),
            outcome,
        })
    }

    fn run_script(&mut self, id: &str, s: &ScriptSpec, p: &mut Ports) -> Result<Tick, EngineError> {
        if let Some(m) = p.scripts.current_user_mode() {
            if self.narrow_to(m, p.clock) {
                self.save(p.store, p.clock)?;
            }
        }
        let mode = effective_mode(self.state.user_mode, self.def.approval, None);
        if !mode.narrows(self.state.user_mode) {
            return Err(EngineError::ModeWidened);
        }
        let attempt = self.state.nodes[id].attempts + 1;
        let vars = Vars { state: &self.state };
        let mut env: Vec<(String, String)> = Vec::new();
        for b in &s.env {
            let toks = template::parse(&b.value).expect("validated");
            env.push((
                b.name.clone(),
                template::render_plain(&toks, &vars, MAX_VARIABLE_CHARS),
            ));
        }
        env.push(("LOOP_RUN_ID".into(), self.state.run_id.clone()));
        env.push(("LOOP_NODE_ID".into(), id.to_string()));
        env.push(("LOOP_ATTEMPT".into(), attempt.to_string()));
        if let Some(f) = &self.state.nodes[id].feedback {
            env.push((
                "LOOP_RETURN_FEEDBACK".into(),
                template::clean(&f.text, MAX_FEEDBACK_CHARS),
            ));
            env.push(("LOOP_RETURN_FROM".into(), f.from.clone()));
        }
        let (timeout_secs, _) = self.clamp_limits(s.timeout_secs, 1);
        let req = ScriptRequest {
            run_id: self.state.run_id.clone(),
            node_id: id.to_string(),
            attempt,
            argv: s.argv.clone(),
            stdin: s.stdin.clone(),
            env,
            timeout_secs,
            mode,
            writes: s.writes.clone(),
            cancel: self.cancel.clone(),
        };
        // A script is a program nobody reviews while it runs, so the mode decides whether it runs at all:
        // read-only never runs one, ask runs one only after the person confirmed exactly this request.
        match mode {
            ApprovalMode::ReadOnly => {
                let n = self.state.nodes.get_mut(id).expect("known");
                n.attempts = n.attempts.saturating_add(1);
                let why = "scripts are not allowed in read-only mode".to_string();
                n.error = Some(why.clone());
                self.finish_node(id, Outcome::Failure, Some(why), p.clock);
                self.save(p.store, p.clock)?;
                return Ok(Tick::Ran {
                    node: id.to_string(),
                    outcome: Outcome::Failure,
                });
            }
            ApprovalMode::Ask => match p.scripts.confirm(&req, &script_request_hash(&req)) {
                ScriptConfirm::Allowed => {}
                ScriptConfirm::Pending => {
                    return Ok(Tick::Waiting {
                        node: id.to_string(),
                    })
                }
                ScriptConfirm::Unavailable => {
                    return Ok(Tick::WaitingForIde {
                        node: id.to_string(),
                    })
                }
                ScriptConfirm::Denied => {
                    let n = self.state.nodes.get_mut(id).expect("known");
                    n.attempts = n.attempts.saturating_add(1);
                    let why = "the person did not confirm this script".to_string();
                    n.error = Some(why.clone());
                    self.finish_node(id, Outcome::Failure, Some(why), p.clock);
                    self.save(p.store, p.clock)?;
                    return Ok(Tick::Ran {
                        node: id.to_string(),
                        outcome: Outcome::Failure,
                    });
                }
            },
            _ => {}
        }
        self.mark_running(id, p)?;
        let t0 = p.clock.now_ms();
        let result = p.scripts.run(&req);
        let wall = p.clock.now_ms().saturating_sub(t0);
        let out = match result {
            Err(RunnerError::IdeUnavailable) => {
                self.unstart(id);
                self.save(p.store, p.clock)?;
                return Ok(Tick::WaitingForIde {
                    node: id.to_string(),
                });
            }
            Err(RunnerError::Failed(m)) => ScriptOutcome {
                exit_code: None,
                timed_out: false,
                stdout: String::new(),
                stderr: m,
                duration_ms: 0,
            },
            Ok(o) => o,
        };
        let success = out.exit_code == Some(0) && !out.timed_out;
        let summary = if out.stdout.trim().is_empty() {
            format!(
                "exit code {}",
                out.exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "none".into())
            )
        } else {
            tail(out.stdout.trim_end(), MAX_SUMMARY_CHARS)
        };
        let full = format!("stdout:\n{}\n\nstderr:\n{}", out.stdout, out.stderr);
        let content = json_bytes(
            &summary,
            Some(&full),
            &[
                (
                    "exitCode",
                    out.exit_code.map(|c| c.to_string()).unwrap_or_default(),
                ),
                ("timedOut", out.timed_out.to_string()),
            ],
        );
        self.put_version(id, &content, &summary, p)?;
        self.account(id, 0, out.duration_ms.max(wall));
        if let Some(t) = self.cancelled_during_step(p)? {
            return Ok(t);
        }
        let fb = (!success).then(|| {
            let why = if out.timed_out {
                "The script timed out.".to_string()
            } else {
                format!(
                    "The script exited with code {}.",
                    out.exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "none".into())
                )
            };
            tail(
                &format!(
                    "{why}\n{}\n{}",
                    out.stderr.trim_end(),
                    out.stdout.trim_end()
                ),
                MAX_FEEDBACK_CHARS,
            )
        });
        self.state.nodes.get_mut(id).expect("known").error = fb.clone();
        let outcome = if success {
            Outcome::Success
        } else {
            Outcome::Failure
        };
        self.finish_node(id, outcome, fb, p.clock);
        self.save(p.store, p.clock)?;
        Ok(Tick::Ran {
            node: id.to_string(),
            outcome,
        })
    }

    /// What is left of the run's budget caps a step's own limits (never below one second or one token).
    fn clamp_limits(&self, timeout_secs: u32, token_budget: u32) -> (u32, u32) {
        let st = &self.state;
        let tokens = st.budget.max_tokens.map_or(token_budget as u64, |m| {
            (m as u64).saturating_sub(st.tokens_used.saturating_sub(st.baseline_tokens))
        });
        let secs = st.budget.max_seconds.map_or(timeout_secs as u64, |m| {
            (m as u64 * 1000)
                .saturating_sub(st.elapsed_ms.saturating_sub(st.baseline_elapsed_ms))
                .div_ceil(1000)
        });
        (
            (timeout_secs as u64).min(secs).max(1) as u32,
            (token_budget as u64).min(tokens).max(1) as u32,
        )
    }

    /// When the IDE asked to cancel while a step ran: the step's result is kept, then the run ends as cancelled.
    fn cancelled_during_step(&mut self, p: &mut Ports) -> Result<Option<Tick>, EngineError> {
        if !self.cancel.is_cancelled() {
            return Ok(None);
        }
        self.cancel(p.store, p.clock)?;
        Ok(Some(Tick::Finished(self.state.status.clone())))
    }

    fn raise_delivery(
        &mut self,
        id: &str,
        d: &DeliverSpec,
        p: &mut Ports,
    ) -> Result<Tick, EngineError> {
        let latest = self
            .state
            .nodes
            .get(&d.from)
            .and_then(|n| n.latest())
            .cloned();
        let attempt = {
            let n = self.state.nodes.get_mut(id).expect("known");
            n.attempts = n.attempts.saturating_add(1);
            n.attempts
        };
        let Some(meta) = latest else {
            self.state.nodes.get_mut(id).expect("known").status = NodeStatus::Failed;
            self.state.status = RunStatus::Failed {
                node: Some(id.to_string()),
                reason: FailReason::NothingToDeliver,
            };
            self.event(p.clock, Some(id), "failed:nothingToDeliver");
            self.save(p.store, p.clock)?;
            return Ok(Tick::Finished(self.state.status.clone()));
        };
        let req = DeliverRequest {
            request_id: format!("{}-{}-{}", self.state.run_id, id, attempt),
            run_id: self.state.run_id.clone(),
            node_id: id.to_string(),
            title: d.title.clone(),
            from_step: d.from.clone(),
            version: meta.version,
            content_hash: meta.hash.clone(),
            summary: meta.summary.clone(),
            created_ms: p.clock.now_ms(),
        };
        self.state.nodes.get_mut(id).expect("known").status = NodeStatus::WaitingDeliver;
        self.state.pending_deliver = Some(req.clone());
        self.event(p.clock, Some(id), "delivery-requested");
        self.save(p.store, p.clock)?;
        Ok(Tick::AwaitingDeliver(req))
    }

    // ------------------------------------------------------------------------------------------------------ helpers

    fn bad(&self, op: &'static str) -> EngineError {
        EngineError::InvalidState {
            op,
            status: format!("{:?}", self.state.status),
        }
    }

    fn event(&mut self, clock: &dyn Clock, node: Option<&str>, what: &str) {
        let seq = self.state.next_seq;
        self.state.next_seq = self.state.next_seq.saturating_add(1);
        self.state.events.push(RunEvent {
            seq,
            at_ms: clock.now_ms(),
            node: node.map(str::to_string),
            what: what.to_string(),
        });
        if self.state.events.len() > MAX_EVENTS {
            let drop = self.state.events.len() - MAX_EVENTS;
            self.state.events.drain(..drop);
        }
    }

    fn save(&mut self, store: &mut dyn Store, clock: &dyn Clock) -> Result<(), EngineError> {
        self.state.updated_ms = clock.now_ms();
        // compare-and-swap: the store accepts this state only on top of the revision it was made from, so a second handle on
        // the same run (another process, or a stale copy) cannot act on a decision this one already took
        let before = self.state.revision;
        self.state.revision = before.saturating_add(1);
        if let Err(e) = store.save_state(&self.state) {
            self.state.revision = before;
            return Err(e.into());
        }
        Ok(())
    }

    /// Marks a step running and saves, so a crash during the step is seen as an interrupted step on the next open.
    fn mark_running(&mut self, id: &str, p: &mut Ports) -> Result<(), EngineError> {
        let n = self.state.nodes.get_mut(id).expect("known");
        n.status = NodeStatus::Running;
        n.attempts = n.attempts.saturating_add(1);
        self.event(p.clock, Some(id), "step-started");
        self.save(p.store, p.clock)
    }

    /// The IDE was not there: the step goes back to ready and the attempt is not counted.
    fn unstart(&mut self, id: &str) {
        let n = self.state.nodes.get_mut(id).expect("known");
        n.status = NodeStatus::Ready;
        n.attempts = n.attempts.saturating_sub(1);
        self.state.events.pop();
        self.state.next_seq = self.state.next_seq.saturating_sub(1);
    }

    fn account(&mut self, id: &str, tokens: u64, ms: u64) {
        self.state.tokens_used = self.state.tokens_used.saturating_add(tokens);
        self.state.elapsed_ms = self.state.elapsed_ms.saturating_add(ms);
        let n = self.state.nodes.get_mut(id).expect("known");
        n.tokens = n.tokens.saturating_add(tokens);
        n.duration_ms = n.duration_ms.saturating_add(ms);
    }

    fn put_version(
        &mut self,
        id: &str,
        content: &[u8],
        summary: &str,
        p: &mut Ports,
    ) -> Result<(), EngineError> {
        let mut version = self.state.nodes[id]
            .versions
            .last()
            .map(|m| m.version)
            .unwrap_or(0)
            .saturating_add(1);
        // a crash between writing a file and saving the state leaves an orphan version; take the next free number
        let mut stored = false;
        for _ in 0..1000 {
            match p
                .store
                .put_deliverable(&self.state.run_id, id, version, content)
            {
                Ok(()) => {
                    stored = true;
                    break;
                }
                Err(StoreError::Exists(_)) => version = version.saturating_add(1),
                Err(e) => return Err(e.into()),
            }
        }
        if !stored || version >= COUNTER_LIMIT {
            return Err(EngineError::Inconsistent(
                "no free version number for the result of a step".into(),
            ));
        }
        let meta = DeliverableMeta {
            version,
            hash: sha256_hex(content),
            bytes: content.len().min(u32::MAX as usize) as u32,
            summary: cut(summary, MAX_SUMMARY_CHARS),
            created_ms: p.clock.now_ms(),
        };
        self.state
            .nodes
            .get_mut(id)
            .expect("known")
            .versions
            .push(meta);
        self.compact_versions(id);
        Ok(())
    }

    /// Keeps `state.json` small however long a run goes on: at most [`MAX_VERSIONS_KEPT`] versions of a step are listed (older
    /// ones stay on disk as files, nothing is deleted) and only the latest keeps its full summary. A version the pending
    /// delivery names is never dropped.
    fn compact_versions(&mut self, id: &str) {
        let pinned = self
            .state
            .pending_deliver
            .as_ref()
            .filter(|r| r.from_step == id)
            .map(|r| r.version);
        let n = self.state.nodes.get_mut(id).expect("known");
        let len = n.versions.len();
        for v in n.versions.iter_mut().take(len.saturating_sub(1)) {
            if v.summary.chars().count() > OLD_SUMMARY_CHARS {
                v.summary = cut(&v.summary, OLD_SUMMARY_CHARS);
            }
        }
        if len > MAX_VERSIONS_KEPT {
            let first_kept = len - MAX_VERSIONS_KEPT;
            let mut i = 0;
            n.versions.retain(|v| {
                i += 1;
                i > first_kept || Some(v.version) == pinned
            });
        }
    }

    fn budget_exceeded(&self) -> Option<FailReason> {
        let s = &self.state;
        if let Some(max) = s.budget.max_tokens {
            if s.tokens_used - s.baseline_tokens >= max as u64 {
                return Some(FailReason::BudgetTokens);
            }
        }
        if let Some(max) = s.budget.max_seconds {
            if s.elapsed_ms - s.baseline_elapsed_ms >= max as u64 * 1000 {
                return Some(FailReason::BudgetTime);
            }
        }
        None
    }

    fn gate_request(&self, id: &str) -> Option<GateRequest> {
        let NodeSpec::HumanGate(g) = &self.def.node(id)?.spec else {
            return None;
        };
        let graph = Graph::new(&self.def);
        let gi = graph.index(id)?;
        let mut steps = Vec::new();
        for (i, n) in self.def.nodes.iter().enumerate() {
            if graph.reach(i).contains(&gi) {
                if let Some(m) = self.state.nodes[&n.id].latest() {
                    steps.push(StepSummary {
                        node_id: n.id.clone(),
                        version: m.version,
                        hash: m.hash.clone(),
                        summary: m.summary.clone(),
                    });
                }
            }
        }
        Some(GateRequest {
            request_id: format!(
                "{}-{}-{}",
                self.state.run_id, id, self.state.nodes[id].attempts
            ),
            run_id: self.state.run_id.clone(),
            node_id: id.to_string(),
            message: g.message.clone(),
            steps,
        })
    }

    /// Ends the run as done when nothing can move and nothing failed. Returns whether the status changed.
    fn finish_if_idle(&mut self, clock: &dyn Clock) -> bool {
        if self.state.status != RunStatus::Running {
            return false;
        }
        let busy = self.state.nodes.values().any(|n| {
            matches!(
                n.status,
                NodeStatus::Ready
                    | NodeStatus::Running
                    | NodeStatus::WaitingGate
                    | NodeStatus::WaitingDeliver
            )
        });
        if busy || self.state.pending_deliver.is_some() {
            return false;
        }
        self.state.status = RunStatus::Done;
        self.event(clock, None, "done");
        true
    }

    /// Records the outcome of a step and decides what follows: a return edge (bounded), the matching forward edges, or the
    /// end of the run when nothing handles a failure.
    fn finish_node(
        &mut self,
        id: &str,
        outcome: Outcome,
        feedback: Option<String>,
        clock: &dyn Clock,
    ) {
        {
            let n = self.state.nodes.get_mut(id).expect("known");
            n.status = if outcome.is_negative() {
                NodeStatus::Failed
            } else {
                NodeStatus::Succeeded
            };
            n.last_outcome = Some(outcome);
            if !outcome.is_negative() {
                n.feedback = None;
            }
        }
        let what = format!("step-finished:{}", outcome_code(outcome));
        self.event(clock, Some(id), &what);

        if outcome.is_negative() {
            let ret = self
                .def
                .edges
                .iter()
                .find(|e| {
                    e.kind == EdgeKind::Return
                        && e.from == id
                        && self.state.returns.get(&e.id).copied().unwrap_or(0)
                            < e.max_attempts.unwrap_or(0)
                })
                .cloned();
            if let Some(e) = ret {
                self.take_return(&e, feedback.unwrap_or_default(), clock);
                return;
            }
        }
        let wanted = match outcome {
            Outcome::Success => EdgeKind::Success,
            Outcome::Failure => EdgeKind::Failure,
            Outcome::Approved => EdgeKind::Approved,
            Outcome::Rejected => EdgeKind::Rejected,
        };
        let mut followed = 0;
        let out_edges: Vec<(String, EdgeKind)> = self
            .def
            .forward_edges()
            .filter(|e| e.from == id)
            .map(|e| (e.id.clone(), e.kind))
            .collect();
        for (eid, kind) in out_edges {
            if kind == wanted || kind == EdgeKind::Always {
                self.state.edges.insert(eid, EdgeState::Arrived);
                followed += 1;
            } else {
                self.state.edges.insert(eid, EdgeState::Dead);
            }
        }
        if outcome.is_negative() && followed == 0 {
            let reason = if outcome == Outcome::Rejected {
                FailReason::Rejected
            } else {
                FailReason::Unhandled
            };
            self.state.status = RunStatus::Failed {
                node: Some(id.to_string()),
                reason,
            };
            self.event(clock, Some(id), &format!("failed:{}", reason_code(reason)));
            return;
        }
        self.settle();
    }

    /// Follows a return edge: the target and everything after it start over, and the target gets the failing output.
    fn take_return(&mut self, e: &Edge, feedback: String, clock: &dyn Clock) {
        *self.state.returns.entry(e.id.clone()).or_insert(0) += 1;
        let g = Graph::new(&self.def);
        let t = g.index(&e.to).expect("validated");
        let mut set = g.reach(t);
        set.insert(t);
        let ids = reset_set(&self.def, &mut self.state, &g, &set, false);
        self.reset_nodes(&ids);
        let tn = self.state.nodes.get_mut(&e.to).expect("known");
        tn.status = NodeStatus::Ready;
        tn.feedback = Some(Feedback {
            from: e.from.clone(),
            text: cut(&feedback, MAX_FEEDBACK_CHARS),
        });
        self.event(clock, Some(&e.to), &format!("return:{}", e.id));
    }

    /// The nodes of `set`, plus the edge states to forget: edges leaving them, and edges entering them from outside unless
    /// the target is a join (a join keeps what the branches outside the reset already delivered).
    fn reset_nodes(&mut self, ids: &[String]) {
        for id in ids {
            let n = self.state.nodes.get_mut(id).expect("known");
            n.status = NodeStatus::Idle;
            n.last_outcome = None;
            n.error = None;
            n.feedback = None;
            n.note = None;
        }
        if let Some(r) = &self.state.pending_deliver {
            if ids.contains(&r.node_id) {
                self.state.pending_deliver = None;
            }
        }
    }

    /// A join of mode `all` is ready when every branch of the fan-out it closes delivered at least one way in. (Counting
    /// edges would be wrong: a branch may have two exclusive ways to the join, a success path and a recovery path.)
    fn join_all_ready(&self, g: &Graph, join: usize) -> bool {
        let arrived_from = |src: usize| {
            g.pred[join].iter().any(|&(ei, s)| {
                s == src
                    && self.state.edges.get(&self.def.edges[ei].id) == Some(&EdgeState::Arrived)
            })
        };
        let mut closes_any = false;
        for r in self
            .regions
            .iter()
            .filter(|r| g.index(g.id(r.join)) == Some(join) && r.join == join)
        {
            closes_any = true;
            for b in &r.branches {
                let ok = if b.is_empty() {
                    arrived_from(r.node)
                } else {
                    b.iter().any(|&m| arrived_from(m))
                };
                if !ok {
                    return false;
                }
            }
        }
        if !closes_any {
            return g.pred[join].iter().all(|&(ei, _)| {
                self.state.edges.get(&self.def.edges[ei].id) == Some(&EdgeState::Arrived)
            });
        }
        true
    }

    /// Makes idle steps ready when their way in is settled, and skips the ones nothing will ever reach.
    fn settle(&mut self) {
        loop {
            let mut changed = false;
            let g = Graph::new(&self.def);
            for i in 0..g.len() {
                let id = g.id(i).to_string();
                if self.state.nodes[&id].status != NodeStatus::Idle || g.pred[i].is_empty() {
                    continue;
                }
                let total = g.pred[i].len();
                let arrived = g.pred[i]
                    .iter()
                    .filter(|(ei, _)| {
                        self.state.edges.get(&self.def.edges[*ei].id) == Some(&EdgeState::Arrived)
                    })
                    .count();
                let dead = g.pred[i]
                    .iter()
                    .filter(|(ei, _)| {
                        self.state.edges.get(&self.def.edges[*ei].id) == Some(&EdgeState::Dead)
                    })
                    .count();
                let join_mode = match &self.def.nodes[i].spec {
                    NodeSpec::Join(j) => Some(j.mode),
                    _ => None,
                };
                let (ready, skip, incomplete) = match join_mode {
                    Some(JoinMode::All) => {
                        let ready = self.join_all_ready(&g, i);
                        (
                            ready,
                            dead == total,
                            !ready && arrived > 0 && arrived + dead == total,
                        )
                    }
                    Some(JoinMode::Any) | None => (arrived > 0, dead == total, false),
                };
                if ready || incomplete {
                    let n = self.state.nodes.get_mut(&id).expect("known");
                    n.status = NodeStatus::Ready;
                    if incomplete && !ready {
                        n.error = Some("a branch did not succeed".into());
                    }
                    changed = true;
                } else if skip {
                    self.state.nodes.get_mut(&id).expect("known").status = NodeStatus::Skipped;
                    for &(ei, _) in &g.succ[i] {
                        self.state
                            .edges
                            .insert(self.def.edges[ei].id.clone(), EdgeState::Dead);
                    }
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
}

fn reset_set(
    def: &LoopDef,
    state: &mut RunState,
    g: &Graph,
    set: &BTreeSet<usize>,
    forget_returns: bool,
) -> Vec<String> {
    let ids: Vec<String> = set.iter().map(|&i| g.id(i).to_string()).collect();
    for &i in set {
        for &(ei, _) in &g.succ[i] {
            state.edges.remove(&def.edges[ei].id);
        }
        if !matches!(def.nodes[i].spec, NodeSpec::Join(_)) {
            for &(ei, _) in &g.pred[i] {
                state.edges.remove(&def.edges[ei].id);
            }
        }
    }
    if forget_returns {
        for e in def
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Return && ids.contains(&e.from))
        {
            state.returns.remove(&e.id);
        }
    }
    ids
}

fn min_opt(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

fn outcome_code(o: Outcome) -> &'static str {
    match o {
        Outcome::Success => "success",
        Outcome::Failure => "failure",
        Outcome::Approved => "approved",
        Outcome::Rejected => "rejected",
    }
}

fn reason_code(r: FailReason) -> &'static str {
    match r {
        FailReason::Unhandled => "unhandled",
        FailReason::Rejected => "rejected",
        FailReason::BudgetTokens => "budgetTokens",
        FailReason::BudgetTime => "budgetTime",
        FailReason::DeliverDeclined => "deliverDeclined",
        FailReason::NothingToDeliver => "nothingToDeliver",
    }
}

/// The file a step's result is stored as. It is kept within [`MAX_STORED_OUTPUT_CHARS`] characters per text AND within
/// [`MAX_DELIVERABLE_BYTES`] bytes in all (multibyte characters and JSON escapes count as what they are on disk), so a result
/// that was stored can always be read back. What is cut is marked with `"truncated": true`.
fn json_bytes(summary: &str, output: Option<&str>, extra: &[(&str, String)]) -> Vec<u8> {
    let render = |summary: &str, output: Option<&str>, truncated: bool| -> Vec<u8> {
        let mut m = serde_json::Map::new();
        m.insert("summary".into(), summary.into());
        if let Some(o) = output {
            m.insert("output".into(), o.into());
        }
        for (k, v) in extra {
            m.insert((*k).into(), v.clone().into());
        }
        if truncated {
            m.insert("truncated".into(), true.into());
        }
        serde_json::to_vec_pretty(&serde_json::Value::Object(m)).expect("json")
    };
    // an agent or a script can print without end; keep what a person could read and what fits a file
    let mut truncated = summary.chars().count() > MAX_STORED_OUTPUT_CHARS
        || output.is_some_and(|o| o.chars().count() > MAX_STORED_OUTPUT_CHARS);
    let mut summary: String = summary.chars().take(MAX_STORED_OUTPUT_CHARS).collect();
    let mut output: Option<String> =
        output.map(|o| o.chars().take(MAX_STORED_OUTPUT_CHARS).collect());
    for _ in 0..64 {
        let bytes = render(&summary, output.as_deref(), truncated);
        if bytes.len() <= MAX_DELIVERABLE_BYTES {
            return bytes;
        }
        truncated = true;
        // cut the longer text to the share of the budget it has, with a margin: bytes per character differ
        let shrink = |t: &mut String| {
            let keep = t.chars().count() as u128 * MAX_DELIVERABLE_BYTES as u128 * 9
                / (bytes.len() as u128 * 10);
            *t = t.chars().take(keep as usize).collect();
        };
        match output.as_mut() {
            Some(o) if o.chars().count() >= summary.chars().count() => shrink(o),
            _ => shrink(&mut summary),
        }
    }
    render("", None, true)
}

fn resolve_inputs(
    def: &LoopDef,
    given: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, EngineError> {
    for k in given.keys() {
        if !def.inputs.iter().any(|i| &i.id == k) {
            return Err(EngineError::BadInput {
                id: k.clone(),
                reason: "the loop has no such input".into(),
            });
        }
    }
    let mut out = BTreeMap::new();
    for i in &def.inputs {
        let v = given.get(&i.id).cloned().or_else(|| i.default.clone());
        match v {
            None if i.required => {
                return Err(EngineError::BadInput {
                    id: i.id.clone(),
                    reason: "required".into(),
                })
            }
            None => {
                out.insert(i.id.clone(), String::new());
            }
            Some(v) => {
                if v.contains('\0') {
                    return Err(EngineError::BadInput {
                        id: i.id.clone(),
                        reason: "holds a NUL".into(),
                    });
                }
                if v.chars().count() > i.max_chars as usize {
                    return Err(EngineError::BadInput {
                        id: i.id.clone(),
                        reason: format!("longer than {} characters", i.max_chars),
                    });
                }
                if i.required && v.trim().is_empty() {
                    return Err(EngineError::BadInput {
                        id: i.id.clone(),
                        reason: "required".into(),
                    });
                }
                out.insert(i.id.clone(), v);
            }
        }
    }
    Ok(out)
}
