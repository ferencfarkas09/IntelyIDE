//! The permission broker (providers-plan 1.6, 5.4; permission-modes spec 2). Order is fixed: hard stop -> role deny -> mode rules
//! -> saved allow -> ask. In the attended modes everything it cannot judge becomes `ask` (never a saved allow); in the unattended
//! modes (Automatic, Bypass) the verdict set is `{Allow, Deny}` (spec 2.4); a broken channel becomes `deny` (fail closed).
//! Every decision records `by`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::askable::{exec_like, file_like, lockfile_like, mentions_secret, name_like, net_like};
use super::confirm::{ConfirmKind, ConfirmOffer, LikePattern, StopGrant, UsedGrant};
use super::autoallow::{automatic_refusals, is_low_risk_read, is_private_host, net_auto_check, url_host};
use super::fsview::{self, FsView};
use super::hardstop::{analyze_argv_split, analyze_split, raw_text_stop, Analysis};
use super::intent::{mcp_candidate, Actor, PolicyRequest, ToolClass, ToolIntent, MCP_RESOURCE_TOOLS};
use super::paths::{canonical_lossy, Jail};
use super::session_allow::{exec_offer, saved_exec_allows};
use crate::mcp::{fit as mcp_fit, normalize_tool_name, McpPolicy, McpServerRules, RESOURCES_TOOL};
use crate::events::types::DecidedBy;
use crate::peer::{PeerMode, PEER_SERVER, TOOL_LIST, TOOL_SEND};
use crate::providers::PermissionMode;

wire_enums! {
    pub enum Decision {
        Allow,
        Deny,
        Ask,
    }

    /// What kind of saved allow an "Allow always in this session" answer would create.
    pub enum SessionAllowKind {
        Exec,
        Net,
        Mcp,
        Write,
        /// A run may message one other run: the scope is that run's id.
        Peer,
        /// "Allow like this for this session": the offer's `like` pattern (a command head in a folder, a folder outside the run's folders).
        Like,
    }
}

wire_types! {
    /// Reply to `policy/decide`.
    #[serde(rename_all = "camelCase")]
    pub struct PolicyDecision {
        pub decision: Decision,
        pub by: DecidedBy,
        pub reason: String,
        /// Which rule fired (`git.push`, `fs.protected`, ...), for the Inspector and for tests.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub rule: Option<String>,
        /// Set only on an Ask the user could answer with "allow always in this session".
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub session_allow: Option<SessionAllowOffer>,
        /// Set only on a `Deny` by a tier-2 hard stop (`policy::confirm`): what a person could allow through a card. The decision itself
        /// stays a refusal; only a grant in the run's context lifts the stop.
        #[serde(default)]
        #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub confirm: Option<ConfirmOffer>,
        /// Set only on an `Allow` (or, in Ask mode, the `Ask` that follows) that a standing grant for this run made possible: the gate writes each to
        /// the run log. Empty for everything else.
        #[serde(default)]
        #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Vec::is_empty"))]
        pub used_grants: Vec<UsedGrant>,
    }

    /// What an "Allow always in this session" answer would allow; the card states exactly this. Plain data: the UI
    /// composes the sentence from `kind` and `scope`.
    #[serde(rename_all = "camelCase")]
    pub struct SessionAllowOffer {
        pub kind: SessionAllowKind,
        /// exec: the argv prefix joined by one space (`git status`); net: the host; mcp: `server.tool`; write: empty; like: the pattern's
        /// head words joined by one space.
        pub scope: String,
        /// The kind `like`: the exact pattern (the card shows it; the host derives its own at the click).
        #[serde(default)]
        #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub like: Option<LikePattern>,
    }
}

/// A remembered "always allow". Never overrides a hard stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SavedAllow {
    /// An exact argv prefix of one simple command (never a shell, never `sh -c`).
    ExecPrefix { argv: Vec<String> },
    NetHost { host: String },
    McpTool { server: String, tool: String },
    /// Edits inside the run directories that touch no exec-surface, protected or outside path (`{"kind":"writeInside"}`).
    WriteInside,
    /// The run may send peer messages to this one run (`peer_send`), saved for this run only.
    PeerSend { target: String },
    /// "Allow like this for this session" on an ordinary card: a later call whose pattern this one covers (`LikePattern::covers`).
    Like { pattern: LikePattern },
}

/// What the broker knows about one agent: its role and where it may work. Held by Rust, never sent over the wire.
/// (`Debug` and `PartialEq` are written by hand below because of `fs`; the destructuring there names every field, so a new one fails to compile until it is listed.)
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyContext {
    pub mode: PermissionMode,
    pub cwd: PathBuf,
    #[serde(default)]
    pub add_dirs: Vec<PathBuf>,
    #[serde(default)]
    pub home: Option<PathBuf>,
    /// Tool names the role forbids (exact, or a trailing `*` prefix glob such as `mcp__slack__*`).
    #[serde(default)]
    pub role_deny: Vec<String>,
    /// Subagent types the role may spawn (`*` = any).
    #[serde(default)]
    pub subagents: Vec<String>,
    /// MCP servers of the IDE's own set (`strict-mcp-config`).
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub saved: Vec<SavedAllow>,
    /// The IDE's state directory (hard stop for writes, never-read for reads).
    #[serde(default)]
    pub state_dir: Option<PathBuf>,
    /// Writable-mode jail: a file-tool write outside `cwd` and `add_dirs` is a hard stop, not an Ask.
    #[serde(default)]
    pub strict_jail: bool,
    /// Scratch roots (`/tmp`, `/private/tmp`) where Automatic may keep temporary files: a plain `git show HEAD:f > /tmp/x` is how an
    /// agent compares a file with HEAD. Only Automatic uses them (Bypass has no boundary, Ask and Edit keep asking); never-read and
    /// protected paths stay refused there too.
    #[serde(default)]
    pub scratch_dirs: Vec<PathBuf>,
    /// `None` = a single-role run (the legacy path, judged exactly as before). `Some(map)` = delegation is active: the
    /// lead may start these roles and every call carrying an `actor` is judged by that role's rule ((design notes: roles-orchestration-spec) 5.2).
    #[serde(default)]
    pub delegates: Option<BTreeMap<String, DelegateRule>>,
    /// How many `Agent` calls the lead may make in this run.
    #[serde(default = "default_delegation_cap")]
    pub delegation_cap: u32,
    /// `Agent` calls admitted so far. Shared by every clone of this context and incremented inside `decide`, so parallel
    /// calls cannot exceed the cap.
    #[serde(default)]
    pub delegation_used: DelegationCounter,
    /// Saved allows of the delegates, keyed by role name. `saved` belongs to the lead (and to the legacy single-role
    /// path); an allowance granted to one role never applies to another.
    #[serde(default)]
    pub saved_by_role: BTreeMap<String, Vec<SavedAllow>>,
    /// Where the CLI may write its plan notes in Plan mode (permission-modes spec GZ-3); `None` = no carve-out.
    #[serde(default)]
    pub plan_dir: Option<PathBuf>,
    /// Per-server tool rules, keyed by server NAME, for the servers in `mcp_servers`. A server in `mcp_servers` without an entry
    /// is judged with `McpServerRules::default()` (default policy `ask`, no known tools).
    #[serde(default)]
    pub mcp_tools: BTreeMap<String, crate::mcp::McpServerRules>,
    /// Canonical paths of the code files of the run's stdio MCP servers (`McpResolved.code_paths`). A write to one of them is
    /// `fs.protected` in every mode, Bypass included (MCP spec 5.4 step 4c).
    #[serde(default)]
    pub mcp_code_paths: Vec<PathBuf>,
    /// `agents.peerMessages` as it was when the run started (the host passes the live value to every decision): rules the two peer tools.
    #[serde(default)]
    pub peer_mode: PeerMode,
    /// Ultracode is on for this run (the user switched it on in New run): the lead may call `Workflow`, in every mode. Off (the
    /// default) keeps `Workflow` with the other state-changing tools. Every tool call of a Workflow's helper agents is judged by the
    /// same rules as the lead's, hard stops first.
    #[serde(default)]
    pub ultracode: bool,
    /// Confirmable (tier 2) stops a person has lifted for this run: "once" (one tool call) and "this run".
    /// Put here by the host when a person answers a card on this computer; never read from a tool input, never persisted with the run.
    #[serde(default)]
    pub stop_grants: Vec<StopGrant>,
    /// A card can really be raised for this run right now (a local run with a window to show it): only then does a shell refusal say
    /// "use the Read tool" (otherwise the refusal text is the one without a card).
    #[serde(default)]
    pub stops_askable: bool,
    /// "Allow everything for this session": every card and every question of the run is answered yes, except the hard stops (tier 1) and a
    /// secret card that is offered "once" only. Put here by the host on a second click in the IDE's main window; cleared by Stop, the end of
    /// the session, a mode switch and the revoke on the run header. Never read from a tool input, never persisted.
    #[serde(default)]
    pub accept_all: bool,
    /// "Let this run use Chrome / the Agent terminal" (`policy::computer`): the switches, the epoch and the grants-for-the-run of the surfaces.
    /// Put here by the host only; off for every run that does not set it. `accept_all` never lifts a computer card.
    #[serde(default)]
    pub computer: super::computer::ComputerState,
    /// The file system the run's files live on: `None` = this machine. For a run on a remote server it answers from the server (see
    /// `policy::fsview`); `decide` judges every path, glob and script against it. Not part of the wire form.
    #[serde(skip)]
    pub fs: Option<Arc<dyn FsView>>,
}

impl std::fmt::Debug for PolicyContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { mode, cwd, add_dirs, home, role_deny, subagents, mcp_servers, saved, state_dir, strict_jail, scratch_dirs, delegates, delegation_cap, delegation_used, saved_by_role, plan_dir, mcp_tools, mcp_code_paths, peer_mode, ultracode, stop_grants, stops_askable, accept_all, computer, fs } = self;
        f.debug_struct("PolicyContext")
            .field("mode", mode)
            .field("cwd", cwd)
            .field("add_dirs", add_dirs)
            .field("home", home)
            .field("role_deny", role_deny)
            .field("subagents", subagents)
            .field("mcp_servers", mcp_servers)
            .field("saved", saved)
            .field("state_dir", state_dir)
            .field("strict_jail", strict_jail)
            .field("scratch_dirs", scratch_dirs)
            .field("delegates", delegates)
            .field("delegation_cap", delegation_cap)
            .field("delegation_used", delegation_used)
            .field("saved_by_role", saved_by_role)
            .field("plan_dir", plan_dir)
            .field("mcp_tools", mcp_tools)
            .field("mcp_code_paths", mcp_code_paths)
            .field("peer_mode", peer_mode)
            .field("ultracode", ultracode)
            .field("stop_grants", stop_grants)
            .field("stops_askable", stops_askable)
            .field("accept_all", accept_all)
            .field("computer", computer)
            .field("fs", &fs.as_ref().map(|_| "FsView"))
            .finish()
    }
}

impl PartialEq for PolicyContext {
    fn eq(&self, other: &Self) -> bool {
        let Self { mode, cwd, add_dirs, home, role_deny, subagents, mcp_servers, saved, state_dir, strict_jail, scratch_dirs, delegates, delegation_cap, delegation_used, saved_by_role, plan_dir, mcp_tools, mcp_code_paths, peer_mode, ultracode, stop_grants, stops_askable, accept_all, computer, fs } = self;
        let Self { mode: o_mode, cwd: o_cwd, add_dirs: o_add_dirs, home: o_home, role_deny: o_role_deny, subagents: o_subagents, mcp_servers: o_mcp_servers, saved: o_saved, state_dir: o_state_dir, strict_jail: o_strict_jail, scratch_dirs: o_scratch_dirs, delegates: o_delegates, delegation_cap: o_delegation_cap, delegation_used: o_delegation_used, saved_by_role: o_saved_by_role, plan_dir: o_plan_dir, mcp_tools: o_mcp_tools, mcp_code_paths: o_mcp_code_paths, peer_mode: o_peer_mode, ultracode: o_ultracode, stop_grants: o_stop_grants, stops_askable: o_stops_askable, accept_all: o_accept_all, computer: o_computer, fs: o_fs } = other;
        let same_fs = match (fs, o_fs) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        same_fs && mode == o_mode && cwd == o_cwd && add_dirs == o_add_dirs && home == o_home && role_deny == o_role_deny && subagents == o_subagents && mcp_servers == o_mcp_servers && saved == o_saved && state_dir == o_state_dir && strict_jail == o_strict_jail && scratch_dirs == o_scratch_dirs && delegates == o_delegates && delegation_cap == o_delegation_cap && delegation_used == o_delegation_used && saved_by_role == o_saved_by_role && plan_dir == o_plan_dir && mcp_tools == o_mcp_tools && mcp_code_paths == o_mcp_code_paths && peer_mode == o_peer_mode && ultracode == o_ultracode && stop_grants == o_stop_grants && stops_askable == o_stops_askable && accept_all == o_accept_all && computer == o_computer
    }
}

impl Eq for PolicyContext {}

pub const DEFAULT_DELEGATION_CAP: u32 = 12;

fn default_delegation_cap() -> u32 {
    DEFAULT_DELEGATION_CAP
}

/// While on, an `Agent` call that omits `run_in_background` is denied (the Agent tool's own text says agents run in the
/// background by default, and a role must run in the foreground so the lead waits for its report). OFF: the foreground is forced
/// twice, by the sidecar's `updatedInput` rewrite (`run_in_background: false`, proven against the real CLI) and by
/// `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`, which stops the CLI offering the parameter at all, so the model omits it. An explicit
/// `run_in_background: true` stays denied in every setting (`delegate.background`).
pub const STRICT_BACKGROUND: bool = false;

/// The rule the broker holds for one delegate role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegateRule {
    pub mode: PermissionMode,
    /// The role's tool allow-list (base names); `None` = inherits the lead's tools.
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    /// Extra tool names the role forbids (same syntax as `PolicyContext::role_deny`).
    #[serde(default)]
    pub role_deny: Vec<String>,
    /// The role comes from a repository file whose permission the user never set explicitly: never lifted in an unattended run
    /// (permission-modes spec GZ-24).
    #[serde(default)]
    pub capped: bool,
}

/// An atomic counter that survives `Clone` by sharing: two clones of one context count together.
#[derive(Debug, Clone, Default)]
pub struct DelegationCounter(Arc<AtomicU32>);

impl DelegationCounter {
    pub fn get(&self) -> u32 {
        self.0.load(Ordering::SeqCst)
    }

    /// Counts one call unless `cap` is reached; `false` = refused. Atomic: two parallel callers at `cap - 1` get one `true`.
    pub fn try_take(&self, cap: u32) -> bool {
        self.0.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < cap).then_some(n + 1)).is_ok()
    }
}

impl PartialEq for DelegationCounter {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl Eq for DelegationCounter {}

impl Serialize for DelegationCounter {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u32(self.get())
    }
}

impl<'de> Deserialize<'de> for DelegationCounter {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self(Arc::new(AtomicU32::new(u32::deserialize(d)?))))
    }
}

impl PolicyContext {
    pub fn new(mode: PermissionMode, cwd: impl Into<PathBuf>) -> Self {
        Self { mode, cwd: cwd.into(), add_dirs: Vec::new(), home: None, role_deny: Vec::new(), subagents: Vec::new(), mcp_servers: Vec::new(), saved: Vec::new(), state_dir: None, strict_jail: false, scratch_dirs: Vec::new(), delegates: None, delegation_cap: DEFAULT_DELEGATION_CAP, delegation_used: DelegationCounter::default(), saved_by_role: BTreeMap::new(), plan_dir: None, mcp_tools: BTreeMap::new(), mcp_code_paths: Vec::new(), peer_mode: PeerMode::Ask, ultracode: false, stop_grants: Vec::new(), stops_askable: false, accept_all: false, computer: super::computer::ComputerState::default(), fs: None }
    }

    /// Judges the run's paths against `fs` (a remote server's files) instead of this machine's.
    pub fn with_fs(mut self, fs: Arc<dyn FsView>) -> Self {
        self.fs = Some(fs);
        self
    }

    /// The files this decision looks at: the server's for a run there, else this machine's. Passed to [`fsview::with_fs`], which asks it once
    /// per path, so a long command does not read the same folders thousands of times.
    fn view(&self) -> Arc<dyn FsView> {
        self.fs.clone().unwrap_or_else(|| Arc::new(fsview::LocalFs))
    }
}

fn verdict(decision: Decision, by: DecidedBy, rule: &str, reason: impl Into<String>) -> PolicyDecision {
    PolicyDecision { decision, by, reason: reason.into(), rule: Some(rule.to_string()), session_allow: None, confirm: None, used_grants: Vec::new() }
}

fn hard_stop(rule: &str, reason: impl Into<String>) -> PolicyDecision {
    verdict(Decision::Deny, DecidedBy::HardStop, rule, reason)
}

/// A tier-2 refusal: still a hard-stop denial; `offer` says what a person could allow instead. No offer in a read-only role or plan (a
/// write is never allowed there, and an offer for it would be a card that cannot work).
fn hard_stop_offer(eff: &Eff, rule: &str, reason: impl Into<String>, offer: Option<ConfirmOffer>, read_only_ok: bool) -> PolicyDecision {
    let offer = offer.filter(|_| read_only_ok || eff.mode != PermissionMode::ReadOnly);
    PolicyDecision { confirm: offer, ..hard_stop(rule, reason) }
}

fn role_deny(rule: &str, reason: impl Into<String>) -> PolicyDecision {
    verdict(Decision::Deny, DecidedBy::RoleDeny, rule, reason)
}

fn ask(rule: &str, reason: impl Into<String>) -> PolicyDecision {
    verdict(Decision::Ask, DecidedBy::Default, rule, reason)
}

fn allow(rule: &str, reason: impl Into<String>) -> PolicyDecision {
    verdict(Decision::Allow, DecidedBy::Default, rule, reason)
}

/// The channel was down, slow or garbled: refuse.
pub fn fail_closed(reason: impl Into<String>) -> PolicyDecision {
    verdict(Decision::Deny, DecidedBy::FailClosed, "fail-closed", reason)
}

/// Judges a `policy/decide` body; a missing context or a body that does not parse is a denial.
pub fn decide_wire(ctx: Option<&PolicyContext>, body: &Value) -> PolicyDecision {
    let Some(ctx) = ctx else { return fail_closed("no policy context for this agent") };
    match serde_json::from_value::<PolicyRequest>(body.clone()) {
        // (`decide` enters the file system scope itself, on whichever thread this runs)
        Ok(req) => decide(ctx, &req),
        Err(e) => fail_closed(format!("malformed policy request: {e}")),
    }
}

/// Same for raw text off the pipe (truncated or garbled JSON is a denial too).
pub fn decide_text(ctx: Option<&PolicyContext>, body: &str) -> PolicyDecision {
    match serde_json::from_str::<Value>(body) {
        Ok(v) => decide_wire(ctx, &v),
        Err(e) => fail_closed(format!("policy request is not JSON: {e}")),
    }
}

/// The rules that apply to ONE call: the run's, tightened (or, in the unattended modes, lifted) by the role of the actor
/// ((design notes: roles-orchestration-spec) 5.2, permission-modes spec 3).
struct Eff<'a> {
    ctx: &'a PolicyContext,
    /// The mode THIS call is judged in: the run mode for the lead, `delegate_mode` for a delegate.
    mode: PermissionMode,
    role_deny: Vec<String>,
    /// The role's tool allow-list; `None` = no list.
    allowed: Option<&'a [String]>,
    /// A read-only delegate that lists a web tool explicitly may ask for it (the legacy path keeps its denial).
    allow_net_ask: bool,
    saved: &'a [SavedAllow],
    /// The actor is not a role this run knows (`?` included): every call that gets past the hard stops is denied.
    unknown_actor: Option<&'a Actor>,
    actor: Option<&'a Actor>,
    delegating: bool,
    strict_background: bool,
}

/// The more restrictive of two modes on the ladder `PermissionMode::strictness`; a tie keeps `a`.
pub fn stricter(a: PermissionMode, b: PermissionMode) -> PermissionMode {
    if b.strictness() < a.strictness() {
        b
    } else {
        a
    }
}

/// The mode a delegate's call is judged in (permission-modes spec 3). Role tool allow/deny lists and the isolation hard stop apply
/// on top, always. `capped`: the role comes from a repository file whose permission the user never set explicitly; its permission is
/// a CEILING, not a grant, so an unattended run (no cards) never lifts it.
///
/// | run \ role | readOnly | ask | edit | capped |
/// |---|---|---|---|---|
/// | Plan | readOnly | readOnly | readOnly | readOnly |
/// | Ask | readOnly | ask | ask | ask |
/// | Edit | readOnly | ask | edit | ask |
/// | Automatic | readOnly | automatic | automatic | readOnly |
/// | Bypass | readOnly | bypass | bypass | readOnly |
pub fn delegate_mode(run: PermissionMode, role: PermissionMode, capped: bool) -> PermissionMode {
    use PermissionMode::*;
    if role == ReadOnly || run == ReadOnly {
        return ReadOnly;
    }
    // A capped role is a ceiling: it is never above `ask`, whatever its recorded permission says.
    let role = if capped && role == Edit { Ask } else { role };
    match run {
        Automatic | Bypass if capped => ReadOnly,
        Automatic | Bypass if matches!(role, Ask | Edit) => run,
        _ => stricter(run, role),
    }
}

fn effective<'a>(ctx: &'a PolicyContext, intent: &'a ToolIntent, strict_background: bool) -> Eff<'a> {
    let base = Eff {
        ctx,
        mode: ctx.mode,
        role_deny: ctx.role_deny.clone(),
        allowed: None,
        allow_net_ask: false,
        saved: &ctx.saved,
        unknown_actor: None,
        actor: None,
        delegating: ctx.delegates.is_some(),
        strict_background,
    };
    // A helper that carries an actor while the run has no role map (a workflow agent of an ultracode run) is a helper, not the lead: the
    // lead's "like this" grants (pattern role = none) never cover it. Its mode and lists are the run's, as before.
    let (Some(map), Some(actor)) = (ctx.delegates.as_ref(), intent.actor.as_ref()) else {
        return Eff {
            actor: intent.actor.as_ref(),
            ..base
        };
    };
    let Some(rule) = map.get(&actor.role) else {
        // Unknown names and `?` (the sidecar could not name the agent) land here: fail closed, in every mode.
        return Eff { unknown_actor: Some(actor), actor: Some(actor), mode: PermissionMode::ReadOnly, ..base };
    };
    let mut role_deny = ctx.role_deny.clone();
    role_deny.extend(rule.role_deny.iter().cloned());
    role_deny.extend(["Agent".to_string(), "Task".to_string()]);
    let allow_net_ask = rule.allowed_tools.as_ref().is_some_and(|t| t.iter().any(|n| matches!(tool_base(n), "WebFetch" | "WebSearch")));
    Eff {
        mode: delegate_mode(ctx.mode, rule.mode, rule.capped),
        role_deny,
        allowed: rule.allowed_tools.as_deref(),
        allow_net_ask,
        saved: ctx.saved_by_role.get(&actor.role).map(Vec::as_slice).unwrap_or(&[]),
        actor: Some(actor),
        ..base
    }
}

/// What "allow always in this session" would save for this pending request, or `None` when it must not be offered.
/// Deterministic and side-effect free (it does not touch the delegation counter); the run mode and the actor's effective
/// mode must be `ask` or `edit`; the per-kind preconditions are the table of permission-modes spec 2.7. The host calls
/// the same function with the stored intent at answer time and trusts only its own result (spec 5.3).
pub fn session_allow_for(ctx: &PolicyContext, intent: &ToolIntent) -> Option<(SavedAllow, SessionAllowOffer)> {
    if !matches!(intent.class, ToolClass::Exec | ToolClass::Write | ToolClass::Net | ToolClass::Mcp) || !matches!(ctx.mode, PermissionMode::Ask | PermissionMode::Edit) {
        return None;
    }
    // the same files as the decision looked at (a run on a server: the server's), and nothing is offered on a half-seen tree
    fsview::with_fs(Some(ctx.view()), || {
        let (d, eff_mode) = judge(ctx, intent, "", "claude", STRICT_BACKGROUND);
        if d.decision != Decision::Ask || !matches!(eff_mode, PermissionMode::Ask | PermissionMode::Edit) || fsview::failed() {
            return None;
        }
        let offer = d.session_allow?;
        let saved = match offer.kind {
            SessionAllowKind::Exec => SavedAllow::ExecPrefix { argv: offer.scope.split(' ').map(str::to_string).collect() },
            SessionAllowKind::Net => SavedAllow::NetHost { host: offer.scope.clone() },
            SessionAllowKind::Mcp => {
                let (server, tool) = offer.scope.split_once('.')?;
                SavedAllow::McpTool { server: server.to_string(), tool: tool.to_string() }
            }
            SessionAllowKind::Write => SavedAllow::WriteInside,
            SessionAllowKind::Peer => SavedAllow::PeerSend { target: offer.scope.clone() },
            SessionAllowKind::Like => SavedAllow::Like { pattern: offer.like.clone()? },
        };
        Some((saved, offer))
    })
}

/// `Bash(npm test:*)` -> `Bash`.
fn tool_base(name: &str) -> &str {
    name.split('(').next().unwrap_or(name).trim()
}

pub fn decide(ctx: &PolicyContext, req: &PolicyRequest) -> PolicyDecision {
    decide_with(ctx, req, STRICT_BACKGROUND)
}

/// [`decide`] with `STRICT_BACKGROUND` spelled out (tests exercise both settings).
pub fn decide_with(ctx: &PolicyContext, req: &PolicyRequest, strict_background: bool) -> PolicyDecision {
    // every look at a file (symlinks, globs, scripts) goes to the run's own file system, on the thread that does the judging
    fsview::with_fs(Some(ctx.view()), || {
        let (d, eff_mode) = judge(ctx, &req.intent, &req.tool_id, &req.provider, strict_background);
        let d = accept_all_asks(ctx, &req.intent, &req.provider, eff_mode, d);
        let d = settle_unattended(ctx, eff_mode, d);
        let d = capped_role(ctx, req, strict_background, d);
        // A look that could not be answered (the server did not reply, a listing was cut off) is not "the file is not there": a hard stop
        // may have been hidden by it. What the rules said about a tree seen in part is not trusted; a denial stands as it is.
        if d.decision != Decision::Deny && fsview::failed() {
            return fail_closed("the files of the run could not be read completely, so this call was not judged");
        }
        d
    })
}

/// "Allow everything for this session" answers an ordinary question (an `Ask` of Ask or Accept edits mode) with yes. Never in Plan, never for
/// a read-only role (a ceiling, not a question), never for a message to another run (it has its own rule) or for leaving plan mode.
fn accept_all_asks(ctx: &PolicyContext, intent: &ToolIntent, provider: &str, eff_mode: PermissionMode, d: PolicyDecision) -> PolicyDecision {
    let rule = d.rule.clone().unwrap_or_default();
    if d.decision != Decision::Ask
        || !ctx.accept_all
        || !matches!(provider, "claude" | "mock")
        || ctx.mode == PermissionMode::ReadOnly
        || eff_mode == PermissionMode::ReadOnly
        || rule.starts_with("peer.")
        || rule == "other.exit-plan"
        || matches!(
            intent.tool.as_deref(),
            Some("EnterWorktree" | "ExitWorktree" | "RemoteTrigger")
        )
    {
        return d;
    }
    // a command that names a secret file stays a question (`curl -d @.env ...` asks in Ask mode on main and keeps asking)
    if intent.class == ToolClass::Exec {
        let raw = intent.raw_command.clone().or_else(|| intent.argv.as_ref().map(|a| a.join(" "))).unwrap_or_default();
        let jail = Jail::new(&ctx.cwd, &ctx.add_dirs, ctx.home.as_deref()).with_state_dir(ctx.state_dir.as_deref());
        if mentions_secret(&raw, &jail) {
            return d;
        }
    }
    let kind = if intent.class == ToolClass::Exec { ConfirmKind::Command } else { ConfirmKind::Tool };
    let offer = ConfirmOffer { kind, rule: rule.clone(), scope: d.reason.clone(), repo: canonical_lossy(&ctx.cwd).to_string_lossy().into_owned(), once_only: true, like: None, role: intent.actor.as_ref().map(|a| a.role.clone()) };
    let mut used = d.used_grants.clone();
    used.push(UsedGrant { offer, via: crate::events::types::StopGrantScope::All });
    PolicyDecision { decision: Decision::Allow, by: DecidedBy::Saved, reason: format!("a person allowed everything for this session ({})", d.reason), used_grants: used, session_allow: None, ..d }
}

/// The refusals a read-only ceiling gives a call.
const READ_ONLY_RULES: &[&str] = &["role.read-only", "delegate.read-only", "other.read-only"];

/// A helper agent whose role is a repository role file without a set permission (`capped`) is held read-only in an unattended run. The
/// owner's decision: a person may override that ceiling on a card, for one call, "like this" or with "Allow everything"; the role's
/// setting is never edited. The call is judged again as if the role were not capped (hard stops first, as always); only when that judgement
/// would allow it, or would itself ask, is the ceiling put to the person. Everything else keeps the read-only refusal.
fn capped_role(ctx: &PolicyContext, req: &PolicyRequest, strict_background: bool, d: PolicyDecision) -> PolicyDecision {
    let claude = matches!(req.provider.as_str(), "claude" | "mock");
    let Some(actor) = req.intent.actor.as_ref() else { return d };
    let capped = ctx.delegates.as_ref().and_then(|m| m.get(&actor.role)).is_some_and(|r| r.capped && r.mode != PermissionMode::ReadOnly);
    if !claude || !capped || !ctx.mode.is_unattended() || d.decision != Decision::Deny || d.by != DecidedBy::RoleDeny || !d.rule.as_deref().is_some_and(|r| READ_ONLY_RULES.contains(&r)) {
        return d;
    }
    let mut lifted = ctx.clone();
    if let Some(r) = lifted.delegates.as_mut().and_then(|m| m.get_mut(&actor.role)) {
        r.capped = false;
    }
    let (d2, m2) = judge(&lifted, &req.intent, &req.tool_id, &req.provider, strict_background);
    let d2 = settle_unattended(&lifted, m2, d2);
    let jail = Jail::new(&ctx.cwd, &ctx.add_dirs, ctx.home.as_deref())
        .with_state_dir(ctx.state_dir.as_deref())
        .with_mcp_code_paths(&ctx.mcp_code_paths)
        .with_scratch(&ctx.scratch_dirs)
        .with_grants(&ctx.stop_grants, &req.tool_id, ctx.stops_askable, true)
        .with_accept_all(ctx.accept_all);
    let like = role_cap_like(&req.intent, &jail, &actor.role);
    let rule = d.rule.clone().unwrap_or_default();
    let offer = ConfirmOffer {
        kind: ConfirmKind::RoleCap,
        rule: rule.clone(),
        scope: format!("{rule}: {}: {}", actor.role, req.intent.summary),
        repo: canonical_lossy(&ctx.cwd).to_string_lossy().into_owned(),
        once_only: like.is_none(),
        like,
        role: Some(actor.role.clone()),
    };
    if jail.lift(&offer) {
        let mut used = jail.take_used();
        used.extend(d2.used_grants.iter().cloned());
        return PolicyDecision { used_grants: if d2.decision == Decision::Deny { Vec::new() } else { used }, ..d2 };
    }
    if (d2.decision == Decision::Allow || d2.confirm.is_some()) && jail.askable() {
        return PolicyDecision { confirm: Some(offer), ..d };
    }
    d
}

/// The "like this" pattern of a capped role's call: the role, and what the call is (a command head in a folder, a file tool's write in a
/// run folder, a tool by name).
fn role_cap_like(intent: &ToolIntent, jail: &Jail, role: &str) -> Option<LikePattern> {
    let (head, dir) = match intent.class {
        ToolClass::Exec => {
            let a = match (&intent.raw_command, &intent.argv) {
                (Some(raw), _) => analyze_split(raw, jail),
                (None, Some(argv)) if !argv.is_empty() => analyze_argv_split(argv, jail),
                _ => return None,
            };
            if a.hard_stop.is_some() || !a.lockfile_ops.is_empty() {
                return None;
            }
            let p = exec_like(&a, jail, None)?;
            (std::iter::once("exec".to_string()).chain(p.head).collect(), p.dir)
        }
        ToolClass::Write => {
            let paths: Vec<PathBuf> = intent.paths.iter().map(|p| canonical_lossy(&jail.resolve(p))).collect();
            let root = jail.root_of(paths.first()?)?.to_path_buf();
            if !paths.iter().all(|p| p.starts_with(&root)) {
                return None;
            }
            (vec!["write".to_string()], Some(root.to_string_lossy().into_owned()))
        }
        _ => (vec![format!("{:?}", intent.class).to_ascii_lowercase(), intent.tool.clone()?], None),
    };
    Some(LikePattern { kind: "rolecap".into(), head, dir, role: Some(role.to_string()) })
}

/// The verdict of the class rules and the mode the call was judged in.
fn judge(ctx: &PolicyContext, intent: &ToolIntent, tool_id: &str, provider: &str, strict_background: bool) -> (PolicyDecision, PermissionMode) {
    // grants and offers exist for the Claude adapter only (its tools are the four file tools of the card): a raw intent that merely NAMES one of
    // them, from another adapter, gets neither
    // (the mock adapter stands in for Claude in the demo and in the end-to-end tests, and runs no real tool)
    let claude = matches!(provider, "claude" | "mock");
    let grants: &[StopGrant] = if claude { &ctx.stop_grants } else { &[] };
    let jail = Jail::new(&ctx.cwd, &ctx.add_dirs, ctx.home.as_deref()).with_state_dir(ctx.state_dir.as_deref()).with_mcp_code_paths(&ctx.mcp_code_paths).with_scratch(&ctx.scratch_dirs).with_grants(grants, tool_id, ctx.stops_askable && claude, claude).with_accept_all(ctx.accept_all && ctx.mode != PermissionMode::ReadOnly);
    let eff = effective(ctx, intent, strict_background);
    // what a shell refusal may say: the file tools it names must be usable by THIS caller (its role lists them, and an edit is not read-only)
    let tool_ok = |name: &str| denied_by_role_list(&eff, &ToolIntent::from_claude_tool(name, &serde_json::json!({ "file_path": "x" }))).is_none();
    let jail = jail.with_hints(tool_ok("Read"), eff.mode != PermissionMode::ReadOnly && tool_ok("Edit") && tool_ok("Write"));
    let d = match intent.class {
        // (the Claude CLI's own prompt: no other adapter has one, so a raw intent of another provider that names this pseudo tool is an
        // unknown tool like any other)
        ToolClass::Other if claude && intent.tool.as_deref() == Some(CLI_PROMPT_TOOL) => decide_cli_prompt(&eff, intent, tool_id),
        ToolClass::Exec => decide_exec(&eff, intent, &jail),
        ToolClass::Write => decide_write(&eff, intent, &jail),
        ToolClass::Read => decide_read(&eff, intent, &jail),
        ToolClass::Net => decide_net(&eff, intent, &jail),
        ToolClass::Mcp => decide_mcp(&eff, intent, &jail),
        ToolClass::Other => decide_other(&eff, intent, &jail),
    };
    let used = jail.take_used();
    let d = if d.decision != Decision::Deny && !used.is_empty() { PolicyDecision { used_grants: used, ..d } } else { d };
    (d, eff.mode)
}

/// The no-Ask invariant of the unattended modes (spec 2.4): a run in Automatic or Bypass never shows a card, so an `Ask` that a
/// rule still returns becomes a denial. A read-only delegate's table rows ask in an attended run; here they are the
/// `delegate.read-only` refusal. Any other `Ask` is a policy bug: it asserts in debug builds and is a fail-closed denial in release.
fn settle_unattended(ctx: &PolicyContext, eff_mode: PermissionMode, d: PolicyDecision) -> PolicyDecision {
    if d.decision != Decision::Ask || !ctx.mode.is_unattended() {
        return d;
    }
    let converted = convert_unattended_ask(eff_mode, d);
    debug_assert!(converted.rule.as_deref() == Some("delegate.read-only"), "the policy asked in an unattended mode: {converted:?}");
    converted
}

/// An `Ask` in an unattended run, as a denial (see [`settle_unattended`]).
fn convert_unattended_ask(eff_mode: PermissionMode, d: PolicyDecision) -> PolicyDecision {
    if eff_mode == PermissionMode::ReadOnly {
        return role_deny(
            "delegate.read-only",
            format!("this sub-agent is read-only and the run is unattended, so nothing can be asked ({}); give the role a write permission in Settings > Roles or switch the run to Ask", d.reason),
        );
    }
    role_deny("policy.ask-in-unattended", "internal: the policy asked in an unattended mode")
}

/// Called right after the hard stops of every class: the role layer of the order (hard stop -> role -> mode -> saved -> ask).
fn denied_by_role_list(eff: &Eff, intent: &ToolIntent) -> Option<PolicyDecision> {
    if let Some(d) = denied_by_role_list_unknown_actor(eff) {
        return Some(d);
    }
    let name = intent.tool.as_deref()?;
    if eff.role_deny.iter().any(|d| d == name || d.strip_suffix('*').is_some_and(|prefix| name.starts_with(prefix))) {
        return Some(role_deny("role.deny-list", format!("{name} is disabled for this role")));
    }
    if let Some(list) = eff.allowed {
        if !list.iter().any(|t| tool_base(t) == name) {
            let who = eff.actor.map(|a| a.role.as_str()).unwrap_or("this role");
            return Some(role_deny("role.tool-not-allowed", format!("{name} is not one of {who}'s tools")));
        }
    }
    None
}

/// An `Ask` that the user could answer with "allow always in this session" (spec 2.7).
fn ask_with_offer(rule: &str, reason: impl Into<String>, offer: Option<SessionAllowOffer>) -> PolicyDecision {
    PolicyDecision { session_allow: offer, ..ask(rule, reason) }
}

/// The role of the agent this call is judged for (absent = the lead): a "like this" pattern never reaches another role.
fn role_of<'a>(eff: &Eff<'a>) -> Option<&'a str> {
    eff.actor.map(|a| a.role.as_str())
}

/// An allow by a "like this" answer given on an ordinary Ask card (`SavedAllow::Like`): the same standing-grant record the stops of tier 2 leave,
/// so the run log shows the request/resolved pair (`grant: like`, the pattern in the offer) for these calls too.
fn saved_like_allow(
    eff: &Eff,
    kind: ConfirmKind,
    rule: &str,
    reason: &str,
    pattern: &LikePattern,
) -> PolicyDecision {
    let offer = ConfirmOffer {
        kind,
        rule: rule.to_string(),
        scope: pattern.head.join(" "),
        repo: canonical_lossy(&eff.ctx.cwd).to_string_lossy().into_owned(),
        once_only: false,
        like: Some(pattern.clone()),
        role: pattern.role.clone(),
    };
    PolicyDecision {
        used_grants: vec![UsedGrant {
            offer,
            via: crate::events::types::StopGrantScope::Like,
        }],
        ..verdict(Decision::Allow, DecidedBy::Saved, rule, reason)
    }
}

/// A refusal a person may be asked about ("ask more, block less"): lifted when a person allowed it (once for this exact scope, a "like this"
/// pattern that covers `like`, or "Allow everything"), otherwise the refusal with a card offer when a card can be raised, otherwise the
/// refusal as it was. Never in Plan or for a read-only call (no write is offered there), never for another adapter. Every hard stop of the
/// call was checked before this is reached.
fn ask_or_refuse(eff: &Eff, jail: &Jail, refusal: PolicyDecision, kind: ConfirmKind, scope: String, like: Option<LikePattern>) -> PolicyDecision {
    if eff.mode == PermissionMode::ReadOnly || !jail.grants_apply() {
        return refusal;
    }
    let rule = refusal.rule.clone().unwrap_or_default();
    let offer = ConfirmOffer { kind, rule: rule.clone(), scope, repo: canonical_lossy(&eff.ctx.cwd).to_string_lossy().into_owned(), once_only: like.is_none(), like, role: None };
    if jail.lift(&offer) {
        return verdict(Decision::Allow, DecidedBy::Saved, &rule, format!("a person allowed this: {}", refusal.reason));
    }
    if !jail.askable() {
        return refusal;
    }
    PolicyDecision { confirm: Some(offer), ..refusal }
}

/// Where a plan notes file may live: the lead's `plan_dir` (spec GZ-3), canonical. `None` for a delegate or without a plan dir.
fn plan_dir_of(eff: &Eff) -> Option<PathBuf> {
    if eff.actor.is_some() {
        return None;
    }
    eff.ctx.plan_dir.as_ref().map(|d| canonical_lossy(d))
}

const PLAN_EXEC_REASON: &str = "plan mode runs only read-only commands inside the repositories (git status/log/diff/show/branch, ls, cat, head, tail, wc, grep, rg, sed -n 1,20p, awk '{print $1}', sort, uniq, cut, find without -exec or -delete; 2>/dev/null is fine, any other redirect, variable, substitution or script is not); switch to Ask, Accept edits or Automatic to run this";
const DELEGATE_EXEC_REASON: &str = "this role is read-only: it runs only read-only commands inside the repositories (git status/log/diff/show/branch, ls, cat, head, tail, wc, grep, rg, sed -n 1,20p, awk '{print $1}', sort, uniq, cut, find without -exec or -delete; 2>/dev/null is fine, any other redirect, variable, substitution or script is not); use the Read, Grep and Glob tools, or report back so the lead hands the change to a role that can write";

/// Why a read-only run or a read-only sub-agent may not run this command (the model re-plans from the text, so it must name what works).
fn read_only_exec_reason(eff: &Eff, jail: &Jail) -> String {
    let base = if eff.actor.is_some() { DELEGATE_EXEC_REASON } else { PLAN_EXEC_REASON };
    format!("{base}. The run's folders are: {}", jail.folders_hint())
}

fn decide_exec(eff: &Eff, intent: &ToolIntent, jail: &Jail) -> PolicyDecision {
    let analysis: Option<Analysis> = match (&intent.raw_command, &intent.argv) {
        (Some(raw), _) => Some(analyze_split(raw, jail)),
        (None, Some(argv)) if !argv.is_empty() => Some(analyze_argv_split(argv, jail)),
        _ => None,
    };
    let command_text = match (&intent.raw_command, &intent.argv) {
        (Some(raw), _) => raw.clone(),
        (None, Some(argv)) => argv.join(" "),
        _ => String::new(),
    };
    // A shell command is never lifted by a grant and never carries an offer: every form that names a secret file of the project stays refused
    // (the reason tells the agent to use the Read tool, where the person is asked). Only the file tools are a question (tier 2).
    if let Some(stop) = analysis.as_ref().and_then(|a| a.hard_stop.as_ref()) {
        return hard_stop(&stop.rule, format!("{} (commit, push and stage-all are done by the human in the IDE)", stop.reason));
    }
    // Bypass has no static check for what the analyser cannot judge; the raw text is searched instead (spec 2.3.1 `exec.raw-text`). The same
    // scan runs where a standing yes could lift the command (Automatic always, Ask and Accept edits once "Allow everything" or a grant is
    // held): a command that cannot be read and whose text names a hard limit is tier 1, so no card is raised for it in Automatic and no
    // answer ("once", "everything") can lift it. Otherwise "Allow
    // everything" would be weaker than Bypass for exactly the commands nobody can read.
    let scan_text = match eff.mode {
        PermissionMode::Bypass => true,
        PermissionMode::ReadOnly => false,
        // Automatic raises a card for what it cannot read, and a card can be answered with a grant: no card for a text that names a hard limit
        PermissionMode::Automatic => jail.grants_apply(),
        // Ask and Accept edits ask about it as always (the person sees the whole command and answers once); only a standing yes or a grant
        // that is held could lift it for a call nobody looked at
        PermissionMode::Ask | PermissionMode::Edit => {
            jail.accepts_all() || (jail.grants_apply() && !eff.ctx.stop_grants.is_empty())
        }
    };
    if scan_text && analysis.as_ref().is_some_and(|a| !a.issues.is_empty()) {
        if let Some(why) = raw_text_stop(&command_text, jail) {
            return hard_stop("exec.raw-text", why);
        }
    }
    // A lockfile deleted or restored (tier 2): the only stop of the command left, every other one was checked above. A card in every mode
    // but Plan; after a yes the mode's own rules still judge the rest of the command (Automatic may have its own question about it).
    let mut asked = false;
    if let Some(a) = analysis.as_ref().filter(|a| !a.lockfile_ops.is_empty()) {
        let op = &a.lockfile_ops[0];
        let rule = if op.program.starts_with("git") { "fs.protected-arg" } else { "fs.protected" };
        let stop = hard_stop(rule, format!("{} names a lockfile ({}); the package manager writes it (commit, push and stage-all are done by the human in the IDE)", op.program, op.shown));
        let scope = format!("{rule}: {}", a.lockfile_ops.iter().map(|o| format!("{} {}", o.program, o.path.display())).collect::<Vec<_>>().join(", "));
        // (a role that may not run the command at all gets the hard stop, never a card: hard stop first, then the role; a command that names a
        // secret file is never put to a person: the shell is not asked about a file)
        if denied_by_role_list(eff, intent).is_some() || mentions_secret(&command_text, jail) {
            return stop;
        }
        let d = ask_or_refuse(
            eff,
            jail,
            stop,
            ConfirmKind::Command,
            scope.clone(),
            lockfile_like(&a.lockfile_ops, jail, role_of(eff)),
        );
        if d.decision == Decision::Deny {
            return d;
        }
        // Only a "once" grant bound to this very tool call means the person saw the WHOLE command. A "like this" pattern covers the lockfile
        // part only (`rm package-lock.json`), and "Allow everything" is a standing answer: the rest of the command is judged as if
        // no lockfile were in it (the raw-text scan above has run already).
        asked = jail.once_granted(ConfirmKind::Command, &scope);
    }
    if let Some(d) = denied_by_role_list(eff, intent) {
        return d;
    }
    let Some(a) = analysis else {
        return match eff.mode {
            PermissionMode::ReadOnly => role_deny("role.read-only", read_only_exec_reason(eff, jail)),
            PermissionMode::Ask | PermissionMode::Edit => ask("exec.unparseable", "no command to judge"),
            PermissionMode::Automatic | PermissionMode::Bypass => role_deny("exec.unparseable", "no command to run: the call has neither a command string nor an argument list"),
        };
    };
    match eff.mode {
        PermissionMode::ReadOnly => {
            if is_low_risk_read(&a, jail) {
                allow("exec.low-risk-read", "read-only command on workspace files")
            } else {
                role_deny("role.read-only", read_only_exec_reason(eff, jail))
            }
        }
        PermissionMode::Automatic => {
            let refusals = automatic_refusals(&a, jail);
            let Some(first) = refusals.first() else {
                return allow("exec.auto", "this run works without asking; the command analysed cleanly and stays inside the run's folders");
            };
            // One card for every reason Automatic has: "once" is this exact command; "like this" only where the command can be read
            // (never for a command that cannot be judged in advance, piped interpreter code or a risky script).
            let unreadable = refusals.iter().any(|r| matches!(r.rule, "exec.auto.unjudgeable" | "exec.auto.inline-code" | "exec.auto.script-risk"));
            let like = if unreadable { None } else { exec_like(&a, jail, role_of(eff)) };
            let rules: Vec<&str> = refusals.iter().map(|r| r.rule).collect();
            let scope = format!("{}: {command_text}", rules.join(","));
            // a command that names a secret file (`curl -d @.env ...`) keeps the refusal: no card, no grant lifts it
            if mentions_secret(&command_text, jail) {
                return role_deny(first.rule, first.reason.clone());
            }
            ask_or_refuse(eff, jail, role_deny(first.rule, first.reason.clone()), ConfirmKind::Command, scope, like)
        }
        PermissionMode::Bypass => allow("exec.bypass", "this run has no prompts and no folder boundary; hard stops still apply"),
        // a person just answered a card about this exact command: the mode's own question would be a second one
        PermissionMode::Ask | PermissionMode::Edit if asked => verdict(
            Decision::Allow,
            DecidedBy::Saved,
            "fs.protected",
            "a person allowed this command on a card",
        ),
        PermissionMode::Ask | PermissionMode::Edit => {
            decide_exec_attended(eff, &a, jail, &command_text)
        }
    }
}

/// Ask and Edit: the rules of the attended modes (unchanged in meaning; saved prefixes now need the whole command to be clean).
fn decide_exec_attended(eff: &Eff, a: &Analysis, jail: &Jail, command_text: &str) -> PolicyDecision {
    let scripts = if a.scripts.is_empty() { String::new() } else { format!(" [runs: {}]", a.scripts.join(" | ")) };
    if !a.issues.is_empty() {
        return ask("exec.unparseable", format!("cannot be judged statically: {}{scripts}", a.issues.join(", ")));
    }
    if !a.exec_surface_writes.is_empty() {
        // Like a Write/Edit of the same file: it runs when the human commits, so a saved prefix must not cover it.
        return ask(
            "exec.write-exec-surface",
            format!("writes {}, which executes code when you commit, push, install, lint, test or build", a.exec_surface_writes.join(", ")),
        );
    }
    // "Allow like this for this session": the same head in the same folder (a script's text is scanned for hard stops on every call)
    let like = if mentions_secret(command_text, jail) { None } else { exec_like(a, jail, role_of(eff)) };
    if let Some(p) = &like {
        if eff
            .saved
            .iter()
            .any(|s| matches!(s, SavedAllow::Like { pattern } if pattern.covers(p)))
        {
            return saved_like_allow(
                eff,
                ConfirmKind::Command,
                "exec.saved",
                "matches a command you allowed like this for the session",
                p,
            );
        }
    }
    let like_offer = like.map(|p| SessionAllowOffer { kind: SessionAllowKind::Like, scope: p.head.join(" "), like: Some(p) });
    if !a.scripts.is_empty() {
        // The script text can change after a "yes": a saved prefix never covers it; a "like this" pattern does, and the text is scanned for
        // hard stops again on every call. The card shows what it runs.
        return ask_with_offer("exec.script", format!("runs a script that contains no git write or protected path{scripts}"), like_offer);
    }
    if saved_exec_allows(eff.saved, a, jail) {
        return verdict(Decision::Allow, DecidedBy::Saved, "exec.saved", "matches a saved command prefix");
    }
    if eff.mode == PermissionMode::Edit && is_low_risk_read(a, jail) {
        return allow("exec.low-risk-read", "read-only command on workspace files");
    }
    let offer = exec_offer(a, jail).map(|prefix| SessionAllowOffer { kind: SessionAllowKind::Exec, scope: prefix.join(" "), like: None }).or(like_offer);
    ask_with_offer("exec.ask", "commands need approval unless saved", offer)
}

fn decide_write(eff: &Eff, intent: &ToolIntent, jail: &Jail) -> PolicyDecision {
    let resolved: Vec<PathBuf> = intent.paths.iter().map(|p| jail.resolve(p)).collect();
    // The CLI writes its plan notes in Plan mode with no prompt: one narrow carve-out for the lead (spec GZ-3), before the
    // protected-path test because the plan directory lives under the state directory.
    if eff.mode == PermissionMode::ReadOnly && !resolved.is_empty() {
        if let Some(dir) = plan_dir_of(eff) {
            if resolved.iter().all(|p| p.starts_with(&dir) && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"))) {
                if let Some(d) = denied_by_role_list(eff, intent) {
                    return d;
                }
                return allow("plan.file", "plan notes file of this run");
            }
        }
    }
    for p in &resolved {
        // (the file tools that write: Edit, Write, MultiEdit, NotebookEdit)
        // (a grant is consulted only for the four file tools that edit, and never in Plan mode; Codex apply_patch, ACP fs/write_text_file
        // and the rest keep the refusal that main gives)
        let asks = eff.mode != PermissionMode::ReadOnly && jail.grants_apply() && denied_by_role_list(eff, intent).is_none() && matches!(intent.tool.as_deref(), Some("Edit" | "Write" | "MultiEdit" | "NotebookEdit"));
        let refused = if asks { jail.protected_reason_ask(p) } else { jail.protected_reason(p) };
        if let Some(why) = refused {
            // (only a `.env` file is a question; the IDE state directory inside a run folder is not)
            let offer = if why == ".env*" && asks { jail.confirm_offer("fs.protected", p, true) } else { None };
            return hard_stop_offer(eff, "fs.protected", format!("{why} is never written by an agent ({})", p.display()), offer, false);
        }
    }
    // Bypass has no folder boundary whatever `strict_jail` says; every other mode keeps it.
    let strict = eff.ctx.strict_jail && eff.ctx.mode != PermissionMode::Bypass;
    let inside = |p: &PathBuf| jail.contains(p) || (eff.mode == PermissionMode::Automatic && jail.in_scratch(p));
    let file_tool = matches!(intent.tool.as_deref(), Some("Edit" | "Write" | "MultiEdit" | "NotebookEdit"));
    let outside: Vec<PathBuf> = resolved.iter().filter(|p| !inside(p)).cloned().collect();
    if strict && !outside.is_empty() {
        let stop = hard_stop("fs.outside-jail", format!("{} is outside the repositories of this run; agents write only inside them", outside[0].display()));
        // a card for the file tools of the Claude adapter (tier 2): the person chooses the folder
        if !file_tool || denied_by_role_list(eff, intent).is_some() {
            return stop;
        }
        let scope = format!("fs.outside-jail: {}", outside.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "));
        return ask_or_refuse(eff, jail, stop, ConfirmKind::Tool, scope, file_like(true, &outside, jail, role_of(eff)));
    }
    if let Some(d) = denied_by_role_list(eff, intent) {
        return d;
    }
    if eff.mode == PermissionMode::ReadOnly {
        return role_deny("role.read-only", "a read-only role cannot write; in plan mode the plan notes file is the only thing that is written");
    }
    if resolved.is_empty() {
        return match eff.mode {
            PermissionMode::Automatic | PermissionMode::Bypass => role_deny("write.no-path", "no target path to judge: the call names no file"),
            _ => ask("write.no-path", "no target path to judge"),
        };
    }
    if let Some(first) = outside.first() {
        return match eff.mode {
            PermissionMode::Automatic => {
                let refusal = role_deny("write.auto.outside", format!("{} is outside the run's folders; Automatic edits only inside them. The run's folders are: {}. Write inside one of them, or ask the user to switch to Bypass or to add the folder", first.display(), jail.folders_hint()));
                let scope = format!("write.auto.outside: {}", outside.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "));
                ask_or_refuse(eff, jail, refusal, ConfirmKind::Tool, scope, file_like(true, &outside, jail, role_of(eff)))
            }
            PermissionMode::Bypass => allow("write.bypass", "this run has no folder boundary"),
            _ => ask("write.outside", format!("{} is outside the working directories", first.display())),
        };
    }
    match eff.mode {
        PermissionMode::Automatic => return allow("write.auto", "this run works without asking inside its folders"),
        PermissionMode::Bypass => return allow("write.bypass", "this run has no prompts"),
        _ => {}
    }
    if let Some(why) = resolved.iter().find_map(|p| jail.exec_surface_reason(p)) {
        return ask("write.exec-surface", format!("{why}; it executes code when you commit, push, install, lint, test or build"));
    }
    if eff.saved.iter().any(|s| matches!(s, SavedAllow::WriteInside)) {
        return verdict(Decision::Allow, DecidedBy::Saved, "write.saved", "edits inside the run's folders are allowed for this session");
    }
    if eff.mode == PermissionMode::Edit {
        return allow("write.inside", "edit role writing inside the working directory");
    }
    ask_with_offer("write.ask", "this role asks before every write", Some(SessionAllowOffer { kind: SessionAllowKind::Write, scope: String::new(), like: None }))
}

fn decide_read(eff: &Eff, intent: &ToolIntent, jail: &Jail) -> PolicyDecision {
    let resolved: Vec<PathBuf> = intent.paths.iter().map(|p| jail.resolve(p)).collect();
    // The lead may read its own plan notes in every mode (spec GZ-3), before the never-read list (the directory is under the state dir).
    if !resolved.is_empty() {
        if let Some(dir) = plan_dir_of(eff) {
            if resolved.iter().all(|p| p.starts_with(&dir)) {
                if let Some(d) = denied_by_role_list(eff, intent) {
                    return d;
                }
                return allow("read.plan-file", "plan notes file of this run");
            }
        }
    }
    // The run may read the Claude memory notes of its own folders (`~/.claude/projects/<folder>/memory/*.md`): the user's own notes about the
    // project, which the CLI loads into every session anyway. A note is read by name; the folder itself only for a tool that lists names
    // (`Glob`, `LS`), not for `Grep`, which would go into subfolders and other kinds of file. Before the never-read list, which keeps the
    // rest of `~/.claude`, and before the folder boundary of Automatic. Reads only: a write there is a protected path, whatever this says.
    let lists_names = matches!(intent.tool.as_deref(), Some("Glob" | "LS"));
    if !resolved.is_empty() && resolved.iter().all(|p| jail.is_claude_memory_note(p) || (lists_names && jail.is_claude_memory_folder(p))) {
        if let Some(d) = denied_by_role_list(eff, intent) {
            return d;
        }
        return allow("read.memory-note", "a Claude memory note of one of this run's folders");
    }
    // (a grant is consulted only for the Read and Grep tools: Glob and LS name no content, and nothing else is a question)
    let asks = jail.grants_apply() && denied_by_role_list(eff, intent).is_none() && matches!(intent.tool.as_deref(), Some("Read" | "Grep"));
    let never = |p: &PathBuf| if asks { jail.never_read_reason_ask(p) } else { jail.never_read_reason(p) };
    if let Some((p, why)) = resolved.iter().find_map(|p| never(p).map(|w| (p, w))) {
        return hard_stop_offer(eff, "read.never-read", format!("{why}: {} is on the agent never-read list", p.display()), jail.confirm_offer("read.never-read", p, false).filter(|_| asks), true);
    }
    if let Some(d) = denied_by_role_list(eff, intent) {
        return d;
    }
    let outside_all: Vec<PathBuf> = resolved.iter().filter(|p| !(jail.contains(p) || (eff.mode == PermissionMode::Automatic && jail.in_scratch(p)))).cloned().collect();
    if let Some(outside) = outside_all.first() {
        let like = file_like(false, &outside_all, jail, role_of(eff));
        return match eff.mode {
            PermissionMode::Automatic => {
                let refusal = role_deny("read.auto.outside", format!("{} is outside the run's folders; Automatic reads only inside them. The run's folders are: {}. Search each repository separately, or ask the user to switch to Bypass or to add the folder", outside.display(), jail.folders_hint()));
                let scope = format!("read.auto.outside: {}", outside_all.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "));
                ask_or_refuse(eff, jail, refusal, ConfirmKind::Tool, scope, like)
            }
            PermissionMode::Bypass => allow("read.bypass", "this run has no folder boundary"),
            _ if eff.mode == PermissionMode::ReadOnly => ask("read.outside", format!("{} is outside the working directories. The run's folders are: {}. Search each repository separately", outside.display(), jail.folders_hint())),
            _ => {
                if like.as_ref().is_some_and(|p| eff.saved.iter().any(|s| matches!(s, SavedAllow::Like { pattern } if pattern.covers(p)))) {
                    return saved_like_allow(eff, ConfirmKind::Tool, "read.saved", "reads in this folder are allowed like this for the session", like.as_ref().expect("checked above"));
                }
                let offer = like.map(|p| SessionAllowOffer { kind: SessionAllowKind::Like, scope: p.dir.clone().unwrap_or_default(), like: Some(p) });
                ask_with_offer("read.outside", format!("{} is outside the working directories", outside.display()), offer)
            }
        };
    }
    allow("read.inside", "read inside the working directories")
}

fn decide_net(eff: &Eff, intent: &ToolIntent, jail: &Jail) -> PolicyDecision {
    if let Some(d) = denied_by_role_list(eff, intent) {
        return d;
    }
    let read_only = eff.mode == PermissionMode::ReadOnly;
    // A Plan lead may ask for the web (spec GZ-2); a read-only DELEGATE keeps its denial unless its role lists the web tool.
    if read_only && eff.actor.is_some() && !eff.allow_net_ask {
        return role_deny("role.read-only", "a read-only role has no network access");
    }
    // A read-only delegate whose role lists the web tools, in a run nobody answers (Automatic, Bypass): looking things up is the point of
    // such a role, and `ask` would only turn into a denial there. It is judged by the run's own network rule.
    if read_only && eff.actor.is_some() && eff.ctx.mode.is_unattended() {
        return if eff.ctx.mode == PermissionMode::Bypass { allow("net.bypass", "this run has no prompts") } else { decide_net_auto(intent) };
    }
    match eff.mode {
        PermissionMode::Automatic => {
            let d = decide_net_auto(intent);
            if d.decision != Decision::Deny {
                return d;
            }
            let url = intent.url.clone().unwrap_or_default();
            let rule = d.rule.clone().unwrap_or_default();
            // an exfil-shaped URL is asked about once, never "like this"
            let like = (rule != "net.auto.exfil-shape" && url_host(&url).is_some()).then(|| net_like(&url, role_of(eff)));
            return ask_or_refuse(eff, jail, d, ConfirmKind::Tool, format!("{rule}: {url}"), like);
        }
        PermissionMode::Bypass => return allow("net.bypass", "this run has no prompts"),
        _ => {}
    }
    let Some(url) = intent.url.as_deref() else { return ask("net.no-url", "no URL to judge (search)") };
    let Some(host) = url_host(url) else { return ask("net.odd-url", "not a plain http(s) URL") };
    // A long URL or one with line breaks may carry file content out: always ask, never saved.
    if url.len() > 300 || url.contains(['\n', '\r', '\0']) {
        return ask("net.exfil-shape", format!("URL to {host} is unusually long and could carry file content"));
    }
    // A saved host never applies to a read-only effective mode: the role was never meant to reach the network on its own.
    if !read_only && eff.saved.iter().any(|s| matches!(s, SavedAllow::NetHost { host: h } if h.eq_ignore_ascii_case(&host))) {
        return verdict(Decision::Allow, DecidedBy::Saved, "net.saved", format!("{host} is saved for this role"));
    }
    // Never offered for a private host, an IP literal or a bare name (spec 2.7).
    let offer = (!read_only && !is_private_host(&host)).then(|| SessionAllowOffer { kind: SessionAllowKind::Net, scope: host.clone(), like: None });
    ask_with_offer("net.ask", format!("first request to {host}"), offer)
}

/// Automatic: web search and plain http(s) fetches of public hosts; everything the Ask rules would call odd is refused.
fn decide_net_auto(intent: &ToolIntent) -> PolicyDecision {
    let Some(url) = intent.url.as_deref() else { return allow("net.auto", "web search") };
    match net_auto_check(url) {
        Ok(host) => allow("net.auto", format!("plain http(s) request to {host}")),
        Err((rule, reason)) => role_deny(rule, reason),
    }
}

/// MCP calls (mcp-management spec 5.4): the order is parse, delegate, membership, role list, argument guard, tool policy, the
/// unlisted-tool rule of Automatic, then the mode rows. Normative: that spec; this is its implementation.
fn decide_mcp(eff: &Eff, intent: &ToolIntent, jail: &Jail) -> PolicyDecision {
    let tool_name = intent.tool.as_deref().unwrap_or_default();
    let server = intent.server.as_deref().unwrap_or_default();
    if server == PEER_SERVER {
        return decide_peer(eff, intent);
    }
    // Chrome, the Agent terminal and the screen names have their own rules, BEFORE the generic MCP set, so a server called like them (one the
    // user configured, or the screen's) can never be allowed by `mcp.auto` / `mcp.bypass`.
    let tool_part = tool_name.strip_prefix("mcp__").and_then(|t| t.strip_prefix(server)).and_then(|t| t.strip_prefix("__")).unwrap_or_default();
    if super::computer::handles(server, tool_part) {
        return decide_computer_call(eff, intent, jail);
    }
    let resource_tool = MCP_RESOURCE_TOOLS.contains(&tool_name);
    if resource_tool && server.is_empty() {
        return role_deny("mcp.resource-server", format!("{tool_name} without a server: name the MCP server, nothing is judged on a wildcard"));
    }
    let tool: Option<&str> = if resource_tool {
        Some(RESOURCES_TOOL)
    } else {
        tool_name.strip_prefix("mcp__").and_then(|t| t.strip_prefix(server)).and_then(|t| t.strip_prefix("__"))
    };
    let Some(tool) = tool.filter(|t| !server.is_empty() && !t.is_empty()) else {
        return role_deny("mcp.unknown", "MCP call without a server and a tool name");
    };
    if intent.actor.is_some() {
        return role_deny("mcp.delegate", "sub-agents do not get MCP tools");
    }
    if !eff.ctx.mcp_servers.iter().any(|s| s == server) {
        return role_deny("mcp.not-in-set", format!("MCP server {server} is not in the IDE's MCP set"));
    }
    if let Some(d) = denied_by_role_list(eff, intent) {
        return d;
    }
    // 4b. The argument guard: a string that points at the IDE's own state, a secret or a protected path is a hard stop in every mode.
    if intent.args_unjudgeable {
        return hard_stop("mcp.args-unjudgeable", format!("{server}.{tool}: the arguments are too large or too deep to check"));
    }
    let candidates: Vec<&str> = intent.args.iter().filter_map(|a| mcp_candidate(a)).collect();
    if candidates.len() > MCP_MAX_ARG_CANDIDATES {
        return hard_stop("mcp.args-unjudgeable", format!("{server}.{tool}: the arguments are too large or too deep to check"));
    }
    for c in candidates {
        let p = jail.resolve(c.strip_prefix("file://").unwrap_or(c));
        if let Some(why) = jail.protected_reason(&p).or_else(|| jail.never_read_reason(&p)) {
            return hard_stop("mcp.protected-arg", format!("{server}.{tool}: an argument points at {why}"));
        }
    }
    // 5. The user's tool policy (per-tool override, else the server default).
    let default_rules = McpServerRules::default();
    let rules = eff.ctx.mcp_tools.get(server).unwrap_or(&default_rules);
    let key = if tool == RESOURCES_TOOL { tool.to_string() } else { mcp_fit(server, &normalize_tool_name(tool)) };
    let v = rules.effective(&key);
    if v.policy == McpPolicy::Deny {
        return role_deny("mcp.policy-deny", format!("{server}.{tool} is set to Deny in Settings > MCP servers"));
    }
    if eff.mode == PermissionMode::Automatic && !v.listed && rules.default_policy != McpPolicy::Allow {
        return role_deny("mcp.unlisted-tool", format!("{server}.{tool} was not in the last test of this server: run Test again in Settings > MCP servers"));
    }
    match eff.mode {
        PermissionMode::ReadOnly => {
            if v.policy == McpPolicy::Allow && v.read_only {
                allow("mcp.plan-read-only", format!("{server}.{tool} is allowed and marked read-only"))
            } else {
                role_deny("role.read-only", format!("{server}.{tool} is not a tool the user allowed and the server marked read-only; plan mode uses only those"))
            }
        }
        PermissionMode::Ask | PermissionMode::Edit => {
            if v.read_only {
                return allow("mcp.read-only", format!("{server}.{tool} is marked read-only"));
            }
            if v.policy == McpPolicy::Allow {
                return allow("mcp.policy-allow", format!("{server}.{tool} is set to Allow in Settings > MCP servers"));
            }
            if eff.saved.iter().any(|s| matches!(s, SavedAllow::McpTool { server: s, tool: t } if s == server && t == tool)) {
                return verdict(Decision::Allow, DecidedBy::Saved, "mcp.saved", format!("{server}.{tool} is saved for this session"));
            }
            ask_with_offer("mcp.ask", format!("{server}.{tool} needs approval"), Some(SessionAllowOffer { kind: SessionAllowKind::Mcp, scope: format!("{server}.{tool}"), like: None }))
        }
        PermissionMode::Automatic => allow("mcp.auto", format!("{server}.{tool}: this run works without asking")),
        PermissionMode::Bypass => allow("mcp.bypass", format!("{server}.{tool}: this run has no prompts")),
    }
}

/// The computer surfaces: the policy of `policy::computer` with this run's rules for a role, a read-only run and the exec judge of a Bash call.
fn decide_computer_call(eff: &Eff, intent: &ToolIntent, jail: &Jail) -> PolicyDecision {
    let role_gate = || -> Option<PolicyDecision> {
        if eff.mode == PermissionMode::ReadOnly {
            return Some(role_deny("role.read-only", "a read-only run (plan mode) does not use the browser or the terminal"));
        }
        denied_by_role_list(eff, intent)
    };
    // the terminal's text is judged exactly like a Bash call of this run: the same analysis, the same mode, the same hard stops
    let exec_judge = |bash: &ToolIntent| {
        let d = decide_exec(eff, bash, jail);
        // an unattended run shows no exec card: what Automatic would ask is a refusal there (as for Bash)
        if d.decision == Decision::Ask && eff.mode.is_unattended() { convert_unattended_ask(eff.mode, d) } else { d }
    };
    let d = super::computer::decide_computer(eff.ctx, jail, intent, eff.mode, &role_gate, &exec_judge);
    // an exec question of an attended run is a card of its own: let it through as asked
    d
}

/// The two tools that let a run talk to another run of the same person (docs/peer-runs.md). `peer_list` shows names, never content.
/// `peer_send` asks once per (this run, target run) pair; "Allow for this run" saves the pair. Nothing here grants anything to the
/// receiver: a peer message is a note, and the receiving run's own broker judges what it does with it. Sub-agents get neither tool.
fn decide_peer(eff: &Eff, intent: &ToolIntent) -> PolicyDecision {
    let tool_name = intent.tool.as_deref().unwrap_or_default();
    let tool = tool_name.strip_prefix("mcp__").and_then(|t| t.strip_prefix(PEER_SERVER)).and_then(|t| t.strip_prefix("__")).unwrap_or_default();
    if eff.actor.is_some() {
        return role_deny("peer.delegate", "sub-agents do not get the peer tools");
    }
    if eff.ctx.peer_mode == PeerMode::Off {
        return role_deny("peer.off", "messages between runs are switched off in Settings");
    }
    if let Some(d) = denied_by_role_list(eff, intent) {
        return d;
    }
    match tool {
        TOOL_LIST => allow("peer.list", "the list of your other runs: names and states only"),
        TOOL_SEND => {
            if eff.mode == PermissionMode::ReadOnly {
                return role_deny("role.read-only", "a read-only run does not message other runs");
            }
            if eff.ctx.peer_mode == PeerMode::Auto {
                return allow("peer.auto", "messages between runs are set to automatic in Settings");
            }
            // an unattended run shows no card: the answer "ask" is a denial there (spec 2.4)
            if matches!(eff.mode, PermissionMode::Automatic | PermissionMode::Bypass) {
                return role_deny("peer.ask-unattended", "this run works without asking, so it does not message other runs unless Settings > Agents says automatic");
            }
            // the sidecar puts the target run id, and only that, into `argv` for this tool (`argv` survives into the card's stored intent;
            // `args` does not, and the answer to the card is judged from the stored one)
            let target = intent.argv.as_ref().and_then(|a| a.first()).cloned().unwrap_or_default();
            if !target.is_empty() && eff.saved.iter().any(|s| matches!(s, SavedAllow::PeerSend { target: t } if *t == target)) {
                return verdict(Decision::Allow, DecidedBy::Saved, "peer.saved", format!("messages to run {target} are allowed for this run"));
            }
            let offer = (!target.is_empty()).then(|| SessionAllowOffer { kind: SessionAllowKind::Peer, scope: target.clone(), like: None });
            ask_with_offer("peer.ask", format!("let this run message run {target}?"), offer)
        }
        _ => role_deny("peer.unknown", "unknown peer tool"),
    }
}

/// More candidate strings than this and the call is `mcp.args-unjudgeable` (the sidecar caps at the same number).
const MCP_MAX_ARG_CANDIDATES: usize = 256;

/// The `Agent`/`Task` tool: neutralises its dangerous inputs and, when delegation is active, admits only the roles of this run.
fn decide_spawn(eff: &Eff, intent: &ToolIntent, jail: &Jail) -> PolicyDecision {
    let name = intent.tool.as_deref().unwrap_or("Agent");
    // A worktree or remote environment: never, in any run.
    if intent.isolation.as_deref().is_some_and(|i| !i.is_empty()) {
        return hard_stop("delegate.isolation", format!("{name} with isolation creates a worktree or remote environment; agents work inside the run's repositories"));
    }
    if eff.delegating {
        if let Some(d) = denied_by_role_list_unknown_actor(eff) {
            return d;
        }
        if eff.actor.is_some() {
            return role_deny("delegate.nested", "an agent cannot start other agents");
        }
    }
    if let Some(d) = denied_by_role_list(eff, intent) {
        return d;
    }
    let flags = intent.subagent_flags.as_ref();
    if flags.is_some_and(|f| f.has_model) {
        return role_deny("delegate.model", "do not set model; the role decides");
    }
    if !eff.delegating {
        return match intent.subagent_type.as_deref() {
            Some(t) if eff.ctx.subagents.iter().any(|s| s == t || s == "*") => allow("other.subagent", format!("role may spawn {t}")),
            _ => match eff.mode {
                PermissionMode::Automatic => {
                    let t = intent.subagent_type.clone().unwrap_or_default();
                    let refusal = role_deny("other.subagent", "this subagent type is not listed for this role; ask the user to switch to Bypass or list it in the role");
                    let like = (!t.is_empty()).then(|| name_like("subagent", &t, role_of(eff)));
                    ask_or_refuse(eff, jail, refusal, ConfirmKind::Tool, format!("other.subagent: {t}"), like)
                }
                PermissionMode::Bypass => allow("other.bypass", "this run has no prompts"),
                _ => ask("other.subagent", "subagent type is not listed for this role"),
            },
        };
    }
    let background = flags.and_then(|f| f.background);
    if background == Some(true) || (background.is_none() && eff.strict_background) {
        return role_deny("delegate.background", "run the agent in the foreground (run_in_background: false)");
    }
    let map = eff.ctx.delegates.as_ref();
    let valid = || map.map(|m| m.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
    match intent.subagent_type.as_deref() {
        Some(t) if map.is_some_and(|m| m.contains_key(t)) => {
            if !eff.ctx.delegation_used.try_take(eff.ctx.delegation_cap) {
                return role_deny("delegate.cap", format!("delegation limit of {} reached; do the rest yourself", eff.ctx.delegation_cap));
            }
            allow("delegate.spawn", format!("starts the {t} role"))
        }
        other => role_deny("delegate.unknown-type", format!("{} is not one of this run's roles; valid roles: {}", other.unwrap_or("(no subagent_type)"), valid())),
    }
}

fn denied_by_role_list_unknown_actor(eff: &Eff) -> Option<PolicyDecision> {
    let actor = eff.unknown_actor?;
    let valid: Vec<&str> = eff.ctx.delegates.iter().flat_map(|m| m.keys().map(String::as_str)).collect();
    if actor.role == "?" {
        // the Claude CLI sent no agent id for a call made while a sub-agent was running; the call may be the sub-agent's or the lead's
        return Some(role_deny(
            "delegate.unknown-actor",
            "the IDE could not tell which agent made this call (the Claude CLI sent no agent id while a sub-agent was running), so it refused the call to stay safe; run the same call again",
        ));
    }
    Some(role_deny("delegate.unknown-actor", format!("the caller ({}) is not one of this run's roles; valid roles: {}", actor.role, valid.join(", "))))
}

/// Tools that only touch the session's own UI and task state, or read: Automatic and Bypass run them (spec 2.2 `AUTO_KNOWN_OTHER`).
pub const AUTO_KNOWN_OTHER: [&str; 17] = [
    "TodoWrite", "AskUserQuestion", "ExitPlanMode", "TaskCreate", "TaskUpdate", "TaskStop", "TaskGet", "TaskList", "TaskOutput", "BashOutput", "KillShell", "ToolSearch", "Skill", "CronList",
    "ReadNotifications", "ReportFindings", "ShowOnboardingRolePicker",
];

/// Tools that create state outliving the session or living outside the run directories, or that publish, upload or send something
/// off the machine, where no command analysis or hard stop can see it (spec GZ-6): denied in Automatic AND Bypass. `Mcp` is the
/// generic open-ended tool; `Monitor` is here for its `ws` form (a `Monitor` with a command is judged as a command).
pub const OTHER_STATE_CHANGE: [&str; 16] = [
    "EnterWorktree", "ExitWorktree", "CronCreate", "CronDelete", "RemoteTrigger", "ScheduleWakeup", "Workflow", "Artifact", "Projects", "ClaudeDesign", "SendFeedback", "PushNotification",
    "ProposeSkills", "ProposeGoal", "Mcp", "Monitor",
];

/// The pseudo tool the sidecar's gate asks about when the Claude CLI raised its own prompt in Automatic or Bypass and the prompt's reason is
/// not one that was measured as harmless: "may a person allow this one?". The name has a colon, which no tool of the CLI or an MCP server has.
pub const CLI_PROMPT_TOOL: &str = "intely:cli-prompt";

/// The longest CLI reason kept in a card's scope.
pub const MAX_CLI_REASON: usize = 300;

/// The intent the gate (and the host, when it judges a card again) uses to ask about a CLI prompt: the reason is the only argument.
pub fn cli_prompt_intent(base: &ToolIntent, reason: &str) -> ToolIntent {
    let mut i = base.clone();
    i.class = ToolClass::Other;
    i.tool = Some(CLI_PROMPT_TOOL.to_string());
    i.args = vec![reason.trim().chars().take(MAX_CLI_REASON).collect()];
    i
}

/// A prompt of the Claude CLI that an Automatic or Bypass run cannot answer. Every other rule has judged the call already (the gate asks only
/// after a Rust allow); what is left is the CLI's own text heuristics. Tier 2 unless the reason is on the never list
/// ([`confirm::cli_reason_confirmable`](super::confirm::cli_reason_confirmable)); lifted only by a grant of this exact reason (a run-wide secret grant never covers a CLI prompt).
fn decide_cli_prompt(eff: &Eff, intent: &ToolIntent, tool_id: &str) -> PolicyDecision {
    let reason = intent.args.first().map(|r| r.trim().chars().take(MAX_CLI_REASON).collect::<String>()).unwrap_or_default();
    if !super::confirm::cli_reason_confirmable(&reason) {
        return hard_stop("cli.prompt-denied", format!("the Claude CLI raised a prompt that is never answered for the person ({reason})"));
    }
    // "Allow everything for this session" answers every CLI prompt that a card could be raised for
    if eff.ctx.accept_all && eff.ctx.mode != PermissionMode::ReadOnly {
        let offer = ConfirmOffer { kind: ConfirmKind::CliPrompt, rule: "cli.prompt-denied".into(), scope: reason.clone(), repo: canonical_lossy(&eff.ctx.cwd).to_string_lossy().into_owned(), once_only: false, like: None, role: None };
        let mut d = verdict(Decision::Allow, DecidedBy::Saved, "cli.prompt-granted", "a person allowed everything for this session");
        d.used_grants = vec![UsedGrant { offer, via: crate::events::types::StopGrantScope::All }];
        return d;
    }
    // (a CLI prompt is granted by its exact reason only; a wildcard grant never covers one)
    let covering = eff.ctx.stop_grants.iter().find(|g| g.scope != super::confirm::ALL_OF_KIND && g.covers(super::confirm::ConfirmKind::CliPrompt, &reason, tool_id));
    if let Some(g) = covering {
        let via = crate::events::types::StopGrantScope::Run;
        let mut d = verdict(Decision::Allow, DecidedBy::Saved, "cli.prompt-granted", "a person allowed this kind of Claude CLI prompt");
        // (a "once" grant was logged with its card)
        if g.tool_id.is_none() {
            let offer = ConfirmOffer { kind: super::confirm::ConfirmKind::CliPrompt, rule: "cli.prompt-denied".into(), scope: reason.clone(), repo: canonical_lossy(&eff.ctx.cwd).to_string_lossy().into_owned(), once_only: false, like: None, role: None };
            d.used_grants = vec![UsedGrant { offer, via }];
        }
        return d;
    }
    // (the canonical folder of the run)
    let offer = ConfirmOffer { kind: super::confirm::ConfirmKind::CliPrompt, rule: "cli.prompt-denied".into(), scope: reason.clone(), repo: canonical_lossy(&eff.ctx.cwd).to_string_lossy().into_owned(), once_only: false, like: None, role: None };
    hard_stop_offer(eff, "cli.prompt-denied", format!("the Claude CLI raised its own prompt ({reason}), which this run cannot answer on its own"), Some(offer), false)
}

fn decide_other(eff: &Eff, intent: &ToolIntent, jail: &Jail) -> PolicyDecision {
    use PermissionMode::*;
    let Some(name) = intent.tool.as_deref() else {
        return match eff.mode {
            Automatic | Bypass => role_deny("other.auto.unknown-tool", "tool without a name"),
            _ => ask("other.unknown", "tool without a name"),
        };
    };
    if matches!(name, "Task" | "Agent") {
        return decide_spawn(eff, intent, jail);
    }
    // another place to run is a hard stop for a workflow as it is for `Agent`, ultracode or not, in every mode
    if let Some(w) = intent.workflow_check.as_ref().filter(|w| name == "Workflow" && w.kind == "isolation") {
        return hard_stop("workflow.isolation", format!("the workflow script names \"{}\": a workflow runs its agents here, in the run's folders, never in a worktree or off this machine (avoid that word in the script, also in prompts and comments)", w.detail));
    }
    // An MCP-looking name that arrived as another class is not judged as an unknown tool (Bypass would allow it).
    if name.starts_with("mcp__") {
        return role_deny("mcp.unknown", "MCP call that was not classified as one: it is refused");
    }
    if let Some(d) = denied_by_role_list(eff, intent) {
        return d;
    }
    match name {
        // Leaving plan mode is the human's call, not the agent's; a delegate never gets to ask (spec GZ-8).
        "ExitPlanMode" if eff.actor.is_some() => role_deny("other.exit-plan-delegate", "only the lead can leave plan mode; a sub-agent reports its plan back instead"),
        "ExitPlanMode" if eff.mode == ReadOnly => ask("other.exit-plan", "a read-only run asks before leaving plan mode"),
        // The CLI would flip to plan mode while Rust stays in the run mode (spec GZ-7).
        "EnterPlanMode" => role_deny("other.enter-plan", "EnterPlanMode is disabled: switching modes is the user's choice"),
        "TodoWrite" | "ExitPlanMode" | "AskUserQuestion" => allow("other.ui-card", format!("{name} is rendered as a UI card")),
        "ToolSearch" if eff.actor.is_none() => allow("other.tool-search", "ToolSearch only loads tool definitions"),
        "TaskCreate" | "TaskUpdate" | "TaskStop" => match eff.mode {
            ReadOnly => role_deny("other.read-only", format!("{name} changes state, which a read-only role may not do")),
            Ask | Edit => ask("other.unknown", format!("unknown tool {name}")),
            Automatic => allow("other.auto", format!("{name} only touches the session's own task state")),
            Bypass => allow("other.bypass", format!("{name} only touches the session's own task state")),
        },
        n if AUTO_KNOWN_OTHER.contains(&n) => match eff.mode {
            ReadOnly | Ask | Edit => ask("other.unknown", format!("unknown tool {name}")),
            Automatic => allow("other.auto", format!("{name} only reads or touches the session's own state")),
            Bypass => allow("other.bypass", format!("{name} only reads or touches the session's own state")),
        },
        "Workflow" if eff.ctx.ultracode => decide_workflow(eff, intent),
        n if OTHER_STATE_CHANGE.contains(&n) => match eff.mode {
            ReadOnly => role_deny("other.read-only", format!("{name} changes state, which a read-only role may not do")),
            Ask | Edit => ask("other.unknown", format!("unknown tool {name}")),
            Automatic | Bypass => {
                let refusal = role_deny("other.state-change", format!("{name} creates state outside the run or sends something off this machine, which no unattended mode allows; ask the user to do it or switch to Ask"));
                // a worktree is another place to work and a remote trigger runs elsewhere: never a card (isolation)
                if matches!(name, "EnterWorktree" | "ExitWorktree" | "RemoteTrigger") {
                    refusal
                } else {
                    ask_or_refuse(eff, jail, refusal, ConfirmKind::Tool, format!("other.state-change: {name}"), Some(name_like("tool", name, role_of(eff))))
                }
            }
        },
        _ => match eff.mode {
            ReadOnly | Ask | Edit => ask("other.unknown", format!("unknown tool {name}")),
            Automatic => {
                let refusal = role_deny("other.auto.unknown-tool", format!("{name} is not a tool this version knows, so Automatic cannot judge it; ask the user to switch to Bypass or to Ask"));
                ask_or_refuse(eff, jail, refusal, ConfirmKind::Tool, format!("other.auto.unknown-tool: {name}"), Some(name_like("tool", name, role_of(eff))))
            }
            Bypass => allow("other.bypass", format!("{name}: this run has no prompts")),
        },
    }
}

/// `Workflow` in a run with ultracode on (the user chose it for this run): only an inline script that passes the text checks of
/// [`workflow_check`](super::intent::workflow_check), started by the lead. Ask shows a card for it; every other mode runs it (Plan too:
/// the helper agents are judged in the run's mode, so they cannot write). The text checks are best effort; the structural defence is that
/// every tool call of the helper agents reaches this broker with their actor, hard stops first.
fn decide_workflow(eff: &Eff, intent: &ToolIntent) -> PolicyDecision {
    // (the intent's actor, not `eff.actor`: a run of one role has no delegate rules, but a workflow's helper agent still names itself)
    if eff.actor.is_some() || intent.actor.is_some() {
        return role_deny("workflow.nested", "only the lead may start a workflow; a helper agent reports back instead");
    }
    if let Some(w) = &intent.workflow_check {
        return match w.kind.as_str() {
            "input" if w.detail == "script" => role_deny("workflow.input", "a workflow must be an inline `script` (with optional `args`); write the script into the call"),
            "input" => role_deny("workflow.input", format!("a workflow input with `{}` is refused: only an inline `script` (with optional `args`) is run, never a script file, a named or resumed workflow", w.detail)),
            "override" => role_deny("workflow.override", format!("the script sets `{}` for its agents: the run's model and effort apply to every helper; remove it", w.detail.trim_end_matches(':'))),
            _ => role_deny("workflow.evasion", format!("the script builds keys, text or code at run time (`{}`), which the IDE cannot check in advance; write keys and strings as plain literals", w.detail)),
        };
    }
    if eff.mode == PermissionMode::Ask {
        return ask("workflow.ask", "start a workflow: its helper agents work in parallel, each of their actions is checked like the lead's");
    }
    allow("workflow.ultracode", "ultracode is on for this run; every tool call of the workflow's agents is judged on its own")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forced_ask_in_an_unattended_run_is_a_denial() {
        let ask = PolicyDecision { decision: Decision::Ask, by: DecidedBy::Default, reason: "x".into(), rule: Some("some.rule".into()), session_allow: None, confirm: None, used_grants: Vec::new() };
        let d = convert_unattended_ask(PermissionMode::Automatic, ask.clone());
        assert_eq!((d.decision, d.by, d.rule.as_deref()), (Decision::Deny, DecidedBy::RoleDeny, Some("policy.ask-in-unattended")));
        let d = convert_unattended_ask(PermissionMode::ReadOnly, ask);
        assert_eq!((d.decision, d.rule.as_deref()), (Decision::Deny, Some("delegate.read-only")));
        assert!(d.reason.contains("Settings > Roles"));
    }

    #[test]
    fn stricter_keeps_the_first_on_a_tie() {
        use PermissionMode::*;
        assert_eq!(stricter(Edit, Ask), Ask);
        assert_eq!(stricter(Ask, Edit), Ask);
        assert_eq!(stricter(Automatic, Bypass), Automatic);
        assert_eq!(stricter(Bypass, ReadOnly), ReadOnly);
    }
}
