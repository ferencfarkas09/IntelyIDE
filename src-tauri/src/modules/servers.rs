//! Tauri glue of Settings > Servers: the list in the settings, the probe and the setup over `ssh`, the repositories on a server.
//! `intely_servers` does the work over the system `ssh` (keys and agent from the person's own `~/.ssh/config`, no password prompt, an
//! unknown host key is an error with a hint); the runs themselves start in the agent host (`modules::agents` hands it the registry).
//!
//! The sign-in of a server (host key, key or password) is managed here by `intely_servers::signin` (a person's click in Settings > Servers; the
//! agent host never reaches it, see `crates/servers/tests/signin_guard.rs`). A password is only ever in the OS vault, under
//! `servers/<id>/password`, and only ever reaches `ssh` through askpass and a FIFO (`intely_servers::auth`).
//!
//! Events: `servers:status {id, status}` when a probe or a setup ended, `servers:setup {id, step, state, message}` while a setup runs,
//! `servers:changed {id}` when something the list shows changed (the state, a host key, the auth); `id` is empty when it may be any server.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use intely_agent_core::api::RunStatus;
use intely_agent_host::{local_origin, ServerRegistry, ServersSupplier};
use intely_core::EngineError;
use intely_servers::signin::{self, ManageError};
use intely_servers::{candidates_for, clone_repo_at, default_path, find_repos, password_key, probe, repo_states_at, resolve_repo_path, setup, slug_from_name, validate_git_url, AuthMode, FoundRepo, Password, PasswordVault, RepoSpec, RepoState, ServerCfg, ServerStatus, SetupEvent, SetupOptions, SignInFlags, Ssh, VaultCredentials, Wanted};
use intely_settings::secrets::{Secret, SecretStore};
use intely_settings::SettingsStore;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use super::settings::SettingsState;
use crate::agents::{blocking, repos, AgentSlot};
use crate::commands::EngineSlot;

type Res<T> = Result<T, EngineError>;

/// The settings namespace; only these commands write it (`settings::RESERVED_NS`).
const NS: &str = "servers";

/// Everything the sign-in management needs, shared with the blocking threads of the commands.
pub struct ManageState {
    paths: signin::Paths,
    tools: signin::Toolbox,
    creds: Arc<VaultCredentials>,
    vault: Arc<dyn PasswordVault>,
    secrets: Option<Arc<dyn SecretStore>>,
    /// Why the app's own known_hosts file is not used (shown on every server card).
    known_hosts_problem: Option<String>,
}

impl ManageState {
    /// Runs one management step with the jail as the process reads it. The caller has called `network_allowed()` first.
    fn with_ctx<T>(&self, f: impl FnOnce(&signin::Ctx<'_>) -> Result<T, ManageError>) -> Result<T, ManageError> {
        let jail = intely_core::jail::Jail::global();
        self.paths.ensure_private_dirs().map_err(|e| ManageError::new("io", format!("the folder for host keys and keys could not be made: {e}")))?;
        f(&self.tools.ctx(&self.paths, &jail))
    }
}

/// The OS vault as the password store of [`VaultCredentials`].
struct SecretVault(Arc<dyn SecretStore>);

impl PasswordVault for SecretVault {
    fn get(&self, key: &str) -> Result<Option<Password>, String> {
        match self.0.get(key).map_err(|e| e.message)? {
            Some(s) => Password::new(s.expose()).map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    }
    fn set(&self, key: &str, value: &Password) -> Result<(), String> {
        self.0.set(key, Secret::new(value.expose())).map_err(|e| e.message)
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        // (confirmed: `Ok` means the password is gone from the real keychain too, never just from memory)
        self.0.remove_confirmed(key).map_err(|e| e.message)
    }
    fn has(&self, key: &str) -> Result<bool, String> {
        self.0.has(key).map_err(|e| e.message)
    }
    fn persistent(&self) -> bool {
        !self.0.health().degraded
    }
}

/// No vault (the settings could not start): nothing is saved and nothing is found.
struct NoVault;

impl PasswordVault for NoVault {
    fn get(&self, _: &str) -> Result<Option<Password>, String> {
        Ok(None)
    }
    fn set(&self, _: &str, _: &Password) -> Result<(), String> {
        Err("the system vault is not available".into())
    }
    fn remove(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn has(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
}

pub struct ServersState {
    store: Option<Arc<SettingsStore>>,
    manage: Arc<ManageState>,
    registry: Arc<ServerRegistry>,
    /// Ids whose setup is running (one at a time per server).
    /// (each one also holds the server in the registry: no run starts on it meanwhile)
    setups: Mutex<HashMap<String, intely_agent_host::Maintenance>>,
    /// Serialises read-modify-write of the list.
    list_lock: Mutex<()>,
}

impl ServersState {
    /// The registry the agent host starts runs with.
    pub fn registry(&self) -> Arc<ServerRegistry> {
        self.registry.clone()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn err(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::new(code, message)
}

/// The entries of `servers.list` exactly as stored.
fn read_raw(store: &SettingsStore) -> Vec<serde_json::Value> {
    let Ok(obj) = store.get(NS) else { return Vec::new() };
    obj.get("list").and_then(|v| v.as_array()).cloned().unwrap_or_default()
}

/// The servers that can be used. An entry that no longer validates is not in it, but it is not lost either: [`write_list`] writes it back
/// and the list shows it with the reason (`intely_servers::list`).
fn read_list(store: &SettingsStore) -> Vec<ServerCfg> {
    intely_servers::list::split(&read_raw(store)).valid
}

/// Writes `list` and, after it, the entries that cannot be used (unchanged), except the ones `removed` on purpose (by the id the list showed)
/// or replaced by a valid entry with their id.
fn write_list(store: &SettingsStore, list: &[ServerCfg], removed: &[&str]) -> Res<()> {
    let unusable = intely_servers::list::split(&read_raw(store)).unusable;
    let merged = intely_servers::list::merge(list, &unusable, removed);
    let mut patch = serde_json::Map::new();
    patch.insert("list".into(), serde_json::Value::Array(merged));
    store.set(NS, patch).map(|_| ()).map_err(|e| err("settings", e.to_string()))
}

/// The folder of the shared `ssh` connections: a private one of this user (short, because a unix socket path is limited to about a hundred
/// bytes), or none, and then every call of `ssh` opens its own connection.
fn control_dir() -> PathBuf {
    intely_servers::private_control_dir(&intely_servers::default_control_dirs()).unwrap_or_default()
}

/// Called once from `setup`, after the settings and before the agent host asks for the registry.
pub fn setup_state(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let store = app.try_state::<SettingsState>().and_then(|s| s.parts()).map(|(s, _)| s);
    let supplier: ServersSupplier = match store.clone() {
        Some(store) => Arc::new(move || read_list(&store)),
        None => Arc::new(Vec::new),
    };
    let dir = control_dir();
    let data_dir = super::workspaces::agent_data_dir();
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let paths = signin::Paths::under(&data_dir, home);
    let secrets = app.try_state::<SettingsState>().and_then(|s| s.parts()).map(|(_, s)| s);
    let vault: Arc<dyn PasswordVault> = match secrets.clone() {
        Some(s) => Arc::new(SecretVault(s)),
        None => Arc::new(NoVault),
    };
    let creds = Arc::new(VaultCredentials::new(vault.clone(), Arc::new(SignInFlags::persisted(&paths.signin_file))));
    let handle = app.handle().clone();
    creds.on_change(Arc::new(move |id: &str| {
        let _ = handle.emit("servers:changed", serde_json::json!({ "id": id }));
    }));
    // the app's own known_hosts file is used when its path can be given to ssh safely; otherwise only the user's own file is read (still strict),
    // and that is said loudly: in the log, and as a warning on every server card
    let mut ssh = Ssh::from_env(dir).with_known_hosts_or_note(&paths.app_known_hosts);
    if let Some(why) = &ssh.known_hosts_problem {
        eprintln!("servers: the app's own known_hosts file cannot be used ({why}); only ~/.ssh/known_hosts is read (strict host key checking stays on), so hosts trusted in the wizard are not found");
    }
    // the password logins: a private folder for the askpass sessions (Unix only); without it a password server is "Needs sign-in"
    // (not under a jail: no connection is made there, and the folder would be a write)
    if intely_core::jail::Jail::global().mode() == intely_core::jail::Mode::Off {
        match intely_servers::auth::private_root(&paths.askpass_dir) {
            Ok(root) => ssh = ssh.with_credentials(creds.clone(), root),
            Err(e) => eprintln!("servers: password sign-in is off: {e}"),
        }
    }
    let known_hosts_problem = ssh.known_hosts_problem.clone();
    let tools = signin::Toolbox::for_ssh(&ssh.bin);
    let registry = Arc::new(ServerRegistry::new(supplier, ssh, env!("CARGO_PKG_VERSION")));
    let manage = Arc::new(ManageState { paths, tools, creds, vault, secrets, known_hosts_problem });
    app.manage(ServersState { store, manage, registry, setups: Mutex::new(HashMap::new()), list_lock: Mutex::new(()) });
    Ok(())
}

fn state_store(state: &ServersState) -> Res<&Arc<SettingsStore>> {
    state.store.as_ref().ok_or_else(|| err("unavailable", "Settings are unavailable, so servers cannot be managed"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerView {
    cfg: ServerCfg,
    status: Option<ServerStatus>,
    /// Runs on this server that work or wait for you now.
    running: u32,
    /// What the card shows: connected, needs a sign-in, the host key changed, unreachable (`unknown` before the first check).
    state: signin::ServerState,
    /// A password is saved in the OS vault for this server (`auth` is `password`).
    password_stored: bool,
    /// The key saved for this host in the app's own known_hosts file.
    host_key: Option<HostKeyView>,
    /// Problems with the app's own setup that the card must say.
    warnings: Vec<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyView {
    key_type: String,
    fingerprint: String,
}

fn running_on(agents: &AgentSlot, id: &str) -> u32 {
    agents.host().list().iter().filter(|s| s.location.as_deref() == Some(id) && matches!(s.status, RunStatus::Running | RunStatus::NeedsYou)).count() as u32
}

fn view_of(state: &ServersState, cfg: ServerCfg, status: Option<ServerStatus>, running: u32) -> ServerView {
    let m = &state.manage;
    let needs = cfg.auth == AuthMode::Password && m.creds.flags().is_set(&cfg.id);
    ServerView {
        state: signin::state_of(needs, status.as_ref()),
        password_stored: cfg.auth == AuthMode::Password,
        host_key: signin::saved_host_key(&m.paths.app_known_hosts, &cfg).map(|(key_type, fingerprint)| HostKeyView { key_type, fingerprint }),
        warnings: {
            let mut w = Vec::new();
            if m.known_hosts_problem.is_some() {
                w.push("knownHostsFallback");
            }
            // (the flags that stop ssh after a refused password could not be written: they hold until the app quits, not over a restart)
            if m.creds.flags().persist_problem().is_some() {
                w.push("signInFlagsNotSaved");
            }
            w
        },
        cfg,
        status,
        running,
    }
}

#[tauri::command]
pub async fn servers_list(state: State<'_, ServersState>, agents: State<'_, AgentSlot>) -> Res<Vec<ServerView>> {
    let mut out: Vec<ServerView> = state.registry.list().into_iter().map(|cfg| view_of(&state, cfg.clone(), state.registry.cached(&cfg.id), running_on(&agents, &cfg.id))).collect();
    // an entry of the settings that cannot be used is shown, disabled, with the reason, and kept until the person removes it
    if let Some(store) = state.store.as_ref() {
        for u in intely_servers::list::split(&read_raw(store)).unusable {
            let (cfg, status) = u.placeholder();
            let mut v = view_of(&state, cfg, Some(status), 0);
            v.state = signin::ServerState::Unreachable;
            out.push(v);
        }
    }
    Ok(out)
}

/// What the form sends: the id is empty for a new server. The fields after `enabled` are optional: absent means "keep what the entry has" (a form
/// that does not know them must not wipe them). `identityFile` is a path (an empty text removes it); `auth` can only repeat the entry's own
/// (a password login starts with "Sign in" and ends with "Switch to key", both of which check the login).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRequest {
    #[serde(default)]
    id: Option<String>,
    name: String,
    destination: String,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default = "default_root")]
    root: String,
    #[serde(default = "default_max")]
    max_agents: u32,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    auth: Option<AuthMode>,
    #[serde(default)]
    identity_file: Option<String>,
    #[serde(default)]
    max_jobs: Option<u32>,
    #[serde(default)]
    health_poll: Option<u32>,
    #[serde(default)]
    sandbox: Option<bool>,
}

fn default_root() -> String {
    "~/work".into()
}
fn default_max() -> u32 {
    4
}
fn yes() -> bool {
    true
}

/// The entry the request describes: the fields of `old` the form does not carry (folders mapped for repositories, auth, key, the reserved
/// limits) are kept. Not validated yet.
fn entry_from(cfg: &SaveRequest, id: &str, old: Option<&ServerCfg>) -> Res<ServerCfg> {
    let keep = old.cloned().unwrap_or_default();
    if let Some(a) = cfg.auth {
        if a != keep.auth {
            return Err(err("authChange", "the way of signing in is changed with Sign in and Switch to key, which check the login"));
        }
    }
    let mut e = ServerCfg { id: id.to_string(), name: cfg.name.trim().to_string(), destination: cfg.destination.trim().to_string(), port: cfg.port, root: cfg.root.trim().to_string(), max_agents: cfg.max_agents, enabled: cfg.enabled, ..keep };
    if let Some(f) = cfg.identity_file.as_deref() {
        e.identity_file = Some(f.trim().to_string()).filter(|f| !f.is_empty());
    }
    if cfg.max_jobs.is_some() {
        e.max_jobs = cfg.max_jobs;
    }
    if cfg.health_poll.is_some() {
        e.health_poll = cfg.health_poll;
    }
    if let Some(b) = cfg.sandbox {
        e.sandbox = b;
    }
    Ok(e)
}

/// The id a new server gets: its name as a slug, unique among **every** id in the settings, the ones of entries that cannot be used included (they
/// are kept there, and a new entry with the same id would be written next to them).
fn new_id(name: &str, taken: &HashSet<String>) -> String {
    let base = slug_from_name(name);
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        let suffix = format!("-{n}");
        id = format!("{}{suffix}", base.chars().take(32 - suffix.len()).collect::<String>());
        n += 1;
    }
    id
}

#[tauri::command]
pub async fn servers_save(app: AppHandle, state: State<'_, ServersState>, agents: State<'_, AgentSlot>, cfg: SaveRequest) -> Res<ServerCfg> {
    let store = state_store(&state)?.clone();
    // Another destination or port is another machine: the connection to the old one is closed first, and runs that are still open there
    // keep it, so the change waits until they are stopped. An entry that would be refused anyway is refused before anything is closed.
    // (Before the list lock: closing a connection can take seconds. The host also binds each connection to the address it was started
    // for, so a run that starts in between cannot end up on the old machine under the new address.)
    if let Some(id) = cfg.id.as_deref().filter(|i| !i.is_empty()) {
        let old = read_list(&store).into_iter().find(|s| s.id == id);
        let wanted = entry_from(&cfg, id, old.as_ref())?;
        // (a password login of the old machine is dropped below; the rest of the entry has to be valid as it is)
        ServerCfg { auth: AuthMode::Key, ..wanted.clone() }.validate().map_err(|e| err("invalidServer", e.to_string()))?;
        let moved = old.is_some_and(|old| old.destination != wanted.destination || old.port != wanted.port);
        if moved {
            let (host, id) = (agents.host().clone(), id.to_string());
            blocking(move || host.release_server(&id)).await?;
        }
    }
    let result = {
        let _guard = lock(&state.list_lock);
        let mut list = read_list(&store);
        let existing = cfg.id.as_deref().filter(|i| !i.is_empty()).map(str::to_string);
        let id = match &existing {
            Some(id) => {
                if !list.iter().any(|s| &s.id == id) {
                    return Err(err("unknownServer", "this server is not in the list any more"));
                }
                id.clone()
            }
            None => new_id(&cfg.name, &intely_servers::list::taken_ids(&read_raw(&store))),
        };
        // (the folders mapped for repositories are edited in Settings > Servers > Repositories, not by this form)
        let old = list.iter().find(|s| s.id == id).cloned();
        let mut entry = entry_from(&cfg, &id, old.as_ref())?;
        let mut dropped_password = false;
        if let Some(old) = &old {
            // another destination is another machine: what was learned about the old one does not apply, and a saved password is never offered to a
            // machine it was not given for (the entry goes back to the key login; "Sign in" is the way to a password login for the new one)
            if old.destination != entry.destination || old.port != entry.port {
                state.registry.forget(&id);
                if entry.auth == AuthMode::Password {
                    entry.auth = AuthMode::Key;
                    dropped_password = true;
                }
            }
        }
        entry.validate().map_err(|e| err("invalidServer", e.to_string()))?;
        if let Some(slot) = list.iter_mut().find(|s| s.id == id) {
            *slot = entry.clone();
        } else {
            list.push(entry.clone());
        }
        write_list(&store, &list, &[])?;
        (entry, dropped_password)
    };
    let (entry, dropped_password) = result;
    let mut delete_failed = false;
    if dropped_password {
        let m = state.manage.clone();
        let id = entry.id.clone();
        delete_failed = blocking(move || {
            Ok(intely_servers::auth::forget_password(&*m.vault, m.creds.flags(), &id).is_err())
        })
        .await
        .unwrap_or(true);
    }
    emit_changed(&app, &entry.id);
    if delete_failed {
        return Err(err("keychainDelete", KEYCHAIN_DELETE_FAILED));
    }
    Ok(entry)
}

/// Shown when the saved password could not be deleted from the keychain (the keychain is locked, refused or did not answer).
const KEYCHAIN_DELETE_FAILED: &str = "The server was changed, but the saved password could not be deleted from the system keychain. It may still be there: delete the item for this server in your keychain manually, or try again once the keychain is unlocked.";

fn emit_changed(app: &AppHandle, id: &str) {
    let _ = app.emit("servers:changed", serde_json::json!({ "id": id }));
}

#[tauri::command]
pub async fn servers_remove(app: AppHandle, state: State<'_, ServersState>, console: State<'_, super::servers_console::ConsoleState>, agents: State<'_, AgentSlot>, id: String) -> Res<()> {
    let store = state_store(&state)?.clone();
    // (a run that works or waits for you holds the server; finished runs give up their sessions, and the connection is closed with the entry)
    let (host, rid) = (agents.host().clone(), id.clone());
    blocking(move || host.release_server(&rid)).await?;
    {
        let _guard = lock(&state.list_lock);
        let mut list = read_list(&store);
        list.retain(|s| s.id != id);
        write_list(&store, &list, &[id.as_str()])?;
        state.registry.forget(&id);
    }
    // the health samples, the poller and the open uninstall plan of the server go with it
    console.forget_server(&id);
    // what the app kept for the server goes with it: the saved password, the sign-in flag and a key it generated in its own folder (a key in ~/.ssh stays)
    let (m, rid) = (state.manage.clone(), id.clone());
    let deleted = blocking(move || {
        let deleted = intely_servers::auth::forget_password(&*m.vault, m.creds.flags(), &rid);
        signin::remove_generated_key(&m.paths.keys_dir, &rid);
        Ok(deleted)
    })
    .await?;
    emit_changed(&app, &id);
    // (the entry is gone either way; but a password that is still in the keychain is said so, never reported as deleted)
    deleted.map_err(|_| err("keychainDelete", KEYCHAIN_DELETE_FAILED))?;
    Ok(())
}

fn emit_status(app: &AppHandle, id: &str, status: &ServerStatus) {
    let _ = app.emit("servers:status", serde_json::json!({ "id": id, "status": status }));
    // (the state of the card follows the last check)
    emit_changed(app, id);
}

#[tauri::command]
pub async fn servers_probe(app: AppHandle, state: State<'_, ServersState>, id: String) -> Res<ServerStatus> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry.cfg(&id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    blocking(move || {
        let status = probe(registry.ssh(), &cfg, registry.app_version());
        registry.set_status(&id, status.clone());
        emit_status(&app, &id, &status);
        Ok(status)
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupRequest {
    install_node: bool,
    install_bundle: bool,
    install_sdk: bool,
    install_claude: bool,
}

/// The files the server needs, laid out as in the app bundle (`sidecar/{index.js,sdk-install.js,package.json}`, `sdk-pin/`): the
/// bundle's own `Resources` folder, or for a development build a copy staged from the checkout.
fn stage_resources(data_dir: &Path, server_id: &str) -> std::io::Result<(PathBuf, bool)> {
    if let Some(res) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("../Resources"))) {
        if res.join("sidecar/index.js").is_file() && res.join("sdk-pin/tree.sha256").is_file() {
            return Ok((res, false));
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    // (one folder per server: two setups at once must not clear each other's files)
    let stage = data_dir.join("servers-stage").join(format!("{}-{server_id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(stage.join("sidecar"))?;
    std::fs::create_dir_all(stage.join("sdk-pin"))?;
    for (from, to) in [("sidecar/dist/index.js", "sidecar/index.js"), ("sidecar/dist/sdk-install.js", "sidecar/sdk-install.js"), ("src-tauri/resources/sidecar-package.json", "sidecar/package.json")] {
        std::fs::copy(root.join(from), stage.join(to))?;
    }
    for f in ["package.json", "package-lock.json", "tree.sha256", "hash-tree.mjs"] {
        std::fs::copy(root.join("sidecar/sdk-pin").join(f), stage.join("sdk-pin").join(f))?;
    }
    Ok((stage, true))
}

#[tauri::command]
pub async fn servers_setup(app: AppHandle, state: State<'_, ServersState>, agents: State<'_, AgentSlot>, id: String, options: SetupRequest) -> Res<()> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry.cfg(&id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    begin_op(&state, &id)?;
    // The server is held now (no run starts there), so this look is the last word: a set-up writes into the folders a run uses.
    if let Err(e) = refuse_while_busy(busy_counter(&agents, &id)(), "set up") {
        end_op(&state, &id);
        return Err(e);
    }
    let data_dir = agents.data_dir().to_path_buf();
    let app2 = app.clone();
    let id2 = id.clone();
    let result = blocking(move || {
        let emit = |e: SetupEvent| {
            let _ = app2.emit("servers:setup", serde_json::json!({ "id": id2, "step": e.step, "state": e.state, "message": e.message }));
        };
        let staged = stage_resources(&data_dir, &id2).map_err(|e| err("stage", format!("cannot prepare the files to upload: {e}")));
        let (dir, temp) = match staged {
            Ok(v) => v,
            Err(e) => {
                emit(SetupEvent { step: intely_servers::SetupStep::Bundle, state: intely_servers::StepState::Failed, message: e.message.clone() });
                return Ok(());
            }
        };
        let opts = SetupOptions { resources_dir: dir.clone(), app_version: registry.app_version().to_string(), install_node: options.install_node, install_bundle: options.install_bundle, install_sdk: options.install_sdk, install_claude: options.install_claude };
        let status = match setup(registry.ssh(), &cfg, &opts, &emit) {
            Ok(status) => status,
            // the failed step was reported as an event; what is known of the server now is a fresh look
            Err(_) => probe(registry.ssh(), &cfg, registry.app_version()),
        };
        if temp {
            let _ = std::fs::remove_dir_all(&dir);
        }
        registry.set_status(&id2, status.clone());
        emit_status(&app2, &id2, &status);
        Ok(())
    })
    .await;
    end_op(&state, &id);
    result
}

/// The names of the workspace repos that were asked for.
/// A repository of the workspace as the server pages need it: its folder name and origin (without credentials, `None` when it has none).
struct LocalRepo {
    id: String,
    folder: String,
    origin: Option<String>,
}

async fn local_repos(app: &AppHandle, repo_ids: &[String]) -> Res<Vec<LocalRepo>> {
    let engine = app.state::<EngineSlot>();
    let all = repos(&engine).await?;
    let git = intely_core::exec::pinned_git_path();
    let picked: Vec<(String, PathBuf)> = repo_ids
        .iter()
        .map(|id| {
            let repo = all.iter().find(|r| &r.id == id).ok_or_else(|| err("unknownRepo", format!("unknown repository {id}")))?;
            Ok((id.clone(), repo.path.clone()))
        })
        .collect::<Res<_>>()?;
    blocking(move || {
        picked
            .into_iter()
            .map(|(id, path)| {
                let folder = path.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(|| err("unknownRepo", "that repository has no folder name"))?;
                Ok(LocalRepo { id, origin: local_origin(&git, &path), folder })
            })
            .collect()
    })
    .await
}

/// One workspace repository on a server: where it is looked for, how that was decided, and what is there.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoRow {
    repo_id: String,
    /// The key the folder is saved under (`servers.list[].repoPaths`).
    key: String,
    /// `<root>/<folder name>`; `None` when the folder name cannot be used there.
    default_path: Option<String>,
    #[serde(flatten)]
    state: RepoState,
}

#[tauri::command]
pub async fn servers_repos(app: AppHandle, state: State<'_, ServersState>, id: String, repo_ids: Vec<String>) -> Res<Vec<RepoRow>> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry.cfg(&id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let locals = local_repos(&app, &repo_ids).await?;
    blocking(move || {
        // a repository whose name cannot be used and has no mapping is shown as missing, with the reason in its path
        let mut rows: Vec<(String, String, Option<String>, Option<RepoSpec>)> = Vec::new();
        for l in &locals {
            let resolved = resolve_repo_path(&cfg, l.origin.as_deref(), &l.folder);
            let key = intely_servers::repo_key(l.origin.as_deref(), &l.folder);
            let spec = resolved.map(|r| RepoSpec { name: l.folder.clone(), path: r.path, mapped: r.mapped });
            rows.push((l.id.clone(), key, default_path(&cfg.root, &l.folder), spec));
        }
        let specs: Vec<RepoSpec> = rows.iter().filter_map(|r| r.3.clone()).collect();
        let mut states = repo_states_at(registry.ssh(), &cfg, &specs).map_err(|e| err("ssh", e.to_string()))?.into_iter();
        Ok(rows
            .into_iter()
            .zip(&locals)
            .map(|((repo_id, key, default_path, spec), l)| {
                let state = match spec {
                    Some(_) => states.next().unwrap_or_default(),
                    None => RepoState { name: l.folder.clone(), path: String::new(), ..RepoState::default() },
                };
                RepoRow { repo_id, key, default_path, state }
            })
            .collect())
    })
    .await
}

/// The candidates for one repository on the server (a search result; nothing is saved).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundRow {
    repo_id: String,
    key: String,
    candidates: Vec<FoundRepo>,
}

/// Looks for the repositories on the server (one bounded read-only command) and matches them to the workspace repositories by origin.
#[tauri::command]
pub async fn servers_find_repos(app: AppHandle, state: State<'_, ServersState>, id: String, repo_ids: Vec<String>) -> Res<Vec<FoundRow>> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry.cfg(&id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let locals = local_repos(&app, &repo_ids).await?;
    blocking(move || {
        let found = find_repos(registry.ssh(), &cfg).map_err(|e| err("ssh", e.to_string()))?;
        Ok(locals
            .into_iter()
            .map(|l| {
                let candidates = candidates_for(&Wanted { id: l.id.clone(), folder: l.folder.clone(), origin: l.origin.clone() }, &found);
                FoundRow { key: intely_servers::repo_key(l.origin.as_deref(), &l.folder), repo_id: l.id, candidates }
            })
            .collect())
    })
    .await
}

/// Saves (`path`) or removes (`None`) the folder of one repository on a server, after the person confirmed it.
#[tauri::command]
pub async fn servers_set_repo_path(state: State<'_, ServersState>, id: String, key: String, path: Option<String>) -> Res<ServerCfg> {
    let store = state_store(&state)?.clone();
    let _guard = lock(&state.list_lock);
    let mut list = read_list(&store);
    let slot = list.iter_mut().find(|s| s.id == id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let mut next = slot.clone();
    match path.as_deref().map(str::trim) {
        Some(p) if !p.is_empty() => {
            // (checked first: the clean-up below only removes `.`, `//` and a trailing `/`)
            intely_servers::cfg::validate_repo_path(p).map_err(|e| err("invalidServer", e.to_string()))?;
            next.repo_paths.insert(key, intely_servers::canonical_path(p));
        }
        _ => {
            next.repo_paths.remove(&key);
        }
    }
    next.validate().map_err(|e| err("invalidServer", e.to_string()))?;
    *slot = next.clone();
    write_list(&store, &list, &[])?;
    Ok(next)
}

/// The URL a local repository was cloned from, without credentials in it; the server clones it with its own.
fn origin_of(git: &Path, repo: &Path) -> Res<String> {
    let out = intely_core::exec::hardened_git(git).arg("-C").arg(repo).args(["remote", "get-url", "origin"]).env("GIT_TERMINAL_PROMPT", "0").output().map_err(|e| err("git", e.to_string()))?;
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || url.is_empty() {
        return Err(err("noOrigin", "that repository has no remote called origin to clone from"));
    }
    // the credentials in front of the host are dropped
    let url = match url.strip_prefix("https://").and_then(|rest| rest.split_once('@').filter(|(auth, _)| !auth.contains('/'))) {
        Some((_, rest)) => format!("https://{rest}"),
        None => url,
    };
    validate_git_url(&url).map_err(|m| err("badOrigin", format!("the origin of that repository cannot be cloned on a server: {m}")))?;
    Ok(url)
}

#[tauri::command]
pub async fn servers_clone(app: AppHandle, state: State<'_, ServersState>, id: String, repo_id: String) -> Res<()> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry.cfg(&id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let local = local_repos(&app, std::slice::from_ref(&repo_id)).await?.into_iter().next().ok_or_else(|| err("unknownRepo", "unknown repository"))?;
    let path = engine_repo_path(&app, &repo_id).await?;
    // (into the folder mapped for it, otherwise `<root>/<folder name>`)
    let dest = resolve_repo_path(&cfg, local.origin.as_deref(), &local.folder).ok_or_else(|| err("remoteRepoName", "that folder name cannot be used on a server; set a folder for it first"))?.path;
    blocking(move || {
        let url = origin_of(&intely_core::exec::pinned_git_path(), &path)?;
        clone_repo_at(registry.ssh(), &cfg, &local.folder, &dest, &url).map_err(|e| err("clone", e.to_string()))
    })
    .await
}

async fn engine_repo_path(app: &AppHandle, repo_id: &str) -> Res<PathBuf> {
    let engine = app.state::<EngineSlot>();
    let all = repos(&engine).await?;
    all.iter().find(|r| r.id == repo_id).map(|r| r.path.clone()).ok_or_else(|| err("unknownRepo", format!("unknown repository {repo_id}")))
}

// ---- the sign-in of a server (Settings > Servers > the wizard and the recovery actions of the card) --------------------------------------------

fn merr(e: ManageError) -> EngineError {
    let x = EngineError::new(e.code, e.message);
    match e.hint {
        Some(h) => x.with_detail(h),
        None => x,
    }
}

fn server_cfg(state: &ServersState, id: &str) -> Res<ServerCfg> {
    state.registry.cfg(id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))
}

/// Changes one saved entry (validated, under the list lock) and returns it.
fn update_cfg(state: &ServersState, id: &str, f: impl FnOnce(&mut ServerCfg)) -> Res<ServerCfg> {
    let store = state_store(state)?.clone();
    let _guard = lock(&state.list_lock);
    let mut list = read_list(&store);
    let slot = list.iter_mut().find(|s| s.id == id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let mut next = slot.clone();
    f(&mut next);
    next.validate().map_err(|e| err("invalidServer", e.to_string()))?;
    *slot = next.clone();
    write_list(&store, &list, &[])?;
    Ok(next)
}

fn passwords_supported() -> Res<()> {
    if signin::capabilities().passwords {
        Ok(())
    } else {
        Err(err("unsupported", "A password login is not available on this system: use a key (the wizard shows the command that installs it from your own terminal)."))
    }
}

/// What can be done without ssh or a process: pure.
#[tauri::command]
pub async fn servers_capabilities() -> Res<signin::Capabilities> {
    Ok(signin::capabilities())
}

/// The private keys in `~/.ssh` and whether an agent is set. Reads the folder listing and the first line of each file; starts nothing.
#[tauri::command]
pub async fn servers_detect_keys(state: State<'_, ServersState>) -> Res<signin::DetectedKeys> {
    let home = state.manage.paths.home.clone();
    let agent = std::env::var_os("SSH_AUTH_SOCK").is_some_and(|v| !v.is_empty());
    blocking(move || Ok(signin::detect_keys(home.as_deref(), agent))).await
}

/// Step "Host key": what the server offers, with fingerprint and randomart, and what is saved. Changes nothing and sends no credential.
#[tauri::command]
pub async fn servers_hostkey_scan(state: State<'_, ServersState>, host: String, port: u16) -> Res<signin::HostKeyReport> {
    network_allowed()?;
    let m = state.manage.clone();
    blocking(move || m.with_ctx(|ctx| signin::hostkey_scan(ctx, &host, port)).map_err(merr)).await
}

/// The explicit Trust click: saves the key with exactly this fingerprint in the app's own known_hosts file. A changed key is refused.
#[tauri::command]
pub async fn servers_hostkey_trust(app: AppHandle, state: State<'_, ServersState>, host: String, port: u16, fingerprint: String) -> Res<()> {
    network_allowed()?;
    let m = state.manage.clone();
    blocking(move || m.with_ctx(|ctx| signin::hostkey_trust(ctx, &host, port, &fingerprint)).map_err(merr)).await?;
    emit_changed(&app, "");
    Ok(())
}

/// Removes the saved key of a host from the app's own file, after the person typed the host. The user's own known_hosts is never edited.
#[tauri::command]
pub async fn servers_hostkey_forget(app: AppHandle, state: State<'_, ServersState>, host: String, port: u16, typed: String) -> Res<Vec<String>> {
    network_allowed()?;
    let m = state.manage.clone();
    let gone = blocking(move || m.with_ctx(|ctx| signin::hostkey_forget(ctx, &host, port, &typed)).map_err(merr)).await?;
    emit_changed(&app, "");
    Ok(gone)
}

/// Makes an ed25519 key for this server (the state folder, or `~/.ssh` when asked) and records its path as the entry's `identityFile`.
#[tauri::command]
pub async fn servers_keygen(app: AppHandle, state: State<'_, ServersState>, id: String, in_ssh_dir: bool) -> Res<signin::GeneratedKey> {
    network_allowed()?;
    server_cfg(&state, &id)?;
    let (m, kid) = (state.manage.clone(), id.clone());
    let key = blocking(move || m.with_ctx(|ctx| signin::keygen(ctx, &kid, in_ssh_dir)).map_err(merr)).await?;
    let path = key.path.clone();
    if let Err(e) = update_cfg(&state, &id, move |c| c.identity_file = Some(path)) {
        // the entry could not take the key: the key is not left behind
        let m = state.manage.clone();
        let _ = blocking(move || {
            signin::remove_generated_key(&m.paths.keys_dir, &id);
            Ok(())
        })
        .await;
        return Err(e);
    }
    emit_changed(&app, &id);
    Ok(key)
}

/// Installs the entry's public key on the server with the ONE-TIME password: one attempt through askpass, never retried, never saved.
#[tauri::command]
pub async fn servers_key_install(state: State<'_, ServersState>, id: String, password: String) -> Res<()> {
    network_allowed()?;
    passwords_supported()?;
    let cfg = server_cfg(&state, &id)?;
    let pw = Password::new(password).map_err(|e| err("invalidPassword", e.detail))?;
    let registry = state.registry();
    blocking(move || signin::key_install(registry.ssh(), &cfg, &pw).map(|_| ()).map_err(merr)).await
}

/// The command for the person's own terminal that installs the entry's public key. Pure.
#[tauri::command]
pub async fn servers_install_command(state: State<'_, ServersState>, id: String) -> Res<String> {
    let cfg = server_cfg(&state, &id)?;
    signin::install_command(&cfg).map_err(merr)
}

/// Signs in the entry's own way in one connection and says what the card shows; the answer is also the card's last known status.
#[tauri::command]
pub async fn servers_verify(app: AppHandle, state: State<'_, ServersState>, id: String) -> Res<signin::VerifyReport> {
    network_allowed()?;
    let cfg = server_cfg(&state, &id)?;
    let registry = state.registry();
    let report = blocking(move || {
        let report = signin::verify(registry.ssh(), &cfg);
        // a good login is followed by the usual look at the server (system, Node, Claude Code, git ...); a bad one is the status
        let status = if report.ok {
            probe(registry.ssh(), &cfg, registry.app_version())
        } else {
            ServerStatus { reachable: false, error: Some(intely_servers::StatusError { code: report.code.clone().unwrap_or_else(|| "other".into()), message: report.message.clone().unwrap_or_default(), hint: report.hint.clone() }), ..Default::default() }
        };
        registry.set_status(&cfg.id, status.clone());
        emit_status(&app, &cfg.id, &status);
        Ok(report)
    })
    .await?;
    Ok(report)
}

/// ONE login attempt with the password. When it works the password is saved in the OS vault (`servers/<id>/password`), the entry becomes a password
/// login and "Needs sign-in" is cleared; when it does not, nothing changes (and nothing is tried again). The report says what happened.
#[tauri::command]
pub async fn servers_password_set(app: AppHandle, state: State<'_, ServersState>, id: String, password: String) -> Res<signin::VerifyReport> {
    network_allowed()?;
    passwords_supported()?;
    let cfg = server_cfg(&state, &id)?;
    let pw = Password::new(password).map_err(|e| err("invalidPassword", e.detail))?;
    let m = state.manage.clone();
    // a password that cannot be kept is not asked for: the keychain is refused or missing, so it would be gone with the next start
    if let Some(s) = m.secrets.as_ref() {
        let h = s.health();
        if h.degraded {
            return Err(err("keychainUnavailable", h.message.unwrap_or_else(|| "The system keychain is not available, so a password could not be remembered.".into())));
        }
    }
    let attempt = ServerCfg { auth: AuthMode::Password, ..cfg };
    attempt.validate().map_err(|e| err("invalidServer", e.to_string()))?;
    let registry = state.registry();
    let (m2, attempt2) = (m.clone(), attempt.clone());
    let report = blocking(move || {
        let report = signin::password_check(registry.ssh(), &attempt2, &pw);
        if report.ok {
            // (the first failing keychain call makes the store fall back to memory and still answers Ok: `remember_password` looks again, and a
            // password that would live only in memory is refused and taken out again, so the entry stays as it was)
            intely_servers::auth::remember_password(&*m2.vault, &attempt2.id, &pw)
                .map_err(|_| err("keychain", "The login worked, but the password could not be saved in the system keychain, so it was not remembered. Nothing was changed."))?;
        }
        Ok(report)
    })
    .await?;
    if report.ok {
        let id2 = id.clone();
        if let Err(e) = update_cfg(&state, &id, |c| c.auth = AuthMode::Password) {
            let m = state.manage.clone();
            let _ = blocking(move || {
                let _ = m.vault.remove(&password_key(&id2));
                Ok(())
            })
            .await;
            return Err(e);
        }
        m.creds.flags().set(&id, false);
        state.registry.forget(&id);
        emit_changed(&app, &id);
    }
    Ok(report)
}

/// "Switch to key": the saved password is deleted, the entry is a key login again and "Needs sign-in" is cleared. Never starts ssh.
#[tauri::command]
pub async fn servers_switch_to_key(app: AppHandle, state: State<'_, ServersState>, agents: State<'_, AgentSlot>, id: String) -> Res<()> {
    server_cfg(&state, &id)?;
    // (the connection that was opened with the password is closed with the sessions of idle runs; runs that work or wait keep the server)
    let (host, rid) = (agents.host().clone(), id.clone());
    blocking(move || host.release_server(&rid)).await?;
    update_cfg(&state, &id, |c| c.auth = AuthMode::Key)?;
    let (m, rid) = (state.manage.clone(), id.clone());
    let deleted = blocking(move || {
        Ok(intely_servers::auth::forget_password(&*m.vault, m.creds.flags(), &rid))
    })
    .await?;
    state.registry.forget(&id);
    emit_changed(&app, &id);
    deleted.map_err(|_| err("keychainDelete", KEYCHAIN_DELETE_FAILED))?;
    Ok(())
}

/// A jail (INTELY_READONLY / INTELY_E2E) allows no connection to a server: the view and the transfer are refused before any ssh starts.
fn network_allowed() -> Res<()> {
    let jail = intely_core::jail::Jail::global();
    match jail.mode() {
        intely_core::jail::Mode::Off => Ok(()),
        intely_core::jail::Mode::ReadOnly => Err(err(intely_core::jail::READ_ONLY, "read-only mode (INTELY_READONLY): no connection to a server is made")),
        intely_core::jail::Mode::E2e => Err(err(intely_core::jail::TEST_JAIL, "test jail (INTELY_E2E): no connection to a server is made")),
    }
}

/// Where one workspace repository is on one server: the server's entry, the folder as the settings resolve it, and the local copy.
struct Target {
    cfg: ServerCfg,
    path: String,
    local: intely_servers::transfer::LocalRepo,
}

async fn target(app: &AppHandle, state: &ServersState, id: &str, repo_id: &str) -> Res<Target> {
    let cfg = state.registry.cfg(id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let l = local_repos(app, std::slice::from_ref(&repo_id.to_string())).await?.into_iter().next().ok_or_else(|| err("unknownRepo", "unknown repository"))?;
    let path = resolve_repo_path(&cfg, l.origin.as_deref(), &l.folder).ok_or_else(|| err("remoteRepoName", "that folder name cannot be used on a server; set a folder for it first"))?.path;
    let local_path = engine_repo_path(app, repo_id).await?;
    Ok(Target { cfg, path, local: intely_servers::transfer::LocalRepo { path: local_path, origin: l.origin } })
}

/// The read-only view of a repository's working copy on a server (one bounded `git status` over the shared connection).
#[tauri::command]
pub async fn servers_changes(app: AppHandle, state: State<'_, ServersState>, id: String, repo_id: String) -> Res<intely_servers::ServerChanges> {
    network_allowed()?;
    let t = target(&app, &state, &id, &repo_id).await?;
    let registry = state.registry();
    blocking(move || intely_servers::server_changes(registry.ssh(), &t.cfg, &t.path).map_err(|e| err("ssh", e.to_string()))).await
}

/// Both sides of one changed file on a server, for the diff viewer (nothing is written anywhere).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn servers_file(app: AppHandle, state: State<'_, ServersState>, id: String, repo_id: String, file: String, orig_path: Option<String>, untracked: bool, reveal: bool) -> Res<intely_core::FileContents> {
    network_allowed()?;
    let t = target(&app, &state, &id, &repo_id).await?;
    let registry = state.registry();
    blocking(move || intely_servers::server_file(registry.ssh(), &t.cfg, &t.path, &file, orig_path.as_deref(), untracked, reveal).map_err(|e| err("ssh", e.to_string()))).await
}

/// A run of this server that works or waits for you in this repository now.
fn server_busy(host: &intely_agent_host::AgentHost, id: &str, repo_id: &str) -> bool {
    host.list().iter().any(|s| s.location.as_deref() == Some(id) && matches!(s.status, RunStatus::Running | RunStatus::NeedsYou) && s.repo_ids.iter().any(|r| r == repo_id))
}

/// What the confirmation dialog of a transfer shows: the files, the counts and every reason it cannot happen. Changes nothing.
#[tauri::command]
pub async fn servers_transfer_plan(app: AppHandle, state: State<'_, ServersState>, agents: State<'_, AgentSlot>, id: String, repo_id: String, direction: intely_servers::transfer::Direction) -> Res<intely_servers::transfer::TransferPlan> {
    network_allowed()?;
    let t = target(&app, &state, &id, &repo_id).await?;
    let busy = server_busy(agents.host(), &id, &repo_id);
    let registry = state.registry();
    blocking(move || intely_servers::transfer::plan(direction, registry.ssh(), &t.cfg, &t.path, &t.local, &intely_core::jail::Jail::global(), busy)).await
}

/// "Bring changes here": only ever called by the button, after the person confirmed the plan.
#[tauri::command]
pub async fn servers_transfer_bring(app: AppHandle, state: State<'_, ServersState>, id: String, repo_id: String, on_top: bool, plan_id: String, accept_risky: bool) -> Res<intely_servers::transfer::Applied> {
    network_allowed()?;
    let t = target(&app, &state, &id, &repo_id).await?;
    let registry = state.registry();
    blocking(move || intely_servers::transfer::bring_changes(registry.ssh(), &t.cfg, &t.path, &t.local, &intely_core::jail::Jail::global(), on_top, &plan_id, accept_risky)).await
}

/// "Send my changes there": refused while a run of that server works in the repository.
#[tauri::command]
pub async fn servers_transfer_send(app: AppHandle, state: State<'_, ServersState>, agents: State<'_, AgentSlot>, id: String, repo_id: String, on_top: bool, plan_id: String, accept_risky: bool) -> Res<intely_servers::transfer::Applied> {
    network_allowed()?;
    let t = target(&app, &state, &id, &repo_id).await?;
    let host = agents.host().clone();
    let registry = state.registry();
    // (asked again by the transfer itself right before it sends, with the folder locked against runs that start here)
    blocking(move || intely_servers::transfer::send_changes(registry.ssh(), &t.cfg, &t.path, &t.local, &intely_core::jail::Jail::global(), on_top, &plan_id, accept_risky, &|| server_busy(&host, &id, &repo_id))).await
}

#[tauri::command]
pub async fn servers_ssh_command(state: State<'_, ServersState>, id: String) -> Res<String> {
    let cfg = state.registry.cfg(&id).ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    Ok(match cfg.port {
        Some(p) => format!("ssh -p {p} {}", cfg.destination),
        None => format!("ssh {}", cfg.destination),
    })
}

// ---- the Servers console: machine health, update, uninstall (a person's clicks; see `intely_servers::manage`) ----------------------------

/// The runs of this IDE that work or wait for you on a server, counted again every time it is called (the update and the uninstall ask twice).
fn busy_counter(agents: &AgentSlot, id: &str) -> impl Fn() -> u32 + Send + 'static {
    let host = agents.host().clone();
    let id = id.to_string();
    move || {
        // runs that work or wait, and runs that are starting (marked, not registered yet)
        let live = host
            .list()
            .iter()
            .filter(|s| {
                s.location.as_deref() == Some(id.as_str())
                    && matches!(s.status, RunStatus::Running | RunStatus::NeedsYou)
            })
            .count();
        (live + intely_servers::repolock::starting_on(&id)) as u32
    }
}

/// One action at a time per server: setup, update, rollback and uninstall share the slot. Holding it also marks the server in the registry, so that
/// no run starts there until the action is over (the agent host refuses with `serverMaintenance`).
fn begin_op(state: &ServersState, id: &str) -> Res<()> {
    let mut ops = lock(&state.setups);
    let busy = || err("setupBusy", "another action on this server (set up, update or uninstall) is already running");
    if ops.contains_key(id) {
        return Err(busy());
    }
    let mark = state.registry.hold(id).ok_or_else(busy)?;
    ops.insert(id.to_string(), mark);
    Ok(())
}

/// A set-up (like an update) only runs on a server that none of this IDE's runs use.
fn refuse_while_busy(running: u32, what: &str) -> Res<()> {
    if running > 0 {
        return Err(err("busy", format!("{running} run(s) of this IDE use the server; the {what} waits until they are finished")));
    }
    Ok(())
}

fn end_op(state: &ServersState, id: &str) {
    lock(&state.setups).remove(id);
}

/// The audit error as the screen needs it: a damaged record has a code of its own, which has a button.
fn audit_err(e: intely_servers::manage::AuditError) -> EngineError {
    let code = if matches!(e, intely_servers::manage::AuditError::Damaged(_)) { "auditDamaged" } else { "audit" };
    err(code, e.to_string())
}

/// The IDE's own files, staged when this is a development build; `true` = a temporary folder to remove afterwards.
fn resources_for(data_dir: &Path, id: &str) -> Res<(PathBuf, bool)> {
    stage_resources(data_dir, id)
        .map_err(|e| err("stage", format!("cannot prepare the IDE's files: {e}")))
}

/// The address the health samples belong to: another destination or port is another machine.
fn health_key(cfg: &ServerCfg) -> String {
    format!("{}|{:?}", cfg.destination, cfg.port)
}

/// After an update, a rollback or an uninstall what is known of the server is another picture: look again and tell the windows.
fn refresh_status(app: &AppHandle, registry: &ServerRegistry, cfg: &ServerCfg) {
    let status = probe(registry.ssh(), cfg, registry.app_version());
    registry.set_status(&cfg.id, status.clone());
    emit_status(app, &cfg.id, &status);
}

/// Says to the poller whether a card of this server is on screen. The Rust side decides whether anything is read: a hidden card, a server that
/// needs sign-in, a changed host key and an unreachable server are never asked.
#[tauri::command]
pub async fn servers_health_visible(
    state: State<'_, ServersState>,
    console: State<'_, super::servers_console::ConsoleState>,
    id: String,
    visible: bool,
) -> Res<super::servers_console::HealthView> {
    network_allowed()?;
    let cfg = state
        .registry
        .cfg(&id)
        .ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    Ok(console.set_visible(&id, &health_key(&cfg), visible))
}

/// One poll step: reads only when the poller says so (`force` is the person's Retry); otherwise answers with what it has.
#[tauri::command]
pub async fn servers_health_poll(
    state: State<'_, ServersState>,
    console: State<'_, super::servers_console::ConsoleState>,
    id: String,
    force: bool,
) -> Res<super::servers_console::HealthView> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry
        .cfg(&id)
        .ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let key = health_key(&cfg);
    match console.begin_poll(&id, &key, force, registry.cached(&id).as_ref()) {
        super::servers_console::Step::Skip(v) => Ok(*v),
        super::servers_console::Step::Read => {
            // (a failed task is a failed read too: the "reading" flag must always be released, or this server would never be asked again)
            let result = match blocking(move || {
                Ok(intely_servers::manage::read_health(
                    registry.ssh(),
                    &cfg,
                    super::servers_console::now_ms(),
                ))
            })
            .await
            {
                Ok(r) => r,
                Err(e) => Err(intely_servers::manage::HealthFailure::Script { code: -1, tail: e.message }),
            };
            Ok(console.finish_poll(&id, &key, result))
        }
    }
}

/// What an update would do on this server (read-only).
#[tauri::command]
pub async fn servers_update_plan(
    state: State<'_, ServersState>,
    agents: State<'_, AgentSlot>,
    id: String,
) -> Res<intely_servers::manage::UpdatePlan> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry
        .cfg(&id)
        .ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let (running, data_dir) = (running_on(&agents, &id), agents.data_dir().to_path_buf());
    blocking(move || {
        let (dir, temp) = resources_for(&data_dir, &cfg.id)?;
        let opts = intely_servers::manage::UpdateOptions {
            resources_dir: dir.clone(),
            app_version: registry.app_version().to_string(),
        };
        let plan = intely_servers::manage::update_plan(registry.ssh(), &cfg, &opts, running);
        if temp {
            let _ = std::fs::remove_dir_all(&dir);
        }
        plan.map_err(|e| err(e.code, e.message))
    })
    .await
}

/// Runs the update the person confirmed (`plan_id` from the plan they saw). Progress goes out as `servers:update {id, step, state, message}`.
#[tauri::command]
pub async fn servers_update_apply(
    app: AppHandle,
    state: State<'_, ServersState>,
    console: State<'_, super::servers_console::ConsoleState>,
    agents: State<'_, AgentSlot>,
    id: String,
    plan_id: String,
) -> Res<intely_servers::manage::UpdateOutcome> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry
        .cfg(&id)
        .ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    begin_op(&state, &id)?;
    let (busy, data_dir) = (busy_counter(&agents, &id), agents.data_dir().to_path_buf());
    let audit = console.audit(&data_dir);
    let result = blocking(move || {
        let version = registry.app_version().to_string();
        let detail = format!("to-{version}");
        let event = intely_servers::manage::audit_event::UPDATE;
        let (dir, temp) = resources_for(&data_dir, &cfg.id)?;
        let outcome = (|| {
            audit.append(super::servers_console::now_ms(), event, &cfg.id, &detail, "started").map_err(audit_err)?;
            let emit = |e: intely_servers::manage::UpdateEvent| {
                let _ = app.emit("servers:update", serde_json::json!({ "id": cfg.id, "step": e.step, "state": e.state, "message": e.message }));
            };
            let opts = intely_servers::manage::UpdateOptions { resources_dir: dir.clone(), app_version: version.clone() };
            let r = intely_servers::manage::update_apply(registry.ssh(), &cfg, &opts, &plan_id, &busy, &emit);
            let end = match &r {
                Ok(_) => "ok".to_string(),
                Err(e) => format!("failed:{}", e.code),
            };
            let _ = audit.append(super::servers_console::now_ms(), event, &cfg.id, &detail, &end);
            r.map_err(|e| err(e.code, if e.rolled_back { format!("{} The server runs the version it ran before.", e.message) } else { e.message }))
        })();
        if temp {
            let _ = std::fs::remove_dir_all(&dir);
        }
        refresh_status(&app, &registry, &cfg);
        outcome
    })
    .await;
    end_op(&state, &id);
    result
}

/// Goes back to the previous version of the agent files (the rollback copy the last update kept). Idle only.
#[tauri::command]
pub async fn servers_update_rollback(
    app: AppHandle,
    state: State<'_, ServersState>,
    console: State<'_, super::servers_console::ConsoleState>,
    agents: State<'_, AgentSlot>,
    id: String,
) -> Res<String> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry
        .cfg(&id)
        .ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    begin_op(&state, &id)?;
    let (busy, data_dir) = (busy_counter(&agents, &id), agents.data_dir().to_path_buf());
    let audit = console.audit(&data_dir);
    let result = blocking(move || {
        let event = intely_servers::manage::audit_event::ROLLBACK;
        audit
            .append(
                super::servers_console::now_ms(),
                event,
                &cfg.id,
                "to-previous",
                "started",
            )
            .map_err(audit_err)?;
        let r = intely_servers::manage::update_rollback(registry.ssh(), &cfg, &busy);
        let end = match &r {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("failed:{}", e.code),
        };
        let _ = audit.append(
            super::servers_console::now_ms(),
            event,
            &cfg.id,
            "to-previous",
            &end,
        );
        refresh_status(&app, &registry, &cfg);
        r.map_err(|e| err(e.code, e.message))
    })
    .await;
    end_op(&state, &id);
    result
}

/// What an uninstall would remove (read-only), with a one-time confirmation code for the next step.
#[tauri::command]
pub async fn servers_uninstall_plan(
    state: State<'_, ServersState>,
    console: State<'_, super::servers_console::ConsoleState>,
    agents: State<'_, AgentSlot>,
    id: String,
) -> Res<intely_servers::manage::UninstallPlan> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry
        .cfg(&id)
        .ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    let (running, pending) = (running_on(&agents, &id), console.pending.clone());
    blocking(move || {
        intely_servers::manage::uninstall_plan(
            registry.ssh(),
            &cfg,
            running,
            &pending,
            super::servers_console::now_ms(),
        )
        .map_err(|e| err(e.code, e.message))
    })
    .await
}

/// The destructive step. Needs the plan's code, the server's name typed exactly and a real click (`trusted` is the event's `isTrusted`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn servers_uninstall_run(
    app: AppHandle,
    state: State<'_, ServersState>,
    console: State<'_, super::servers_console::ConsoleState>,
    agents: State<'_, AgentSlot>,
    id: String,
    nonce: String,
    typed_name: String,
    include_claude_state: bool,
    trusted: bool,
) -> Res<intely_servers::manage::UninstallOutcome> {
    network_allowed()?;
    let registry = state.registry();
    let cfg = registry
        .cfg(&id)
        .ok_or_else(|| err("unknownServer", "this server is not in the list any more"))?;
    begin_op(&state, &id)?;
    let (busy, pending, data_dir) = (
        busy_counter(&agents, &id),
        console.pending.clone(),
        agents.data_dir().to_path_buf(),
    );
    let audit = console.audit(&data_dir);
    let result = blocking(move || {
        let req = intely_servers::manage::UninstallRequest {
            nonce,
            typed_name,
            include_claude_state,
            trusted_gesture: trusted,
        };
        let r = intely_servers::manage::uninstall_run(
            registry.ssh(),
            &cfg,
            &pending,
            &audit,
            &req,
            &busy,
            super::servers_console::now_ms(),
        );
        // what is known of the server is another picture after an attempt too: a removal that stopped half way left half of it
        refresh_status(&app, &registry, &cfg);
        r.map_err(|e| err(e.code, e.message))
    })
    .await;
    end_op(&state, &id);
    result
}

/// Whether the record of changes to servers (`servers-audit.jsonl`) is intact.
#[tauri::command]
pub async fn servers_audit_status(
    console: State<'_, super::servers_console::ConsoleState>,
    agents: State<'_, AgentSlot>,
) -> Res<super::servers_console::AuditView> {
    let audit = console.audit(agents.data_dir());
    blocking(move || Ok(super::servers_console::audit_view(&audit))).await
}

/// Sets a damaged record aside (the old file is kept, renamed) and starts a new chain. Only a person's click, and only when it is damaged.
#[tauri::command]
pub async fn servers_audit_reset(
    console: State<'_, super::servers_console::ConsoleState>,
    agents: State<'_, AgentSlot>,
    trusted: bool,
) -> Res<super::servers_console::AuditView> {
    if !trusted {
        return Err(err("gesture", "the damaged record is only set aside by a click of yours in the app"));
    }
    let audit = console.audit(agents.data_dir());
    blocking(move || {
        audit
            .quarantine_if_damaged(super::servers_console::now_ms())
            .map_err(audit_err)?
            .ok_or_else(|| err("auditIntact", "the record of changes is not damaged; nothing was set aside"))?;
        Ok(super::servers_console::audit_view(&audit))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_up_is_refused_while_a_run_uses_the_server() {
        assert!(refuse_while_busy(0, "set up").is_ok());
        let e = refuse_while_busy(2, "set up").unwrap_err();
        assert_eq!(e.code, "busy");
        assert!(
            e.message.contains("2 run(s)") && e.message.contains("set up"),
            "{}",
            e.message
        );
    }

    #[test]
    fn the_control_path_fits_a_unix_socket() {
        let dir = control_dir();
        // ssh appends `/` and a 40-character hash
        assert!(dir.to_string_lossy().len() + 41 < 104, "{}", dir.display());
    }

    #[cfg(unix)]
    #[test]
    fn the_control_folder_is_private_to_us_or_there_is_none() {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let dir = control_dir();
        if !dir.as_os_str().is_empty() {
            let m = std::fs::symlink_metadata(&dir).unwrap();
            assert!(m.is_dir() && m.mode() & 0o077 == 0, "{}", dir.display());
        }
    }

    fn req(json: &str) -> SaveRequest {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_form_that_does_not_know_the_new_fields_keeps_them() {
        let old = ServerCfg { id: "big".into(), name: "Big".into(), destination: "dev@big.example.com".into(), port: Some(22), auth: AuthMode::Password, identity_file: Some("/s/k/id".into()), max_jobs: Some(4), health_poll: Some(60), sandbox: true, ..Default::default() };
        let r = req(r#"{"id":"big","name":" Big 2 ","destination":"dev@big.example.com","port":22}"#);
        let e = entry_from(&r, "big", Some(&old)).unwrap();
        assert_eq!((e.name.as_str(), e.auth, e.identity_file.as_deref(), e.max_jobs, e.health_poll, e.sandbox), ("Big 2", AuthMode::Password, Some("/s/k/id"), Some(4), Some(60), true));
        // an empty identity file removes it; repeating the entry's auth is fine; changing it is refused
        let e = entry_from(&req(r#"{"id":"big","name":"B","destination":"dev@big.example.com","port":22,"identityFile":"","auth":"password"}"#), "big", Some(&old)).unwrap();
        assert!(e.identity_file.is_none());
        assert_eq!(entry_from(&req(r#"{"id":"big","name":"B","destination":"dev@h","auth":"key"}"#), "big", Some(&old)).unwrap_err().code, "authChange");
        assert_eq!(entry_from(&req(r#"{"name":"B","destination":"dev@h","auth":"password"}"#), "x", None).unwrap_err().code, "authChange");
        // a request can never carry a password: the field does not exist, and an unknown one is ignored
        let e = entry_from(&req(r#"{"name":"B","destination":"dev@h","password":"hunter2"}"#), "x", None).unwrap();
        assert!(!serde_json::to_string(&e).unwrap().contains("hunter2"));
    }

    #[test]
    fn a_new_id_avoids_every_id_in_the_settings() {
        let taken: HashSet<String> = ["build", "build-2", "Not Valid"].iter().map(|s| s.to_string()).collect();
        assert_eq!(new_id("Build", &taken), "build-3");
        assert_eq!(new_id("Other", &taken), "other");
        // truncated to 32 characters with the suffix included
        let long = "x".repeat(40);
        let taken: HashSet<String> = [slug_from_name(&long)].into_iter().collect();
        let id = new_id(&long, &taken);
        assert!(id.len() <= 32 && !taken.contains(&id), "{id}");
    }

    #[test]
    fn a_default_request_gets_the_defaults() {
        let r: SaveRequest = serde_json::from_str(r#"{"name":"Build","destination":"dev@build1"}"#).unwrap();
        assert!(r.id.is_none() && r.root == "~/work" && r.max_agents == 4 && r.enabled && r.port.is_none());
    }
}
