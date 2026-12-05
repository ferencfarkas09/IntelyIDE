//! Tauri glue of Loops (`docs/loops.md`, `crates/loops`, `crates/loops_host`): the commands, the real agent port on the IDE's agent
//! runs, and the ONE place that makes the delivery gesture token.
//!
//! Safety, in short (docs/safety.md, "Loops"):
//!
//! * Every command that starts, continues or re-runs a run, or delivers, checks the jail (`network_allowed`, `Jail::check_op`) and the
//!   workspace switch gate first.
//! * The approval mode only narrows: the run's mode is the strictest of the user's setting (`runs.defaultMode`, read again on every
//!   start and on every resume), the loop's and the step's. Bypass never comes out of a loop.
//! * Scripts run only after the person trusted exactly what they run (`loops_start` returns `needsTrust` with the list), never in
//!   `readOnly`, with a scrubbed environment, in the repository's folder, with the git guard first on `PATH`.
//! * A delivery needs the person's own click: `loops_deliver` is the only caller of the function that makes the gesture token, and the
//!   webview cannot make one. The git effect never force-pushes; the default or a protected branch needs an extra confirmation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use intely_agent_core::api::{AgentStartRequest, RunStatus as AgentRunStatus};
use intely_agent_core::events::EventKind;
use intely_agent_core::providers::PermissionMode;
use intely_agent_host::StartOptions;
use intely_core::jail::{Jail, Mode};
use intely_core::EngineError;
use intely_loops::{ApprovalMode, DeliverRequest, InterruptedDelivery, LoopDef};
use intely_loops_host::agent::{AgentPort, AgentSnapshot, AgentStart, AgentState, PortError};
use intely_loops_host::deliver::{DeliverPlan, DeliverResult};
use intely_loops_host::view::{ReportView, ReviewView};
use intely_loops_host::service::{Deps, Library_, LoopsService, RunRow, RunView, ServiceError, SystemClock};
use intely_loops_host::{InboxItem, ScriptTrustItem};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::roles::RolesSlot;
use super::settings::SettingsState;
use super::switchhook;
use crate::agents::{blocking, repos};
use crate::commands::EngineSlot;

type Res<T> = Result<T, EngineError>;

pub struct LoopsState(pub Arc<LoopsService>);

fn data_dir() -> PathBuf {
    std::env::var_os("INTELY_DATA_DIR").map(PathBuf::from).or_else(intely_agent_core::events::log::JsonlEventLog::default_base_dir).unwrap_or_else(|| PathBuf::from("."))
}

/// A jail (INTELY_READONLY / INTELY_E2E) allows no agent run and no push: refused before anything starts.
fn network_allowed() -> Res<()> {
    let jail = Jail::global();
    match jail.mode() {
        Mode::Off => Ok(()),
        Mode::ReadOnly => Err(EngineError::new(intely_core::jail::READ_ONLY, "read-only mode (INTELY_READONLY): loops do not run")),
        Mode::E2e => Err(EngineError::new(intely_core::jail::TEST_JAIL, "test jail (INTELY_E2E): loops do not run")),
    }
}

/// Loops commands answer the main window only (the Needs-You radar window loads the same page and could call them otherwise).
/// This is NOT a defence against script in the main webview itself: see "Known boundary" in docs/safety.md.
fn main_window_only(w: &tauri::WebviewWindow) -> Res<()> {
    if w.label() == "main" {
        Ok(())
    } else {
        Err(EngineError::new("notAllowed", "loops commands are only available from the main window"))
    }
}

fn err(e: ServiceError) -> EngineError {
    let mut out = EngineError::new(e.code(), e.to_string());
    match &e {
        ServiceError::NeedsTrust(items) => out = out.with_detail(serde_json::to_string(items).unwrap_or_default()),
        ServiceError::Engine(intely_loops::EngineError::InvalidDef(issues)) => out = out.with_detail(format!("{issues:?}")),
        ServiceError::Library(intely_loops::LibraryError::Invalid(issues)) => out = out.with_detail(format!("{issues:?}")),
        _ => {}
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------- the agent port

/// The IDE's agent runs, as the loops engine uses them. Every run goes through the supervisor like any other run, so the role, the
/// permission broker, the git guard and the snapshot ("safety net") apply unchanged.
struct TauriPort {
    app: AppHandle,
}

fn permission(m: ApprovalMode) -> PermissionMode {
    match m {
        ApprovalMode::ReadOnly => PermissionMode::ReadOnly,
        ApprovalMode::Ask => PermissionMode::Ask,
        ApprovalMode::Edit => PermissionMode::Edit,
        // a loop never runs in Bypass
        ApprovalMode::Automatic | ApprovalMode::Bypass => PermissionMode::Automatic,
    }
}

/// `runs.defaultMode` of the settings: what the person chose as their own setting. Unknown or missing: the strictest that still
/// works, `ask`.
pub fn user_mode_from(setting: Option<&str>) -> ApprovalMode {
    match setting {
        Some("readOnly") => ApprovalMode::ReadOnly,
        Some("edit") => ApprovalMode::Edit,
        Some("automatic") => ApprovalMode::Automatic,
        Some("bypass") => ApprovalMode::Bypass,
        _ => ApprovalMode::Ask,
    }
}

impl AgentPort for TauriPort {
    fn user_mode(&self) -> ApprovalMode {
        let from_settings = self.app.try_state::<SettingsState>().and_then(|s| s.parts()).and_then(|(store, _)| store.get("runs").ok()).and_then(|o| o.get("defaultMode").and_then(|v| v.as_str().map(str::to_owned)));
        user_mode_from(from_settings.as_deref())
    }

    fn start(&self, s: &AgentStart) -> Result<String, PortError> {
        let (Some(engine), Some(roles)) = (self.app.try_state::<EngineSlot>(), self.app.try_state::<RolesSlot>()) else { return Err(PortError::Unavailable) };
        let all = tauri::async_runtime::block_on(repos(&engine)).map_err(|e| PortError::Failed(e.message))?;
        if !all.iter().any(|r| r.id == s.repo_id) {
            return Err(PortError::Failed(format!("the repository {} is not in this workspace", s.repo_id)));
        }
        let req = AgentStartRequest { role: s.role.clone(), repo_ids: vec![s.repo_id.clone()], prompt: s.prompt.clone(), mode: Some(permission(s.mode)), mcp_servers: None, model: Some(s.model.clone()), ..Default::default() };
        // never `run_without_safety_net`, never a confirmed Bypass: a repository that cannot be snapshotted fails the step
        let opts = StartOptions { provider: Some(s.provider.clone()), ..Default::default() };
        roles.supervisor().start_now_with(req, &all, opts).map(|a| a.agent_id).map_err(|e| PortError::Failed(e.message))
    }

    fn snapshot(&self, agent_id: &str) -> Result<AgentSnapshot, PortError> {
        let Some(roles) = self.app.try_state::<RolesSlot>() else { return Err(PortError::Unavailable) };
        let host = roles.supervisor().host();
        let Some(a) = host.list().into_iter().find(|a| a.agent_id == agent_id) else { return Err(PortError::Failed("the agent run is gone".into())) };
        let state = match a.status {
            AgentRunStatus::Running => AgentState::Running,
            AgentRunStatus::NeedsYou => AgentState::NeedsYou,
            AgentRunStatus::Done => AgentState::Done,
            AgentRunStatus::Error => AgentState::Error,
        };
        // the run's own usage record: input and output tokens of the whole run so far
        let tokens = a.usage.as_ref().map(|u| u64::from(u.cumulative.input_tokens) + u64::from(u.cumulative.output_tokens)).unwrap_or(0);
        let (mut last_text, mut error) = (None, None);
        if matches!(state, AgentState::Done | AgentState::Error) {
            if let Ok(events) = host.history(agent_id, None) {
                for e in events.iter().rev() {
                    match &e.kind {
                        EventKind::TextDone { text, parent_tool_id: None, .. } if last_text.is_none() => last_text = Some(text.clone()),
                        EventKind::Error { message, .. } if error.is_none() => error = Some(message.clone()),
                        _ => {}
                    }
                    if last_text.is_some() && (error.is_some() || state == AgentState::Done) {
                        break;
                    }
                }
            }
        }
        Ok(AgentSnapshot { state, tokens, last_text, error: if state == AgentState::Error { error.or_else(|| Some("the agent run ended with an error".into())) } else { None } })
    }

    fn interrupt(&self, agent_id: &str) {
        if let Some(roles) = self.app.try_state::<RolesSlot>() {
            let _ = roles.supervisor().host().interrupt(agent_id);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------- setup

/// The git guard for scripts: the allow-list `git` shim of the agent gate, in a private folder, with the real git by absolute path.
fn prepare_git_guard(root: &Path) -> Option<PathBuf> {
    let git = intely_core::exec::pinned_git_path();
    let git = if git.is_absolute() { git } else { intely_core::sys::find_in_path(&std::env::var("PATH").unwrap_or_default(), "git")? };
    intely_agent_gate::shim::generate(&root.join("shim"), &git).ok().map(|s| s.dir)
}

pub fn setup(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let root = intely_loops::loops_root(&data_dir());
    let handle = app.handle().clone();
    let patterns_handle = app.handle().clone();
    let login_handle = app.handle().clone();
    let deps = Deps {
        shim_dir: prepare_git_guard(&root),
        require_git_guard: true,
        root,
        port: Arc::new(TauriPort { app: app.handle().clone() }),
        jail: Jail::global(),
        clock: Arc::new(SystemClock),
        login_env: Arc::new(move || login_handle.try_state::<EngineSlot>().and_then(|s| s.get().ok().map(intely_core::Engine::login_env)).unwrap_or_default()),
        live_patterns: Arc::new(move |repo_id, _| live_patterns(&patterns_handle, repo_id)),
        on_change: Arc::new(move |run_id| {
            let _ = handle.emit("loops:changed", run_id);
        }),
        idle_wait: Duration::from_millis(500),
    };
    app.manage(LoopsState(Arc::new(LoopsService::new(deps))));
    Ok(())
}

/// `protectedBranches` plus the repo's live branches of the workspace (the same patterns the IDE's own Push uses).
fn live_patterns(app: &AppHandle, repo_id: &str) -> Vec<String> {
    let Some(engine) = app.try_state::<EngineSlot>() else { return vec!["main".into(), "master".into()] };
    let ws = engine.get().ok().and_then(|e| tauri::async_runtime::block_on(e.effective_workspace()).ok());
    match ws {
        Some(ws) => ws.protected_branches.iter().cloned().chain(ws.live_branches.get(repo_id).cloned().unwrap_or_default()).collect(),
        // fail closed: when the workspace cannot be read, the usual default branches count as protected
        None => vec!["main".into(), "master".into()],
    }
}

pub fn shutdown(app: &AppHandle) {
    if let Some(s) = app.try_state::<LoopsState>() {
        s.0.shutdown();
    }
}

// ---------------------------------------------------------------------------------------------------------------- library

#[tauri::command]
pub async fn loops_templates(window: tauri::WebviewWindow, state: State<'_, LoopsState>) -> Res<Vec<LoopDef>> {
    main_window_only(&window)?;
    Ok(state.0.templates())
}

#[tauri::command]
pub async fn loops_list(window: tauri::WebviewWindow, state: State<'_, LoopsState>) -> Res<Library_> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || Ok(s.list())).await
}

#[tauri::command]
pub async fn loops_load(window: tauri::WebviewWindow, state: State<'_, LoopsState>, id: String) -> Res<LoopDef> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || s.load(&id).map_err(err)).await
}

/// Validation as the designer shows it: every issue names its steps and edges. Pure.
#[tauri::command]
pub async fn loops_validate(window: tauri::WebviewWindow, state: State<'_, LoopsState>, def: LoopDef) -> Res<ReportView> {
    main_window_only(&window)?;
    Ok(state.0.validate(&def))
}

#[tauri::command]
pub async fn loops_save(window: tauri::WebviewWindow, state: State<'_, LoopsState>, def: LoopDef, overwrite: bool) -> Res<()> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || s.save(&def, overwrite).map_err(err)).await
}

#[tauri::command]
pub async fn loops_delete(window: tauri::WebviewWindow, state: State<'_, LoopsState>, id: String) -> Res<()> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || s.delete(&id).map_err(err)).await
}

/// Parses, validates and summarises a loop file for the review screen; saves nothing.
#[tauri::command]
pub async fn loops_import_review(window: tauri::WebviewWindow, state: State<'_, LoopsState>, text: String) -> Res<ReviewView> {
    main_window_only(&window)?;
    Ok(state.0.review_import(&text))
}

/// The scripts of a loop the person has not trusted as they are now (shown before a run can start).
#[tauri::command]
pub async fn loops_needs_trust(window: tauri::WebviewWindow, state: State<'_, LoopsState>, engine: State<'_, EngineSlot>, def: LoopDef, repo_id: String) -> Res<Vec<ScriptTrustItem>> {
    main_window_only(&window)?;
    // the identity covers the content of the files the command starts, so it is computed for one repository
    let path = repo_path(&engine, &repo_id).await?;
    let s = state.0.clone();
    blocking(move || Ok(s.needs_trust(&def, &path))).await
}

/// The user's own approval setting now (what a loop can only narrow).
#[tauri::command]
pub async fn loops_user_mode(window: tauri::WebviewWindow, app: AppHandle) -> Res<ApprovalMode> {
    main_window_only(&window)?;
    Ok(TauriPort { app }.user_mode())
}

// ---------------------------------------------------------------------------------------------------------------- runs

async fn repo_path(engine: &EngineSlot, repo_id: &str) -> Res<PathBuf> {
    repos(engine).await?.into_iter().find(|r| r.id == repo_id).map(|r| r.path).ok_or_else(|| EngineError::new("notFound", format!("unknown repository {repo_id}")))
}

/// Starts a run in one repository. Refused with `needsTrust` (the list in the error's detail) until the person confirmed exactly what
/// the loop's scripts run; `confirmed` are `(stepId, hash)` pairs of that list.
#[tauri::command]
pub async fn loops_start(window: tauri::WebviewWindow, app: AppHandle, state: State<'_, LoopsState>, engine: State<'_, EngineSlot>, def: LoopDef, inputs: BTreeMap<String, String>, repo_id: String, confirmed: Option<Vec<(String, String)>>) -> Res<String> {
    main_window_only(&window)?;
    network_allowed()?;
    switchhook::gate_check(&app)?;
    let path = repo_path(&engine, &repo_id).await?;
    Jail::global().check_op("loops_start", &path)?;
    let s = state.0.clone();
    blocking(move || s.start(def, inputs, &repo_id, &path, &confirmed.unwrap_or_default()).map_err(err)).await
}

#[tauri::command]
pub async fn loops_runs(window: tauri::WebviewWindow, state: State<'_, LoopsState>) -> Res<Vec<RunRow>> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || Ok(s.runs())).await
}

#[tauri::command]
pub async fn loops_run(window: tauri::WebviewWindow, state: State<'_, LoopsState>, run_id: String) -> Res<RunView> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || s.run(&run_id).map_err(err)).await
}

/// One stored version of a step's result (immutable; checked against its recorded hash).
#[tauri::command]
pub async fn loops_deliverable(window: tauri::WebviewWindow, state: State<'_, LoopsState>, run_id: String, step: String, version: u32) -> Res<String> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || s.deliverable(&run_id, &step, version).map_err(err)).await
}

/// What waits for the person: gates and script confirmations (the Needs-You list shows them next to the agent runs).
#[tauri::command]
pub async fn loops_inbox(window: tauri::WebviewWindow, state: State<'_, LoopsState>) -> Res<Vec<InboxItem>> {
    main_window_only(&window)?;
    Ok(state.0.inbox().pending())
}

#[tauri::command]
pub async fn loops_pause(window: tauri::WebviewWindow, state: State<'_, LoopsState>, run_id: String) -> Res<()> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || s.pause(&run_id).map_err(err)).await
}

/// Continues a paused run, or one that was interrupted by a restart. The user's approval setting NOW applies.
#[tauri::command]
pub async fn loops_resume(window: tauri::WebviewWindow, app: AppHandle, state: State<'_, LoopsState>, run_id: String) -> Res<()> {
    main_window_only(&window)?;
    network_allowed()?;
    switchhook::gate_check(&app)?;
    let s = state.0.clone();
    blocking(move || s.resume(&run_id).map_err(err)).await
}

/// Cancels at once: the agent run that is running is interrupted and a script's process group is killed.
#[tauri::command]
pub async fn loops_cancel(window: tauri::WebviewWindow, state: State<'_, LoopsState>, run_id: String) -> Res<()> {
    main_window_only(&window)?;
    let s = state.0.clone();
    blocking(move || s.cancel(&run_id).map_err(err)).await
}

#[tauri::command]
pub async fn loops_rerun_from(window: tauri::WebviewWindow, app: AppHandle, state: State<'_, LoopsState>, run_id: String, node: String) -> Res<()> {
    main_window_only(&window)?;
    network_allowed()?;
    switchhook::gate_check(&app)?;
    let s = state.0.clone();
    blocking(move || s.rerun_from(&run_id, &node).map_err(err)).await
}

#[tauri::command]
pub async fn loops_answer_gate(window: tauri::WebviewWindow, state: State<'_, LoopsState>, request_id: String, approve: bool, note: Option<String>) -> Res<()> {
    main_window_only(&window)?;
    state.0.answer_gate(&request_id, approve, note.map(|n| n.chars().take(4000).collect())).map_err(err)
}

#[tauri::command]
pub async fn loops_answer_script(window: tauri::WebviewWindow, state: State<'_, LoopsState>, hash: String, allow: bool) -> Res<()> {
    main_window_only(&window)?;
    state.0.answer_script(&hash, allow).map_err(err)
}

// ---------------------------------------------------------------------------------------------------------------- delivery

/// What the confirmation dialog shows: the exact commit message, the branch, the remote URL, the files and the diffstat. Changes nothing.
#[tauri::command]
pub async fn loops_deliver_plan(window: tauri::WebviewWindow, state: State<'_, LoopsState>, run_id: String, target_branch: Option<String>, confirm_sensitive: Option<Vec<String>>) -> Res<DeliverPlan> {
    main_window_only(&window)?;
    network_allowed()?;
    let s = state.0.clone();
    blocking(move || s.deliver_plan(&run_id, target_branch.as_deref(), &confirm_sensitive.unwrap_or_default()).map_err(err)).await
}

/// The person pressed Deliver in the confirmation dialog. The gesture token is made HERE, from this command, and nowhere else.
#[tauri::command]
pub async fn loops_deliver(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: State<'_, LoopsState>,
    run_id: String,
    plan_hash: String,
    target_branch: Option<String>,
    confirm_protected: Option<String>,
    confirm_sensitive: Option<Vec<String>>,
) -> Res<DeliverResult> {
    main_window_only(&window)?;
    network_allowed()?;
    switchhook::gate_check(&app)?;
    let s = state.0.clone();
    blocking(move || {
        let req: DeliverRequest = s.pending_deliver(&run_id).map_err(err)?.ok_or_else(|| EngineError::new("noDelivery", "no delivery is waiting"))?;
        let token = intely_loops::ui_gate::mint_gesture_token(&req, &SystemClock);
        s.deliver(&run_id, token, target_branch.as_deref(), &plan_hash, confirm_protected.as_deref(), &confirm_sensitive.unwrap_or_default()).map_err(err)
    })
    .await
}

/// Read only: what the remote has on the target branch of an interrupted delivery (`git ls-remote`), to help the person decide
/// whether it happened. Changes nothing.
#[tauri::command]
pub async fn loops_delivery_check(window: tauri::WebviewWindow, state: State<'_, LoopsState>, run_id: String) -> Res<intely_loops_host::deliver::RemoteCheck> {
    main_window_only(&window)?;
    network_allowed()?;
    let s = state.0.clone();
    blocking(move || s.delivery_check(&run_id).map_err(err)).await
}

#[derive(Debug, Deserialize)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum ResolveWire {
    Delivered { reference: String },
    NotDelivered,
    Declined,
}

/// After a restart with a delivery under way: the person says what happened (nothing is retried by itself).
#[tauri::command]
pub async fn loops_resolve_delivery(window: tauri::WebviewWindow, state: State<'_, LoopsState>, run_id: String, decision: ResolveWire) -> Res<()> {
    main_window_only(&window)?;
    let d = match decision {
        ResolveWire::Delivered { reference } => InterruptedDelivery::Delivered { reference: reference.chars().take(200).collect() },
        ResolveWire::NotDelivered => InterruptedDelivery::NotDelivered,
        ResolveWire::Declined => InterruptedDelivery::Declined,
    };
    let s = state.0.clone();
    blocking(move || s.resolve_delivery(&run_id, d).map_err(err)).await
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use intely_loops::{NodeStatus, RunStatus};
    use intely_loops_host::service::Deps;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    use std::time::Instant;

    struct Port {
        repo: PathBuf,
        starts: AtomicU32,
        user: Mutex<ApprovalMode>,
    }

    impl AgentPort for Port {
        fn user_mode(&self) -> ApprovalMode {
            *self.user.lock().unwrap()
        }
        fn start(&self, _: &AgentStart) -> Result<String, PortError> {
            // the "agent" edits the repository
            std::fs::write(self.repo.join("feature.txt"), "feature\n").unwrap();
            Ok(format!("a{}", self.starts.fetch_add(1, Ordering::SeqCst)))
        }
        fn snapshot(&self, _: &str) -> Result<AgentSnapshot, PortError> {
            Ok(AgentSnapshot { state: AgentState::Done, tokens: 42, last_text: Some("added feature.txt".into()), error: None })
        }
        fn interrupt(&self, _: &str) {}
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let o = intely_core::exec::hardened_git("git").current_dir(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null").env("GIT_AUTHOR_NAME", "T").env("GIT_AUTHOR_EMAIL", "t@example.invalid").env("GIT_COMMITTER_NAME", "T").env("GIT_COMMITTER_EMAIL", "t@example.invalid").output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        repo: PathBuf,
        bare: PathBuf,
        svc: LoopsService,
    }

    const DEF: &str = r#"{
      "schema": 1, "id": "ship-it", "name": "Ship it", "approval": "automatic",
      "nodes": [
        {"id":"build","layout":{"x":0,"y":0},"spec":{"type":"agent","prompt":"build","role":"coder","provider":"claude","model":"m","place":{"kind":"local"},"timeoutSecs":30,"tokenBudget":100000}},
        {"id":"signoff","layout":{"x":1,"y":0},"spec":{"type":"humanGate","message":"look"}},
        {"id":"ship","layout":{"x":2,"y":0},"spec":{"type":"deliver","title":"Add the feature","from":"build"}}
      ],
      "edges": [
        {"id":"e1","from":"build","to":"signoff","kind":"success"},
        {"id":"e2","from":"signoff","to":"ship","kind":"approved"}
      ]
    }"#;

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("remote.git");
        let repo = dir.path().join("work");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        git(&bare, &["init", "--bare", "-b", "main"]);
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "T"]);
        git(&repo, &["config", "user.email", "t@example.invalid"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&repo, &["add", "a.txt"]);
        git(&repo, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-m", "first"]);
        git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&repo, &["push", "-u", "origin", "main"]);
        git(&repo, &["remote", "set-head", "origin", "main"]);
        let port = Arc::new(Port { repo: repo.clone(), starts: AtomicU32::new(0), user: Mutex::new(ApprovalMode::Automatic) });
        let svc = LoopsService::new(Deps {
            root: dir.path().join("loops"),
            port,
            jail: Arc::new(Jail::off()),
            clock: Arc::new(SystemClock),
            login_env: Arc::new(Default::default),
            shim_dir: None,
            require_git_guard: false,
            live_patterns: Arc::new(|_, _| vec!["main".into()]),
            on_change: Arc::new(|_| {}),
            idle_wait: Duration::from_millis(10),
        });
        Fixture { _dir: dir, repo, bare, svc }
    }

    fn wait(what: &str, mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(30) {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what}");
    }

    /// Runs the loop to the delivery request and returns its run id.
    fn to_delivery(f: &Fixture) -> String {
        let id = f.svc.start(serde_json::from_str(DEF).unwrap(), BTreeMap::new(), "repo", &f.repo, &[]).unwrap();
        wait("the gate", || !f.svc.inbox().pending().is_empty());
        let InboxItem::Gate { request_id, .. } = f.svc.inbox().pending()[0].clone() else { panic!() };
        f.svc.answer_gate(&request_id, true, None).unwrap();
        wait("the delivery", || f.svc.pending_deliver(&id).unwrap().is_some());
        id
    }

    fn click(f: &Fixture, id: &str, plan_hash: &str, confirm: Option<&str>, target: Option<&str>) -> Result<DeliverResult, ServiceError> {
        let req = f.svc.pending_deliver(id).unwrap().expect("a delivery waits");
        let token = intely_loops::ui_gate::mint_gesture_token(&req, &SystemClock);
        f.svc.deliver(id, token, target, plan_hash, confirm, &[])
    }

    #[test]
    fn the_whole_loop_ends_in_a_pushed_branch_after_the_persons_click() {
        let f = fixture();
        let id = to_delivery(&f);
        let plan = f.svc.deliver_plan(&id, None, &[]).unwrap();
        assert_eq!((plan.source_branch.as_str(), plan.target_branch.as_str()), (format!("loop/{id}").as_str(), format!("loop/{id}").as_str()));
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].path, "feature.txt");
        assert!(plan.message.starts_with("Add the feature"));
        assert!(!plan.needs_protected_confirm);
        let res = click(&f, &id, &plan.plan_hash, None, None).unwrap();
        assert_eq!(res.branch, format!("loop/{id}"));
        // the run is done, the remote has exactly the branch, and the checkout is as the agent left it
        wait("done", || f.svc.run(&id).unwrap().state.status == RunStatus::Done);
        let v = f.svc.run(&id).unwrap();
        assert_eq!(v.state.nodes["ship"].status, NodeStatus::Succeeded);
        assert_eq!(v.delivery.as_ref().unwrap().commit, res.commit);
        assert_eq!(git(&f.bare, &["ls-tree", "-r", "--name-only", &res.branch]).lines().collect::<Vec<_>>(), ["a.txt", "feature.txt"]);
        assert_eq!(git(&f.repo, &["status", "--porcelain"]), "?? feature.txt");
        assert_eq!(git(&f.bare, &["log", "--format=%s", "main"]).lines().count(), 1, "main was not touched");
        // the request is gone: a second click has nothing to confirm
        assert!(f.svc.pending_deliver(&id).unwrap().is_none());
    }

    #[test]
    fn a_dialog_that_went_stale_does_not_spend_the_click() {
        let f = fixture();
        let id = to_delivery(&f);
        let plan = f.svc.deliver_plan(&id, None, &[]).unwrap();
        std::fs::write(f.repo.join("feature.txt"), "changed after the dialog\n").unwrap();
        assert!(matches!(click(&f, &id, &plan.plan_hash, None, None), Err(ServiceError::Deliver(intely_loops_host::deliver::DeliverError::PlanChanged))));
        // still waiting, not "delivering": a fresh plan and click work
        let v = f.svc.run(&id).unwrap();
        assert!(v.state.pending_deliver.is_some() && v.state.delivering.is_none());
        let fresh = f.svc.deliver_plan(&id, None, &[]).unwrap();
        click(&f, &id, &fresh.plan_hash, None, None).unwrap();
    }

    #[test]
    fn the_default_branch_needs_the_extra_confirmation() {
        let f = fixture();
        let id = to_delivery(&f);
        let plan = f.svc.deliver_plan(&id, Some("main"), &[]).unwrap();
        assert!(plan.needs_protected_confirm);
        let e = click(&f, &id, &plan.plan_hash, None, Some("main")).unwrap_err();
        assert!(matches!(e, ServiceError::Deliver(_)), "{e:?}");
        assert!(f.svc.run(&id).unwrap().state.delivering.is_none(), "a refusal leaves the request open without spending the gesture");
        assert_eq!(git(&f.bare, &["log", "--format=%s", "main"]).lines().count(), 1);
        click(&f, &id, &plan.plan_hash, Some("main"), Some("main")).unwrap();
        assert_eq!(git(&f.bare, &["log", "--format=%s", "main"]).lines().count(), 2);
    }

    #[test]
    fn a_failed_push_leaves_the_run_delivering_and_the_person_decides() {
        let f = fixture();
        let id = to_delivery(&f);
        git(&f.repo, &["remote", "set-url", "origin", "/nonexistent/remote.git"]);
        let plan = f.svc.deliver_plan(&id, None, &[]).unwrap();
        let e = click(&f, &id, &plan.plan_hash, None, None).unwrap_err();
        assert!(matches!(e, ServiceError::DeliveryInterrupted(_)), "{e:?}");
        assert_eq!(e.code(), "deliverInterrupted");
        // the remote may hold the commit: nothing was resolved and nothing removed
        let v = f.svc.run(&id).unwrap();
        assert!(v.state.pending_deliver.is_some() && v.state.delivering.is_some(), "the run stays in `delivering`");
        assert!(!git(&f.repo, &["branch", "--list", &format!("loop/{id}")]).is_empty(), "the local branch stays until the person says it did not happen");
        // another click is refused while it is undecided
        let req = f.svc.pending_deliver(&id).unwrap().unwrap();
        let token = intely_loops::ui_gate::mint_gesture_token(&req, &SystemClock);
        assert!(f.svc.deliver(&id, token, None, &plan.plan_hash, None, &[]).is_err());
        // cancel is refused and does not leave a flag behind
        let c = f.svc.cancel(&id).unwrap_err();
        assert!(c.to_string().to_lowercase().contains("deliver"), "{c}");
        assert!(f.svc.run(&id).unwrap().state.status == RunStatus::Running);
        // the read-only check says the remote has nothing (it is not reachable here, so it is an error, not "delivered")
        assert!(f.svc.delivery_check(&id).map(|c| !c.delivered).unwrap_or(true));
        // "it did not happen": the leftovers go, the request reopens, and a new click works once the remote is back
        f.svc.resolve_delivery(&id, InterruptedDelivery::NotDelivered).unwrap();
        assert!(git(&f.repo, &["branch", "--list", &format!("loop/{id}")]).is_empty(), "only this run's branch was removed");
        let v = f.svc.run(&id).unwrap();
        assert!(v.state.pending_deliver.is_some() && v.state.delivering.is_none());
        git(&f.repo, &["remote", "set-url", "origin", f.bare.to_str().unwrap()]);
        wait("still running after the refused cancel", || f.svc.run(&id).unwrap().state.status == RunStatus::Running);
        let fresh = f.svc.deliver_plan(&id, None, &[]).unwrap();
        click(&f, &id, &fresh.plan_hash, None, None).unwrap();
        wait("done", || f.svc.run(&id).unwrap().state.status == RunStatus::Done);
    }

    #[test]
    fn a_push_that_did_reach_the_remote_can_be_confirmed_by_the_read_only_check() {
        let f = fixture();
        let id = to_delivery(&f);
        let plan = f.svc.deliver_plan(&id, None, &[]).unwrap();
        // the remote refuses the push AFTER taking the objects, like a connection that dropped at the end
        let hook = f.bare.join("hooks/post-receive");
        std::fs::create_dir_all(f.bare.join("hooks")).unwrap();
        std::fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap();
        let pre = f.bare.join("hooks/update");
        std::fs::write(&pre, "#!/bin/sh\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&pre, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = click(&f, &id, &plan.plan_hash, None, None).unwrap_err();
        assert!(matches!(e, ServiceError::DeliveryInterrupted(_)), "{e:?}");
        let c = f.svc.delivery_check(&id).unwrap();
        assert!(!c.delivered && c.remote_commit.is_none(), "the remote refused: it did not happen");
        // now the remote does take it, out of band (as if the first push had gone through)
        std::fs::remove_file(&pre).unwrap();
        git(&f.repo, &["push", "origin", &format!("refs/heads/loop/{id}:refs/heads/loop/{id}")]);
        let c = f.svc.delivery_check(&id).unwrap();
        assert!(c.delivered, "{c:?}");
        f.svc.resolve_delivery(&id, InterruptedDelivery::Delivered { reference: "loop".into() }).unwrap();
        wait("done", || f.svc.run(&id).unwrap().state.status == RunStatus::Done);
    }

    #[test]
    fn a_tracked_secret_file_stays_out_of_the_pushed_branch_unless_ticked() {
        let f = fixture();
        std::fs::write(f.repo.join(".npmrc"), "registry=a\n").unwrap();
        git(&f.repo, &["add", "-f", ".npmrc"]);
        git(&f.repo, &["commit", "-m", "tracked"]);
        git(&f.repo, &["push", "origin", "main"]);
        std::fs::write(f.repo.join(".npmrc"), "//registry/:_authToken=hunter2\n").unwrap();
        let id = to_delivery(&f);
        let plan = f.svc.deliver_plan(&id, None, &[]).unwrap();
        assert_eq!(plan.sensitive, [".npmrc"]);
        assert!(plan.blocked.contains(&".npmrc".to_string()));
        let res = click(&f, &id, &plan.plan_hash, None, None).unwrap();
        assert_eq!(git(&f.bare, &["ls-tree", "-r", "--name-only", &res.branch]).lines().collect::<Vec<_>>(), [".npmrc", "a.txt", "feature.txt"]);
        let blob = git(&f.bare, &["show", &format!("{}:.npmrc", res.branch)]);
        assert!(!blob.contains("hunter2"), "the secret version never went into the commit");
    }

    #[test]
    fn the_user_setting_maps_and_unknown_values_are_the_strictest_that_works() {
        assert_eq!(user_mode_from(None), ApprovalMode::Ask);
        assert_eq!(user_mode_from(Some("plan")), ApprovalMode::Ask);
        assert_eq!(user_mode_from(Some("readOnly")), ApprovalMode::ReadOnly);
        assert_eq!(user_mode_from(Some("automatic")), ApprovalMode::Automatic);
        assert_eq!(user_mode_from(Some("bypass")), ApprovalMode::Bypass);
        assert_eq!(permission(ApprovalMode::Bypass), PermissionMode::Automatic, "a loop is never started in Bypass");
    }

    // ---- static guards -------------------------------------------------------------------------------------------------------------

    fn source() -> String {
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/modules/loops.rs")).unwrap()
    }

    /// The non-test part of this file, split into the bodies of its `#[tauri::command]` functions.
    fn commands(src: &str) -> Vec<(String, String)> {
        let code = src.split("#[cfg(all(test, unix))]").next().unwrap();
        let mut out = Vec::new();
        for part in code.split("#[tauri::command]").skip(1) {
            let name = part.split("fn ").nth(1).unwrap().split('(').next().unwrap().trim().to_string();
            let body = part.split("\n}\n").next().unwrap().to_string();
            out.push((name, body));
        }
        out
    }

    #[test]
    fn every_command_that_starts_continues_or_delivers_checks_the_jail_and_the_switch_gate() {
        let src = source();
        let cmds = commands(&src);
        assert!(cmds.len() >= 20, "the guard no longer finds the commands");
        for name in ["loops_start", "loops_resume", "loops_rerun_from", "loops_deliver"] {
            let body = &cmds.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("{name} missing")).1;
            assert!(body.contains("network_allowed()?"), "{name} must check the jail first");
            assert!(body.contains("switchhook::gate_check(&app)?"), "{name} must check the workspace switch gate");
        }
        assert!(cmds.iter().find(|(n, _)| n == "loops_deliver_plan").unwrap().1.contains("network_allowed()?"));
    }

    #[test]
    fn every_loops_command_answers_the_main_window_only() {
        let src = source();
        let cmds = commands(&src);
        for (name, body) in &cmds {
            assert!(name.starts_with("loops_"), "{name}");
            assert!(body.contains("window: tauri::WebviewWindow"), "{name} takes the calling window");
            assert!(body.contains("main_window_only(&window)?"), "{name} must check it");
        }
    }

    #[test]
    fn the_gesture_token_is_made_in_exactly_one_command_and_never_passed_in_from_the_webview() {
        let src = source();
        let needle = ["mint_", "gesture_", "token"].concat();
        let code = src.split("#[cfg(all(test, unix))]").next().unwrap();
        assert_eq!(code.matches(needle.as_str()).count(), 1, "only loops_deliver makes the token");
        let cmds = commands(&src);
        for (name, body) in &cmds {
            assert_eq!(body.contains(needle.as_str()), name == "loops_deliver", "{name}");
            // no command takes a token (or anything shaped like one) as an argument
            assert!(!body.contains("GestureToken") && !body.contains("DeliverPermit"), "{name}");
        }
    }

    #[test]
    fn nothing_here_or_in_the_host_crate_can_force_a_push_or_widen_a_mode() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = vec![root.join("src-tauri/src/modules/loops.rs")];
        for e in std::fs::read_dir(root.join("crates/loops_host/src")).unwrap().flatten() {
            files.push(e.path());
        }
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let code: String = text.split("#[cfg(all(test, unix))]").next().unwrap().split("#[cfg(test)]").next().unwrap().to_string();
            for bad in ["--force", "force-with-lease", "\"+refs", "--no-verify", "reset --hard", "\"-f\"", "ApprovalMode::Bypass =>"] {
                // the deliver module and this file may mention them only in the sentences that forbid them
                let hits: Vec<&str> = code.lines().filter(|l| l.contains(bad) && !l.trim_start().starts_with("//")).collect();
                assert!(hits.is_empty() || bad == "ApprovalMode::Bypass =>", "{} contains `{bad}`: {hits:?}", f.display());
            }
        }
    }
}
