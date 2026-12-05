//! Runs of loops, driven on threads, and the logic of every command. Still no window: the app maps its commands one to one onto
//! these methods and supplies [`Deps`].
//!
//! * One driver thread per active run owns its `Engine`. Commands reach it through a channel and are applied BETWEEN ticks, so
//!   the engine is never used from two places; `cancel` also sets the run's cancel flag at once, which interrupts the step
//!   that is running (the agent run is interrupted, the script's process group is killed).
//! * `pause` takes effect after the step that is running; `resume` reopens the run with the user's CURRENT approval setting
//!   (`Engine::open` narrows, never widens); a run found "Running" after a restart is not continued by itself, a person presses
//!   Continue.
//! * One IDE process drives a run: the driver holds an advisory lock file (`runs/<id>/driver.lock`), so a second IDE process
//!   cannot Continue a run whose driver is alive elsewhere, and the registry lock is held from the open to the registration.
//! * A delivery is two phases: the app mints the gesture token from the person's click and hands it to [`LoopsService::deliver`],
//!   which checks the confirmation (plan hash, protected-branch tick) BEFORE the engine spends the token, then
//!   `authorize_deliver`, then the git effect ([`crate::deliver`]), then `complete_deliver`. A failure BEFORE anything left the
//!   repository reopens the request (a new click is needed). A push that failed or timed out may still have reached the remote,
//!   so the run stays in `delivering`: the person says whether it happened ([`LoopsService::resolve_delivery`]), helped by
//!   [`LoopsService::delivery_check`]. Nothing is retried by itself.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use intely_core::jail::Jail;
use intely_loops::store::sha256_hex;
use intely_loops::{
    valid_id, AgentRunner, CancelToken, Clock, DeliverOutcome, DeliverPermit, DeliverRequest,
    Engine, EngineError, FsStore, GateWaiter, GestureToken, InterruptedDelivery, Library,
    LibraryEntry, LibraryError, LoopDef, Ports, RunBudget, RunState, RunStatus, ScriptRunner,
    StartParams, StoreError, Tick,
};
use serde::{Deserialize, Serialize};

use crate::agent::{AgentPort, PortRunner};
use crate::deliver::{self, DeliverError, DeliverInput, DeliverPlan, DeliverResult};
use crate::fsutil::{read_capped, write_private};
use crate::inbox::{Inbox, InboxItem};
use crate::script::ProcessScripts;
use crate::trust::{ScriptTrustItem, TrustStore};

pub struct SystemClock;
impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }
}

/// Branch patterns (protected and live) of the repository with this id and path.
pub type LivePatterns = Arc<dyn Fn(&str, &Path) -> Vec<String> + Send + Sync>;

/// Everything the app provides.
pub struct Deps {
    /// `<state>/loops`.
    pub root: PathBuf,
    pub port: Arc<dyn AgentPort>,
    pub jail: Arc<Jail>,
    pub clock: Arc<dyn Clock + Send + Sync>,
    /// The login shell's environment as the IDE resolved it.
    pub login_env: Arc<dyn Fn() -> HashMap<String, String> + Send + Sync>,
    /// The directory of the git guard shim for scripts (put first on `PATH`), when the app made one.
    pub shim_dir: Option<PathBuf>,
    /// Refuse every script when `shim_dir` is `None` (the app sets it; tests that run no script may not).
    pub require_git_guard: bool,
    /// `protectedBranches` plus the repo's live branches, for the repository with this id.
    pub live_patterns: LivePatterns,
    /// Called (from any thread) with a run id when its state changed, or `""` when only the inbox changed.
    pub on_change: Arc<dyn Fn(&str) + Send + Sync>,
    /// How long a driver sleeps while it waits for a person or the IDE.
    pub idle_wait: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("{0}")]
    Engine(#[from] EngineError),
    #[error("{0}")]
    Library(#[from] LibraryError),
    #[error("{0}")]
    Store(#[from] StoreError),
    #[error("{0}")]
    Deliver(#[from] DeliverError),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("scripts need to be trusted first")]
    NeedsTrust(Vec<ScriptTrustItem>),
    #[error("{0}")]
    Invalid(String),
    #[error("the run did not answer in time; the command is queued")]
    Queued,
    /// The push failed or timed out and the remote may hold the commit: the run stays in `delivering`.
    #[error("{0}")]
    DeliveryInterrupted(String),
}

impl ServiceError {
    pub fn code(&self) -> &'static str {
        match self {
            ServiceError::Engine(_) => "loopsEngine",
            ServiceError::Library(LibraryError::Invalid(_)) => "loopInvalid",
            ServiceError::Library(LibraryError::Exists) => "loopExists",
            ServiceError::Library(_) => "loopsStorage",
            ServiceError::Store(_) => "loopsStorage",
            ServiceError::DeliveryInterrupted(_) => "deliverInterrupted",
            ServiceError::Deliver(DeliverError::PlanChanged) => "deliverPlanChanged",
            ServiceError::Deliver(DeliverError::Refused(_)) => "deliverRefused",
            ServiceError::Deliver(_) => "deliverFailed",
            ServiceError::NotFound(_) => "notFound",
            ServiceError::NeedsTrust(_) => "needsTrust",
            ServiceError::Invalid(_) => "invalid",
            ServiceError::Queued => "queued",
        }
    }
}

type Res<T> = Result<T, ServiceError>;

/// Beside the engine's own files: which repository a run works in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunMeta {
    pub repo_id: String,
    pub repo_path: PathBuf,
    pub loop_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRow {
    pub run_id: String,
    pub loop_id: String,
    pub name: String,
    pub repo_id: String,
    pub status: RunStatus,
    pub started_ms: u64,
    pub updated_ms: u64,
    pub tokens_used: u64,
    pub elapsed_ms: u64,
    /// A thread of this IDE is running the run. A run that is `running` without it was interrupted: Continue starts it again.
    pub driving: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunView {
    pub state: RunState,
    pub def: LoopDef,
    pub meta: RunMeta,
    pub driving: bool,
    pub error: Option<String>,
    pub delivery: Option<DeliverResult>,
    pub needs_you: Vec<InboxItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Library_ {
    pub loops: Vec<LibraryEntry>,
    pub broken: Vec<String>,
}

enum Control {
    Pause,
    /// Carries the user's approval setting AT THE MOMENT of the command: a resume never uses an older one.
    Resume(intely_loops::ApprovalMode),
    Cancel,
    Rerun(String),
    Authorize(GestureToken),
    Complete(DeliverPermit, DeliverOutcome),
    Resolve(InterruptedDelivery),
}

enum Reply {
    Done,
    Permit(DeliverPermit),
    Failed(String),
}

struct Msg {
    ctl: Control,
    reply: Option<Sender<Reply>>,
}

struct Handle {
    tx: Sender<Msg>,
    cancel: CancelToken,
}

type Handle2 = (Sender<Msg>, CancelToken);

pub struct LoopsService {
    deps: Arc<Deps>,
    inbox: Inbox,
    trust: Arc<TrustStore>,
    library: Library,
    runs: Arc<Mutex<HashMap<String, Handle>>>,
    errors: Arc<Mutex<HashMap<String, String>>>,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

const TEMPLATES: [(&str, &str); 3] = [
    (
        "build-and-review",
        include_str!("../../loops/tests/fixtures/build-and-review.json"),
    ),
    (
        "bugfix-with-repro",
        include_str!("../../loops/tests/fixtures/bugfix-with-repro.json"),
    ),
    (
        "docs-update",
        include_str!("../../loops/tests/fixtures/docs-update.json"),
    ),
];

impl LoopsService {
    pub fn new(deps: Deps) -> Self {
        let deps = Arc::new(deps);
        let notify = deps.on_change.clone();
        let inbox = Inbox::new(move || notify(""));
        LoopsService {
            trust: Arc::new(TrustStore::new(&deps.root)),
            library: Library::new(&deps.root),
            inbox,
            deps,
            runs: Arc::default(),
            errors: Arc::default(),
        }
    }

    pub fn inbox(&self) -> &Inbox {
        &self.inbox
    }

    pub fn trust_store(&self) -> &TrustStore {
        &self.trust
    }

    fn store(&self) -> FsStore {
        FsStore::new(&self.deps.root)
    }

    // ------------------------------------------------------------------------------------------------------ library

    /// The three built-in templates, as loop definitions.
    pub fn templates(&self) -> Vec<LoopDef> {
        TEMPLATES
            .iter()
            .filter_map(|(_, t)| serde_json::from_str(t).ok())
            .collect()
    }

    pub fn list(&self) -> Library_ {
        let (loops, broken) = self.library.list();
        Library_ { loops, broken }
    }

    pub fn load(&self, id: &str) -> Res<LoopDef> {
        Ok(self.library.load(id)?)
    }

    pub fn save(&self, def: &LoopDef, overwrite: bool) -> Res<()> {
        Ok(self.library.save(def, overwrite)?)
    }

    pub fn delete(&self, id: &str) -> Res<()> {
        Ok(self.library.delete(id)?)
    }

    /// Parses, validates and summarises a loop file; saves nothing.
    pub fn review_import(&self, text: &str) -> crate::view::ReviewView {
        crate::view::review(text)
    }

    /// Validation as the designer shows it: every issue with the steps and edges it points at, and the derived stages.
    pub fn validate(&self, def: &LoopDef) -> crate::view::ReportView {
        crate::view::view_report(def, &intely_loops::validate(def))
    }

    // ------------------------------------------------------------------------------------------------------ runs

    fn meta_path(&self, run_id: &str) -> PathBuf {
        self.deps.root.join("runs").join(run_id).join("host.json")
    }

    fn delivery_path(&self, run_id: &str) -> PathBuf {
        self.deps
            .root
            .join("runs")
            .join(run_id)
            .join("delivered.json")
    }

    fn meta(&self, run_id: &str) -> Res<RunMeta> {
        if !valid_id(run_id) {
            return Err(ServiceError::NotFound(run_id.chars().take(40).collect()));
        }
        let b = read_capped(&self.meta_path(run_id), 1 << 20)
            .map_err(|_| ServiceError::NotFound(run_id.into()))?;
        serde_json::from_slice(&b).map_err(|e| ServiceError::Invalid(format!("host.json: {e}")))
    }

    /// What the person must confirm before `def` can run in the repository at `repo`.
    pub fn needs_trust(&self, def: &LoopDef, repo: &Path) -> Vec<ScriptTrustItem> {
        self.trust.needing_trust(def, repo)
    }

    /// Records what the person confirmed in the trust dialog (only what still matches `def`).
    pub fn trust_scripts(
        &self,
        def: &LoopDef,
        repo: &Path,
        confirmed: &[(String, String)],
    ) -> Res<usize> {
        self.trust
            .trust(def, repo, confirmed)
            .map_err(|e| ServiceError::Invalid(e.to_string()))
    }

    /// Starts a run of `def` in the repository `repo_id`. Scripts that are not trusted yet refuse the start with the list the
    /// person must confirm; `confirmed` are the confirmations the person gave for exactly that list.
    pub fn start(
        &self,
        def: LoopDef,
        inputs: std::collections::BTreeMap<String, String>,
        repo_id: &str,
        repo_path: &Path,
        confirmed: &[(String, String)],
    ) -> Res<String> {
        self.deps
            .jail
            .check_op("loops_start", repo_path)
            .map_err(|e| ServiceError::Invalid(e.message))?;
        if !repo_path.is_dir() {
            return Err(ServiceError::Invalid(
                "the repository folder is not there".into(),
            ));
        }
        intely_loops::require_valid(&def)
            .map_err(|i| ServiceError::Engine(EngineError::InvalidDef(i)))?;
        if !confirmed.is_empty() {
            self.trust_scripts(&def, repo_path, confirmed)?;
        }
        let pending = self.trust.needing_trust(&def, repo_path);
        if !pending.is_empty() {
            return Err(ServiceError::NeedsTrust(pending));
        }
        let now = self.deps.clock.now_ms();
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let run_id = format!(
            "r{}",
            &sha256_hex(format!("{now}|{n}|{}|{}", def.id, std::process::id()).as_bytes())[..14]
        );
        let mut runs = self.runs.lock().expect("runs");
        let mut store = self.store();
        let engine = Engine::start(
            &mut store,
            self.deps.clock.as_ref(),
            def.clone(),
            StartParams {
                run_id: run_id.clone(),
                inputs,
                user_mode: self.deps.port.user_mode(),
                extra_budget: RunBudget::default(),
            },
        )?;
        let meta = RunMeta {
            repo_id: repo_id.into(),
            repo_path: repo_path.to_path_buf(),
            loop_id: def.id.clone(),
            name: def.name.clone(),
        };
        write_private(
            &self.meta_path(&run_id),
            &serde_json::to_vec_pretty(&meta).expect("serialises"),
        )
        .map_err(|e| ServiceError::Invalid(e.to_string()))?;
        let lock = self.lock_run(&run_id)?;
        self.spawn_driver(&mut runs, run_id.clone(), engine, meta, lock)?;
        drop(runs);
        (self.deps.on_change)(&run_id);
        Ok(run_id)
    }

    pub fn runs(&self) -> Vec<RunRow> {
        let store = self.store();
        let driving = self.runs.lock().expect("runs");
        let mut rows: Vec<RunRow> = store
            .list_runs()
            .into_iter()
            .filter_map(|id| {
                use intely_loops::Store;
                let s = store.load_state(&id).ok()?;
                let m = self.meta(&id).ok()?;
                Some(RunRow {
                    driving: driving.contains_key(&id),
                    run_id: id,
                    loop_id: s.loop_id,
                    name: m.name,
                    repo_id: m.repo_id,
                    status: s.status,
                    started_ms: s.started_ms,
                    updated_ms: s.updated_ms,
                    tokens_used: s.tokens_used,
                    elapsed_ms: s.elapsed_ms,
                })
            })
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
        rows
    }

    pub fn run(&self, run_id: &str) -> Res<RunView> {
        use intely_loops::Store;
        let store = self.store();
        let meta = self.meta(run_id)?;
        let state = store.load_state(run_id)?;
        let def = store.load_def(run_id)?;
        let delivery = read_capped(&self.delivery_path(run_id), 1 << 20)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        Ok(RunView {
            driving: self.runs.lock().expect("runs").contains_key(run_id),
            error: self.errors.lock().expect("errors").get(run_id).cloned(),
            needs_you: self
                .inbox
                .pending()
                .into_iter()
                .filter(|i| i.run_id() == run_id)
                .collect(),
            state,
            def,
            meta,
            delivery,
        })
    }

    /// The text of one stored version of a step's result.
    pub fn deliverable(&self, run_id: &str, step: &str, version: u32) -> Res<String> {
        use intely_loops::Store;
        let store = self.store();
        let state = store.load_state(run_id)?;
        let node = state
            .nodes
            .get(step)
            .ok_or_else(|| ServiceError::NotFound(step.into()))?;
        let meta = node
            .versions
            .iter()
            .find(|v| v.version == version)
            .ok_or_else(|| ServiceError::NotFound(format!("{step} v{version}")))?;
        let bytes = store.read_deliverable(run_id, step, version, &meta.hash)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The advisory lock of a run: held by the one IDE process whose driver runs it (released when that process ends).
    fn lock_run(&self, run_id: &str) -> Res<File> {
        let path = self.deps.root.join("runs").join(run_id).join("driver.lock");
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| ServiceError::Invalid(format!("cannot lock the run: {e}")))?;
        if try_lock_exclusive(&f) {
            Ok(f)
        } else {
            Err(ServiceError::Invalid(
                "this run is already being driven by another IntelyIDE window or process".into(),
            ))
        }
    }

    /// Registers the driver while the caller still holds the registry lock, so nothing can slip in between.
    fn spawn_driver(
        &self,
        runs: &mut HashMap<String, Handle>,
        run_id: String,
        engine: Engine,
        meta: RunMeta,
        lock: File,
    ) -> Res<Handle2> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let cancel = engine.cancel_token();
        let handle2 = (tx.clone(), cancel.clone());
        runs.insert(run_id.clone(), Handle { tx, cancel });
        self.errors.lock().expect("errors").remove(&run_id);
        let ctx = Driver {
            deps: self.deps.clone(),
            inbox: self.inbox.clone(),
            trust: self.trust.clone(),
            runs: self.runs.clone(),
            errors: self.errors.clone(),
            run_id: run_id.clone(),
            meta,
            lock: Some(lock),
        };
        let spawned = std::thread::Builder::new()
            .name(format!("loop-{run_id}"))
            .spawn(move || ctx.run(engine, rx));
        if spawned.is_err() {
            runs.remove(&run_id);
            return Err(ServiceError::Invalid("the run could not be started".into()));
        }
        Ok(handle2)
    }

    /// Makes sure a driver exists (opening the run with the user's CURRENT approval setting) and returns a sender to it. The
    /// registry lock is held from the lookup to the registration: two callers can never both open the run.
    fn driver(&self, run_id: &str) -> Res<(Sender<Msg>, CancelToken)> {
        let meta = self.meta(run_id)?;
        let mut runs = self.runs.lock().expect("runs");
        if let Some(h) = runs.get(run_id) {
            return Ok((h.tx.clone(), h.cancel.clone()));
        }
        let lock = self.lock_run(run_id)?;
        let mut store = self.store();
        let engine = Engine::open(
            &mut store,
            self.deps.clock.as_ref(),
            run_id,
            self.deps.port.user_mode(),
        )?;
        self.spawn_driver(&mut runs, run_id.to_string(), engine, meta, lock)
    }

    fn send(&self, run_id: &str, ctl: Control, wait: Duration) -> Res<Option<Reply>> {
        let (tx, _cancel) = self.driver(run_id)?;
        let (rtx, rrx) = mpsc::channel();
        tx.send(Msg {
            ctl,
            reply: Some(rtx),
        })
        .map_err(|_| ServiceError::Invalid("the run is not running".into()))?;
        match rrx.recv_timeout(wait) {
            Ok(Reply::Failed(m)) => Err(ServiceError::Invalid(m)),
            Ok(r) => Ok(Some(r)),
            Err(_) => Ok(None),
        }
    }

    pub fn pause(&self, run_id: &str) -> Res<()> {
        self.send(run_id, Control::Pause, Duration::from_secs(2))
            .map(|_| ())
    }

    /// Continues a paused run, or a run that was interrupted by a restart; the user's approval setting NOW applies.
    pub fn resume(&self, run_id: &str) -> Res<()> {
        let view = self.run(run_id)?;
        let need = self.trust.needing_trust(&view.def, &view.meta.repo_path);
        if !need.is_empty() {
            return Err(ServiceError::NeedsTrust(need));
        }
        let paused = self.run(run_id)?.state.status == RunStatus::Paused;
        let (tx, _) = self.driver(run_id)?;
        if paused {
            let (rtx, rrx) = mpsc::channel();
            tx.send(Msg {
                ctl: Control::Resume(self.deps.port.user_mode()),
                reply: Some(rtx),
            })
            .map_err(|_| ServiceError::Invalid("the run is not running".into()))?;
            if let Ok(Reply::Failed(m)) = rrx.recv_timeout(Duration::from_secs(2)) {
                return Err(ServiceError::Invalid(m));
            }
        }
        Ok(())
    }

    /// Cancels the run now: the step that is running is interrupted. While a delivery is under way (`delivering`) it is refused
    /// and nothing is set: the effect may already have happened, so the person first says what happened.
    pub fn cancel(&self, run_id: &str) -> Res<()> {
        if self.run(run_id)?.state.delivering.is_some() {
            return Err(ServiceError::Engine(EngineError::DeliveryInProgress));
        }
        let (tx, cancel) = self.driver(run_id)?;
        cancel.cancel();
        let (rtx, rrx) = mpsc::channel();
        tx.send(Msg {
            ctl: Control::Cancel,
            reply: Some(rtx),
        })
        .map_err(|_| ServiceError::Invalid("the run is not running".into()))?;
        if let Ok(Reply::Failed(m)) = rrx.recv_timeout(Duration::from_secs(5)) {
            // A refusal because the run already ended (the flag got there first) is fine. A refusal because a delivery began
            // in between is not: the flag must not stay set, or a later reopen would cancel the run silently.
            if self.run(run_id).is_ok_and(|v| v.state.delivering.is_some()) {
                cancel.clear();
                return Err(ServiceError::Engine(EngineError::DeliveryInProgress));
            }
            let _ = m;
        }
        self.inbox.clear_run(run_id);
        Ok(())
    }

    pub fn rerun_from(&self, run_id: &str, node: &str) -> Res<()> {
        let view = self.run(run_id)?;
        let need = self.trust.needing_trust(&view.def, &view.meta.repo_path);
        if !need.is_empty() {
            return Err(ServiceError::NeedsTrust(need));
        }
        self.send(run_id, Control::Rerun(node.into()), Duration::from_secs(3))
            .map(|_| ())
    }

    pub fn answer_gate(&self, request_id: &str, approve: bool, note: Option<String>) -> Res<()> {
        if self.inbox.answer_gate(request_id, approve, note) {
            Ok(())
        } else {
            Err(ServiceError::NotFound("no such question is waiting".into()))
        }
    }

    pub fn answer_script(&self, hash: &str, allow: bool) -> Res<()> {
        if self.inbox.answer_script(hash, allow) {
            Ok(())
        } else {
            Err(ServiceError::NotFound("no such question is waiting".into()))
        }
    }

    // ------------------------------------------------------------------------------------------------------ delivery

    /// The delivery the run waits for, as the engine holds it (the app needs it to make the person's gesture token).
    pub fn pending_deliver(&self, run_id: &str) -> Res<Option<DeliverRequest>> {
        Ok(self.run(run_id)?.state.pending_deliver)
    }

    fn deliver_input<'a>(
        &self,
        view: &'a RunView,
        req: &'a DeliverRequest,
        target: Option<&'a str>,
        patterns: &'a [String],
        sensitive: &'a [String],
    ) -> DeliverInput<'a> {
        DeliverInput {
            repo_id: &view.meta.repo_id,
            repo: &view.meta.repo_path,
            run_id: &view.state.run_id,
            title: &req.title,
            remote: "origin",
            target_branch: target,
            live_patterns: patterns,
            confirm_sensitive: sensitive,
        }
    }

    /// What the confirmation dialog shows. Changes nothing. Refused until the engine waits for the delivery (which it does only
    /// after the last human gate was approved).
    pub fn deliver_plan(
        &self,
        run_id: &str,
        target: Option<&str>,
        confirm_sensitive: &[String],
    ) -> Res<DeliverPlan> {
        let view = self.run(run_id)?;
        let req = view
            .state
            .pending_deliver
            .clone()
            .ok_or_else(|| ServiceError::Invalid("no delivery is waiting".into()))?;
        let pats = (self.deps.live_patterns)(&view.meta.repo_id, &view.meta.repo_path);
        Ok(deliver::plan(
            &self.deps.jail,
            &self.deliver_input(&view, &req, target, &pats, confirm_sensitive),
            &view.meta.loop_id,
        )?)
    }

    /// Phase 1 to 3 of a delivery. `token` is the person's click (made by the app's UI command); `plan_hash` and `confirm_protected`
    /// are what the dialog collected.
    pub fn deliver(
        &self,
        run_id: &str,
        token: GestureToken,
        target: Option<&str>,
        plan_hash: &str,
        confirm_protected: Option<&str>,
        confirm_sensitive: &[String],
    ) -> Res<DeliverResult> {
        let view = self.run(run_id)?;
        let req = view
            .state
            .pending_deliver
            .clone()
            .ok_or_else(|| ServiceError::Invalid("no delivery is waiting".into()))?;
        if view.state.delivering.is_some() {
            return Err(ServiceError::Engine(EngineError::DeliveryInProgress));
        }
        let pats = (self.deps.live_patterns)(&view.meta.repo_id, &view.meta.repo_path);
        let input = self.deliver_input(&view, &req, target, &pats, confirm_sensitive);
        // everything that can be refused is refused BEFORE the gesture is spent
        let p = deliver::plan(&self.deps.jail, &input, &view.meta.loop_id)?;
        if p.plan_hash != plan_hash {
            return Err(ServiceError::Deliver(DeliverError::PlanChanged));
        }
        intely_core::jail::check_live_push(
            p.needs_protected_confirm,
            &p.target_branch,
            confirm_protected,
            false,
        )
        .map_err(|e| ServiceError::Deliver(DeliverError::Refused(e.message)))?;
        // phase 1: the engine checks and spends the token and saves "delivering"
        let permit = match self.send(run_id, Control::Authorize(token), Duration::from_secs(10))? {
            Some(Reply::Permit(p)) => p,
            _ => {
                return Err(ServiceError::Invalid(
                    "the run did not authorise the delivery".into(),
                ))
            }
        };
        // phase 2: the effect the person confirmed
        match deliver::execute(
            &self.deps.jail,
            &input,
            &view.meta.loop_id,
            plan_hash,
            confirm_protected,
        ) {
            Ok(res) => {
                let _ = write_private(
                    &self.delivery_path(run_id),
                    &serde_json::to_vec_pretty(&res).expect("serialises"),
                );
                let reference = format!(
                    "{} ({})",
                    res.branch,
                    res.commit.chars().take(12).collect::<String>()
                );
                // phase 3: record it
                self.send(
                    run_id,
                    Control::Complete(permit, DeliverOutcome::Delivered { reference }),
                    Duration::from_secs(10),
                )?;
                Ok(res)
            }
            Err(DeliverError::PushFailed(why)) => {
                // The push failed or timed out: the remote may hold the commit. Nothing is resolved and nothing is removed;
                // the run stays in `delivering` and the person decides ("did it happen?").
                drop(permit);
                Err(ServiceError::DeliveryInterrupted(why))
            }
            Err(e) => {
                // nothing left the repository: remove what this run made and reopen the request; a new click is needed
                drop(permit);
                let _ = deliver::discard_attempt(&self.deps.jail, &view.meta.repo_path, run_id);
                let _ = self.send(
                    run_id,
                    Control::Resolve(InterruptedDelivery::NotDelivered),
                    Duration::from_secs(5),
                );
                Err(ServiceError::Deliver(e))
            }
        }
    }

    /// Read only: what the remote has on the target branch of an interrupted delivery (`git ls-remote`). Changes nothing.
    pub fn delivery_check(&self, run_id: &str) -> Res<deliver::RemoteCheck> {
        let meta = self.meta(run_id)?;
        Ok(deliver::remote_check(
            &self.deps.jail,
            &meta.repo_path,
            run_id,
        )?)
    }

    /// The person's word about a delivery that was under way when the IDE stopped.
    pub fn resolve_delivery(&self, run_id: &str, decision: InterruptedDelivery) -> Res<()> {
        let not_delivered = decision == InterruptedDelivery::NotDelivered;
        self.send(run_id, Control::Resolve(decision), Duration::from_secs(5))?;
        if not_delivered {
            // "it did not happen": remove what THIS run made (its temporary index and the local branch it recorded), so the
            // next click is not refused with "already exists"
            let meta = self.meta(run_id)?;
            let _ = deliver::discard_attempt(&self.deps.jail, &meta.repo_path, run_id);
        }
        Ok(())
    }

    /// Lets every driver thread of this process go without touching any run (a run that was running stays "running" on disk and
    /// is continued by a person's Continue, here or in another process). Their run locks are released.
    pub fn release_all(&self) {
        self.runs.lock().expect("runs").clear();
    }

    /// At shutdown: interrupts every step that is running.
    pub fn shutdown(&self) {
        for h in self.runs.lock().expect("runs").values() {
            h.cancel.cancel();
        }
    }
}

/// An exclusive advisory lock that lives as long as the open file (and ends with the process).
#[cfg(unix)]
fn try_lock_exclusive(f: &File) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: flock on a file descriptor this function's caller owns for the call.
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

#[cfg(not(unix))]
#[allow(clippy::incompatible_msrv)] // the toolchain CI builds with is far newer than the declared minimum
fn try_lock_exclusive(f: &File) -> bool {
    f.try_lock().is_ok()
}

// ---------------------------------------------------------------------------------------------------------------- driver

struct Driver {
    deps: Arc<Deps>,
    inbox: Inbox,
    trust: Arc<TrustStore>,
    runs: Arc<Mutex<HashMap<String, Handle>>>,
    errors: Arc<Mutex<HashMap<String, String>>>,
    run_id: String,
    meta: RunMeta,
    /// The run's advisory lock; released before the run leaves the registry.
    lock: Option<File>,
}

impl Driver {
    fn run(mut self, mut engine: Engine, rx: Receiver<Msg>) {
        use intely_loops::Store as _;
        let mut store = FsStore::new(&self.deps.root);
        let mut agents: Box<dyn AgentRunner> = Box::new(PortRunner::new(
            self.deps.port.clone(),
            self.meta.repo_id.clone(),
        ));
        let shim_dir = self.deps.shim_dir.clone();
        let mut scripts: Box<dyn ScriptRunner> = Box::new(ProcessScripts {
            repo: self.meta.repo_path.clone(),
            loop_id: self.meta.loop_id.clone(),
            def: store.load_def(&self.run_id).ok(),
            trust: self.trust.clone(),
            inbox: self.inbox.clone(),
            jail: self.deps.jail.clone(),
            login_env: (self.deps.login_env)(),
            shim_dir,
            require_git_guard: self.deps.require_git_guard,
            user_mode: {
                let port = self.deps.port.clone();
                Some(Arc::new(move || port.user_mode()))
            },
        });
        let mut gates: Box<dyn GateWaiter> = Box::new(self.inbox.gates());
        let clock = self.deps.clock.clone();
        loop {
            while let Ok(m) = rx.try_recv() {
                self.apply(&mut engine, &mut store, clock.as_ref(), m);
            }
            let tick = {
                let mut ports = Ports {
                    store: &mut store,
                    clock: clock.as_ref(),
                    agents: agents.as_mut(),
                    scripts: scripts.as_mut(),
                    gates: gates.as_mut(),
                };
                engine.drive(&mut ports)
            };
            (self.deps.on_change)(&self.run_id);
            let wait = match tick {
                Err(e) => {
                    self.errors
                        .lock()
                        .expect("errors")
                        .insert(self.run_id.clone(), e.to_string());
                    break;
                }
                Ok(Tick::Finished(_)) => {
                    self.inbox.clear_run(&self.run_id);
                    // leave only when nothing is queued; the check and the removal are one step under the registry lock
                    let mut runs = self.runs.lock().expect("runs");
                    match rx.try_recv() {
                        Ok(m) => {
                            drop(runs);
                            self.apply(&mut engine, &mut store, clock.as_ref(), m);
                            continue;
                        }
                        Err(_) => {
                            drop(self.lock.take());
                            runs.remove(&self.run_id);
                            (self.deps.on_change)(&self.run_id);
                            return;
                        }
                    }
                }
                Ok(Tick::WaitingForIde { .. }) => Duration::from_secs(2),
                Ok(_) => self.deps.idle_wait,
            };
            match rx.recv_timeout(wait) {
                Ok(m) => self.apply(&mut engine, &mut store, clock.as_ref(), m),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        drop(self.lock.take());
        self.runs.lock().expect("runs").remove(&self.run_id);
        (self.deps.on_change)(&self.run_id);
    }

    fn apply(
        &self,
        engine: &mut Engine,
        store: &mut FsStore,
        clock: &(dyn Clock + Send + Sync),
        m: Msg,
    ) {
        let reply = match m.ctl {
            Control::Pause => done(engine.pause(store, clock)),
            Control::Resume(mode) => done(engine.resume(store, clock, mode)),
            Control::Cancel => done(engine.cancel(store, clock)),
            Control::Rerun(node) => {
                // the user's setting NOW applies to the re-run (a stricter one narrows, a looser one changes nothing)
                let now = self.deps.port.user_mode();
                done(
                    engine
                        .narrow_user_mode(store, clock, now)
                        .and_then(|()| engine.rerun_from(store, clock, &node)),
                )
            }
            Control::Authorize(token) => match engine.authorize_deliver(store, clock, token) {
                Ok(p) => Reply::Permit(p),
                Err(e) => Reply::Failed(e.to_string()),
            },
            Control::Complete(permit, outcome) => {
                done(engine.complete_deliver(store, clock, permit, outcome))
            }
            Control::Resolve(d) => done(engine.resolve_interrupted_delivery(store, clock, d)),
        };
        if let Some(tx) = m.reply {
            let _ = tx.send(reply);
        }
        (self.deps.on_change)(&self.run_id);
    }
}

fn done(r: Result<(), EngineError>) -> Reply {
    match r {
        Ok(()) => Reply::Done,
        Err(e) => Reply::Failed(e.to_string()),
    }
}
