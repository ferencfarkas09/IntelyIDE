//! Host configuration and the environment hygiene around the sidecar (providers-plan 4.2, 5.5).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use intely_agent_core::delegates::DelegateResolver;
use intely_agent_core::mcp::{McpRulesSupplier, McpScrubSupplier, McpSupplier};
use intely_agent_core::peer::PeerMode;
use intely_agent_core::providers::Effort;
use intely_agent_gate::{CancelPlan, GateConfig, Limits, LimitsSupplier};

use crate::roles::RoleDef;
use crate::run::RepoRef;

/// Supplies the login-shell environment at the moment it is needed (it resolves asynchronously after startup).
pub type EnvSupplier = Arc<dyn Fn() -> HashMap<String, String> + Send + Sync>;

/// Finds a role by name for a run on `repos`: the Roles layer's files and overlay. `None` falls back to the built-ins.
pub type RoleResolver = Arc<dyn Fn(&str, &[RepoRef]) -> Option<RoleDef> + Send + Sync>;

/// What the Auto lead runs with, read from Settings > Roles ("Auto run") at every start. Already resolved: the model is an id
/// and the effort is what that model can do (`None` for Haiku).
#[derive(Debug, Clone, PartialEq)]
pub struct AgentDefaults {
    /// Resolved model id of the lead (`agents.defaultModel`, default Sonnet 5.5).
    pub model: String,
    /// `agents.defaultEffort` (default medium; `max` is refused).
    pub effort: Option<Effort>,
    /// Most `Agent` calls per run (`agents.delegationCap`, 1..=40, default 12).
    pub delegation_cap: u32,
    /// Spend cap of the whole session (`agents.maxBudgetUsd`); `None` = no money cap, the turn ceilings still apply.
    pub max_budget_usd: Option<f64>,
    /// Kill switch `agents.auto.enabled` (default on): off = New run uses the role picker.
    pub auto_enabled: bool,
    /// Kill switch `agents.delegation.enabled` (default on): off = Auto runs as one agent.
    pub delegation_enabled: bool,
    /// `agents.peerMessages` (default `ask`): whether the runs of one person may message each other (docs/peer-runs.md).
    pub peer_messages: PeerMode,
    /// `agents.tokenHabits` (default off): a Claude run gets the token-saving habits in its prompt (docs/token-saver.md).
    pub token_habits: bool,
}

impl Default for AgentDefaults {
    fn default() -> Self {
        Self { model: "claude-sonnet-5-5".into(), effort: Some(Effort::Medium), delegation_cap: 12, max_budget_usd: None, auto_enabled: true, delegation_enabled: true, peer_messages: PeerMode::Ask, token_habits: false }
    }
}

impl AgentDefaults {
    /// Invalid values fall back to the defaults, never an error at start.
    pub fn sanitized(mut self) -> Self {
        let d = Self::default();
        if self.model.trim().is_empty() {
            self.model = d.model;
        }
        self.delegation_cap = self.delegation_cap.clamp(1, 40);
        self.max_budget_usd = self.max_budget_usd.filter(|b| b.is_finite() && *b > 0.0);
        self
    }
}

/// The Auto defaults as the settings say right now.
pub type DefaultsSupplier = Arc<dyn Fn() -> AgentDefaults + Send + Sync>;

/// `agents.includeUserMemory` as it is now (read at every start).
pub type UserMemorySupplier = Arc<dyn Fn() -> bool + Send + Sync>;

/// Live runs at once when `agents.maxRuns` is not set. Every one of them may change files.
pub const DEFAULT_MAX_RUNS: usize = 12;
/// The most `agents.maxRuns` can ask for.
pub const MAX_RUNS_CEILING: u64 = 64;
const MIB: u64 = 1024 * 1024;

/// The admission limits of the process gate as the `agents` settings say right now (read at every admission, so a change applies to the
/// next start). Anything invalid falls back to the defaults, never an error.
///
/// - `maxRuns` (1..=64, default 12): live runs of all providers on this machine; it is also the cap on those that change files.
/// - `sharedRepoWrites` (default on): several runs may change files in the same repository at once, the person starting them being the
///   one who keeps the tasks apart. Off = one writer per repository, the original rule.
/// - `memoryBudgetMb` (at least 512, default automatic): the memory the runs may use together. Automatic is 35 % of the physical memory,
///   at least 1.5 GB and at most 16 GB (3 GB when the physical memory is not known).
pub fn limits_from_settings(ns: &serde_json::Map<String, serde_json::Value>, physical_memory: Option<u64>) -> Limits {
    let max_runs = ns.get("maxRuns").and_then(serde_json::Value::as_u64).map_or(DEFAULT_MAX_RUNS, |n| n.clamp(1, MAX_RUNS_CEILING) as usize);
    let shared = ns.get("sharedRepoWrites").and_then(serde_json::Value::as_bool).unwrap_or(true);
    let budget = ns.get("memoryBudgetMb").and_then(serde_json::Value::as_u64).filter(|mb| *mb >= 512).map_or_else(|| automatic_memory_budget(physical_memory), |mb| mb.min(1 << 20) * MIB);
    Limits { max_agents: max_runs, max_per_provider: Vec::new(), max_writers: max_runs, writers_per_repo: if shared { max_runs } else { 1 }, rss_budget_bytes: budget }
}

/// 35 % of the physical memory, between 1.5 GB and 16 GB; 3 GB when it is not known.
pub fn automatic_memory_budget(physical_memory: Option<u64>) -> u64 {
    physical_memory.map_or(3 * 1024 * MIB, |ram| (ram / 100 * 35).clamp(1536 * MIB, 16 * 1024 * MIB))
}

/// A supplier of the limits over a reader of the `agents` settings; the physical memory is read once.
pub fn limits_supplier(read_agents: impl Fn() -> serde_json::Map<String, serde_json::Value> + Send + Sync + 'static) -> LimitsSupplier {
    let ram = intely_agent_gate::gate::rss::physical_memory_bytes();
    Arc::new(move || limits_from_settings(&read_agents(), ram))
}

/// Test and e2e switch that damages the policy channel on purpose. Only ever set from `INTELY_E2E=1` runs or tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyFault {
    /// Never answer `policy/decide`: the sidecar must deny after its 5 s timeout.
    Drop,
    /// Close the sidecar's stdin when the first `policy/decide` arrives: the sidecar must deny and stop.
    ClosePipe,
}

/// e2e and dev only: one ACP provider (`gemini`) runs against the scripted fake agent instead of its CLI. The scripts
/// double as the scripted mock roles (`mock-acp-*`), the only write roles allowed on a provider below the write tier.
#[derive(Debug, Clone)]
pub struct AcpMock {
    pub provider: String,
    /// `sidecar/tests/fakes/fake-acp-agent.mjs`.
    pub agent_js: PathBuf,
    /// `sidecar/tests/fakes/acp-scripts`; `<scenario>.jsonl` per role.
    pub scripts_dir: PathBuf,
}

/// One experimental provider the user switched on and whose command line they confirmed (Settings > Providers). The host
/// computes the sidecar `--providers` list and every `session/start` of a non-Claude provider from these entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderLaunch {
    /// The provider id as roles and runs name it; it is also the sidecar adapter id.
    pub id: String,
    pub adapter: String,
    /// Absolute path of the confirmed program (for Codex: the `codex` binary, `env.codexBin`).
    pub command: String,
    pub args: Vec<String>,
    /// Settings > Safety: this provider may run roles that change files below the write tier.
    pub allow_weak_writer: bool,
}

/// What the host may start now, read whenever a session opens (the settings can change while the IDE runs).
pub type LaunchSupplier = Arc<dyn Fn() -> Vec<ProviderLaunch> + Send + Sync>;

/// The installed CLI version of a provider as last detected (`None` = not known); recorded enforcement for another version is stale.
pub type VersionSupplier = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Whether a window of the IDE is open on this computer right now, i.e. whether a card can be seen and answered here.
pub type UiSupplier = Arc<dyn Fn() -> bool + Send + Sync>;

/// The id of the open workspace: a run that names no Claude account works with the one of its project.
pub type WorkspaceSupplier = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// What Settings > Computer use says now (read at every decision, so turning the extra off reaches a run that is already working).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComputerSettings {
    /// The extras toggle `computer.use` (default off).
    pub enabled: bool,
    /// Hosts the person added to the sensitive list (they can add, never remove a tier-1 entry).
    pub sensitive_extra: Vec<String>,
    /// `host:port` of this IDE's own listeners (preview proxy, remote gateway): never opened by the agent.
    pub ide_hosts: Vec<String>,
}

pub type ComputerSupplier = Arc<dyn Fn() -> ComputerSettings + Send + Sync>;

/// What the Agent terminal answers after it typed a line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalOut {
    /// The output that appeared since the line was typed (the port waits a short while for it), raw: the host redacts and caps it.
    pub output: String,
    /// The shell is at an idle prompt again.
    pub idle: bool,
}

/// The visible terminal tab the agent types into (`crates/term` in the app; a fake in tests). The host owns WHAT may be typed (policy, epoch,
/// one plain line, idle shell); the port only does it, one tab per run, and shows the person that the agent is typing.
pub trait AgentTerminal: Send + Sync {
    /// Opens (or reuses) the run's "Agent terminal" tab in `cwd`: a shell started by the app from a fixed environment with the git shim on `PATH`.
    fn open(&self, agent_id: &str, title: &str, cwd: &std::path::Path) -> Result<(), String>;
    /// Whether the shell is at an idle prompt (the foreground process group is the shell); `None` = there is no tab for the run.
    fn idle(&self, agent_id: &str) -> Option<bool>;
    /// Types `line` and Enter, waits a short while for the output, and returns what it saw.
    fn type_line(&self, agent_id: &str, line: &str) -> Result<TerminalOut, String>;
    /// The last `lines` lines on the tab.
    fn read(&self, agent_id: &str, lines: usize) -> Result<String, String>;
    /// Sends Ctrl-C and nothing else.
    fn interrupt(&self, agent_id: &str) -> Result<(), String>;
    /// The agent may not type any more (a revoke, Stop, the end of the session); the tab stays for the person to read.
    fn release(&self, agent_id: &str);
}

#[derive(Clone)]
pub struct HostConfig {
    /// `~/Library/Application Support/IntelySwitchIDE`: runs/, shims/, gate.json, enforcement.json.
    pub data_dir: PathBuf,
    /// The bundled sidecar (`sidecar/dist/index.js`).
    pub sidecar_js: PathBuf,
    /// Overrides the `node` found on the login `PATH`.
    pub node: Option<PathBuf>,
    /// Overrides the `claude` found on the login `PATH`.
    pub claude_bin: Option<PathBuf>,
    pub git: PathBuf,
    pub env: EnvSupplier,
    /// Adapters the sidecar may load: `claude`, plus `mock` for scripted runs.
    pub providers: Vec<String>,
    /// Replaces the model of every Claude role (tests and cheap smoke runs).
    pub model_override: Option<String>,
    /// Caps the spend of every Claude run (tests and cheap smoke runs).
    pub max_budget_usd: Option<f64>,
    /// Speed factor of the mock scenarios (1 = as recorded).
    pub mock_speed: f64,
    pub gate: GateConfig,
    /// Where the admission limits come from while the app runs (the `agents` settings); `None` = those of `gate` stay (tests).
    pub limits: Option<LimitsSupplier>,
    pub cancel: CancelPlan,
    pub policy_fault: Option<PolicyFault>,
    /// The Roles layer (`intely-roles`); runs of a role it does not know use the built-in table.
    pub role_resolver: Option<RoleResolver>,
    /// How long `session/start` may take (the Claude CLI needs a few seconds to initialise).
    pub start_timeout: Duration,
    /// How long a finished run on a server keeps its session (and its `claude` process there) for follow-up messages before it is
    /// closed; it resumes with the next message. The same ten minutes as a run on this Mac.
    pub remote_idle: Duration,
    /// Scripted fake ACP agent for one provider (`INTELY_E2E` runs only); `None` in production.
    pub acp_mock: Option<AcpMock>,
    /// Confirmed experimental providers; `None` = none exist (tests, mock-only runs). Nothing but Claude starts without an entry.
    pub launch: Option<LaunchSupplier>,
    /// Installed CLI versions for the enforcement staleness check; `None` = trust the recorded run.
    pub cli_version: Option<VersionSupplier>,
    /// Builds the delegate set of an Auto run from the CURRENT role files (set by the Tauri layer next to the role resolver);
    /// `None` = no roles exist (tests), so the lead works alone.
    pub delegate_resolver: Option<DelegateResolver>,
    /// Model, effort, delegation cap, budget and kill switches of the Auto lead; `None` = the built-in defaults.
    pub agent_defaults: Option<DefaultsSupplier>,
    /// The switch `agents.includeUserMemory`: the user's own `~/.claude/CLAUDE.md` goes into the prompt of a Claude run. `None` = on.
    pub user_memory: Option<UserMemorySupplier>,
    /// Resolves the MCP servers a run selected into config and per-tool rules (secrets included, see `McpResolved`); `None` = no MCP in
    /// this build (tests, mock-only runs): a start that selects servers then fails with `mcpUnavailable`.
    pub mcp_supplier: Option<McpSupplier>,
    /// What the Settings say now about the servers of live runs: the input of the tighten-only live update. `None` = no live updates.
    pub mcp_rules: Option<McpRulesSupplier>,
    /// Secret values of the MCP servers of a run, to scrub a transcript the CLI wrote. `None` = pattern redaction only.
    pub mcp_scrub: Option<McpScrubSupplier>,
    /// Kill switch `INTELY_NO_UNATTENDED=1`: `agent_modes` omits `automatic` and `bypass`, `start`/`set_mode` return `modeDisabled`,
    /// a resume of an unattended run continues in Ask. No UI.
    pub no_unattended: bool,
    /// The servers a run may execute on (Settings > Servers); `None` = none exist (tests, a build without them): a start that names a
    /// server then fails with `serversUnavailable`.
    pub servers: Option<Arc<crate::remote::ServerRegistry>>,
    /// Whether a window is open to show a card of a confirmable stop. `None` = no window can be asked (tests, a headless host): such a
    /// stop is refused at once, with the reason.
    pub ui_attached: Option<UiSupplier>,
    /// Settings > Computer use (`None` = the extra does not exist in this build: nothing is offered).
    pub computer: Option<ComputerSupplier>,
    /// The Agent terminal tab (`None` = no terminal in this build: the Terminal switch is refused).
    pub terminal: Option<Arc<dyn AgentTerminal>>,
    /// The open workspace (`None` = this build has no workspaces; then only repositories have a Claude account of their own).
    pub workspace: Option<WorkspaceSupplier>,
}

impl HostConfig {
    pub fn new(data_dir: PathBuf, sidecar_js: PathBuf, env: EnvSupplier) -> Self {
        Self {
            data_dir,
            sidecar_js,
            node: None,
            claude_bin: None,
            git: intely_core::exec::pinned_git_path(),
            env,
            providers: vec!["claude".into()],
            model_override: None,
            max_budget_usd: None,
            mock_speed: 1.0,
            gate: GateConfig::default(),
            limits: None,
            cancel: CancelPlan::default(),
            policy_fault: None,
            role_resolver: None,
            start_timeout: Duration::from_secs(60),
            remote_idle: intely_agent_gate::gate::reaper::DEFAULT_IDLE,
            acp_mock: None,
            launch: None,
            cli_version: None,
            delegate_resolver: None,
            agent_defaults: None,
            user_memory: None,
            mcp_supplier: None,
            mcp_rules: None,
            mcp_scrub: None,
            no_unattended: false,
            servers: None,
            ui_attached: None,
            computer: None,
            terminal: None,
            workspace: None,
        }
    }

    /// The Auto defaults right now (sanitised).
    pub fn defaults(&self) -> AgentDefaults {
        self.agent_defaults.as_ref().map(|f| f()).unwrap_or_default().sanitized()
    }

    /// Whether the user's global CLAUDE.md goes into a Claude run now.
    pub fn include_user_memory(&self) -> bool {
        self.user_memory.as_ref().map(|f| f()).unwrap_or(true)
    }

    pub fn mock_enabled(&self) -> bool {
        self.providers.iter().any(|p| p == "mock")
    }

    /// The experimental providers that may start right now.
    pub fn launches(&self) -> Vec<ProviderLaunch> {
        self.launch.as_ref().map(|f| f()).unwrap_or_default()
    }

    /// Adapters the sidecar must offer: the fixed list (`claude`, scripted `mock`/e2e) plus every confirmed provider's adapter.
    pub fn sidecar_providers(&self) -> Vec<String> {
        let mut out = self.providers.clone();
        for l in self.launches() {
            if !out.contains(&l.adapter) {
                out.push(l.adapter);
            }
        }
        out
    }
}

/// The only variables the sidecar and the agents get: what a CLI needs to find its tools, its login and a locale.
/// An allow-list, because a deny-list misses `DATABASE_URL`, `*_KEY`, `SENTRY_DSN`, `GIT_ASKPASS` and the next
/// secret anyone names differently. Mirrors `sidecar/src/env.ts`.
const ALLOWED_ENV: &[&str] =
    &["PATH", "HOME", "USER", "LOGNAME", "SHELL", "TERM", "TMPDIR", "LANG", "NVM_DIR", "GNUPGHOME", "CLAUDE_CONFIG_DIR", "NODE_EXTRA_CA_CERTS", "SSL_CERT_FILE", "SSL_CERT_DIR"];

/// The name under which `name` survives, or `None`. On Windows the platform list ([`intely_core::env::WINDOWS_ENV`])
/// is added and names match without case (`Path` arrives as `PATH`); a parameter so both rules are tested everywhere.
fn allowed_as(name: &str, windows: bool) -> Option<String> {
    if windows {
        if let Some(n) = intely_core::env::windows_env_name(name) {
            return Some(n.to_owned());
        }
    }
    (ALLOWED_ENV.contains(&name) || name.starts_with("LC_")).then(|| name.to_owned())
}

/// The environment of the sidecar process and the base of the agents' environment: nothing from the IDE process,
/// only the allow-listed login-shell variables.
pub fn scrub_env(vars: &HashMap<String, String>) -> BTreeMap<String, String> {
    scrub_env_for(vars, cfg!(windows), |k| std::env::var(k).ok())
}

/// On Windows the system variables of [`intely_core::env::WINDOWS_ENV`] that `vars` lacks are taken from `fallback` (the IDE
/// process): Node exits at once without `SystemRoot`, and none of them is a secret. Never `PATH` or anything else.
fn scrub_env_for(vars: &HashMap<String, String>, windows: bool, fallback: impl Fn(&str) -> Option<String>) -> BTreeMap<String, String> {
    let mut out = intely_core::env::fold_env(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())), |k| allowed_as(k, windows));
    if windows {
        for name in intely_core::env::WINDOWS_ENV {
            if !out.contains_key(*name) {
                if let Some(v) = fallback(name).filter(|v| intely_core::env::windows_env_value_ok(name, v)) {
                    out.insert((*name).to_owned(), v);
                }
            }
        }
    }
    out
}

/// First executable called `name` on the `PATH` of `vars` (falls back to the process `PATH`).
pub fn find_on_path(name: &str, vars: &HashMap<String, String>) -> Option<PathBuf> {
    let path = vars.get("PATH").cloned().or_else(|| std::env::var("PATH").ok())?;
    intely_core::sys::find_in_path(&path, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ns(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn the_limits_default_to_many_runs_that_may_all_write_and_a_share_of_the_memory() {
        let gib = 1024 * MIB;
        let l = limits_from_settings(&ns(serde_json::json!({})), Some(32 * gib));
        assert_eq!((l.max_agents, l.max_writers, l.writers_per_repo), (12, 12, 12), "a repository may have as many writers as there are runs");
        assert!(l.max_per_provider.is_empty());
        assert_eq!(l.rss_budget_bytes, 32 * gib / 100 * 35, "35 % of 32 GB");
        // the automatic budget stays between 1.5 GB and 16 GB, and 3 GB when the machine cannot tell
        assert_eq!(automatic_memory_budget(Some(2 * gib)), 1536 * MIB);
        assert_eq!(automatic_memory_budget(Some(256 * gib)), 16 * gib);
        assert_eq!(automatic_memory_budget(None), 3 * gib);
    }

    #[test]
    fn the_settings_set_the_number_of_runs_the_repository_rule_and_the_memory() {
        let gib = 1024 * MIB;
        let l = limits_from_settings(&ns(serde_json::json!({ "maxRuns": 5, "sharedRepoWrites": false, "memoryBudgetMb": 4096 })), Some(32 * gib));
        assert_eq!((l.max_agents, l.max_writers, l.writers_per_repo, l.rss_budget_bytes), (5, 5, 1, 4 * gib));
        // a number out of range is held to it; anything that is not a number, a boolean or enough memory reads as unset
        let l = limits_from_settings(&ns(serde_json::json!({ "maxRuns": 1000 })), Some(8 * gib));
        assert_eq!(l.max_agents, 64);
        assert_eq!(limits_from_settings(&ns(serde_json::json!({ "maxRuns": 0 })), None).max_agents, 1);
        let junk = limits_from_settings(&ns(serde_json::json!({ "maxRuns": "many", "sharedRepoWrites": "no", "memoryBudgetMb": 100 })), Some(8 * gib));
        assert_eq!((junk.max_agents, junk.writers_per_repo, junk.rss_budget_bytes), (12, 12, automatic_memory_budget(Some(8 * gib))));
    }

    #[test]
    fn a_supplier_reads_the_settings_every_time() {
        use std::sync::Mutex;
        let current = Arc::new(Mutex::new(ns(serde_json::json!({ "maxRuns": 3 }))));
        let read = current.clone();
        let supplier = limits_supplier(move || read.lock().unwrap().clone());
        assert_eq!(supplier().max_agents, 3);
        *current.lock().unwrap() = ns(serde_json::json!({ "maxRuns": 9, "sharedRepoWrites": false }));
        let l = supplier();
        assert_eq!((l.max_agents, l.writers_per_repo), (9, 1));
    }

    #[test]
    fn the_sidecar_never_sees_ide_switches_or_credentials() {
        let vars: HashMap<String, String> = [
            ("PATH", "/usr/bin"),
            ("HOME", "/Users/x"),
            ("LANG", "en_US.UTF-8"),
            ("INTELY_E2E", "1"),
            ("INTELY_WORKSPACE", "/x"),
            ("GITHUB_TOKEN", "t"),
            ("NPM_TOKEN", "t"),
            ("ANTHROPIC_API_KEY", "k"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_ENTRYPOINT", "cli"),
            ("CLAUDE_CONFIG_DIR", "/Users/x/.claude"),
            ("SSH_AUTH_SOCK", "/tmp/agent"),
            ("MY_SECRET", "s"),
            ("DB_PASSWORD", "p"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let kept: Vec<String> = scrub_env_for(&vars, false, |_| None).into_keys().collect();
        assert_eq!(kept, ["CLAUDE_CONFIG_DIR", "HOME", "LANG", "PATH"]);
    }

    #[test]
    fn a_dirty_environment_leaks_nothing_outside_the_allow_list() {
        let canaries = [
            "DATABASE_URL", "MONGODB_URI", "SENTRY_DSN", "GIT_ASKPASS", "PRIVATE_KEY", "STRIPE_KEY", "NPM_CONFIG__AUTH", "AWS_ACCESS_KEY_ID",
            "GITHUB_TOKEN", "SSH_AUTH_SOCK", "GIT_CONFIG_GLOBAL", "REDIS_URL", "INTELY_E2E", "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY",
        ];
        let mut vars: HashMap<String, String> = canaries.iter().map(|k| (k.to_string(), "CANARY".to_string())).collect();
        vars.extend([("PATH", "/usr/bin"), ("LC_ALL", "C"), ("USER", "u")].map(|(k, v)| (k.to_string(), v.to_string())));
        let kept = scrub_env_for(&vars, false, |_| None);
        assert!(kept.values().all(|v| v != "CANARY"), "{kept:?}");
        assert_eq!(kept.len(), 3);
    }

    #[test]
    fn on_windows_the_variables_node_needs_survive_under_their_canonical_names() {
        let vars: HashMap<String, String> = [
            ("Path", "C:\\Windows\\system32"),
            ("SYSTEMROOT", "C:\\Windows"),
            ("ComSpec", "C:\\Windows\\system32\\cmd.exe"),
            ("PATHEXT", ".COM;.EXE;.BAT;.CMD"),
            ("USERPROFILE", "C:\\Users\\u"),
            ("APPDATA", "C:\\Users\\u\\AppData\\Roaming"),
            ("LOCALAPPDATA", "C:\\Users\\u\\AppData\\Local"),
            ("TEMP", "C:\\t"),
            ("GITHUB_TOKEN", "CANARY"),
            ("COMPUTERNAME", "CANARY"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let kept = scrub_env_for(&vars, true, |_| None);
        assert_eq!(kept.keys().map(String::as_str).collect::<Vec<_>>(), ["APPDATA", "ComSpec", "LOCALAPPDATA", "PATH", "PATHEXT", "SystemRoot", "TEMP", "USERPROFILE"]);
        assert!(kept.values().all(|v| v != "CANARY"));
        let mac = scrub_env_for(&vars, false, |_| Some("PROCESS".into()));
        assert!(mac.is_empty(), "the macOS list keeps none of them and takes nothing from the process: {mac:?}");
    }

    #[test]
    fn on_windows_missing_system_variables_come_from_the_ide_process_and_nothing_else_does() {
        let vars: HashMap<String, String> = [("PATH", "C:\\bin"), ("SystemRoot", "C:\\FromLogin")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let kept = scrub_env_for(&vars, true, |k| Some(format!("process:{k}")));
        assert_eq!(kept["SystemRoot"], "C:\\FromLogin", "the login value wins");
        assert_eq!(kept["ComSpec"], "process:ComSpec");
        assert_eq!(kept["PATH"], "C:\\bin", "PATH is never taken from the process");
        assert!(!kept.contains_key("GITHUB_TOKEN") && !kept.contains_key("HOME"));
        // every Windows name but SystemRoot (from the login env) comes from the process, except a git bash path that is no bash.exe
        assert!(!kept.contains_key("CLAUDE_CODE_GIT_BASH_PATH"), "process:CLAUDE_CODE_GIT_BASH_PATH is not an absolute bash.exe");
        assert_eq!(kept.len(), 2 + intely_core::env::WINDOWS_ENV.len() - 2);
    }
}
