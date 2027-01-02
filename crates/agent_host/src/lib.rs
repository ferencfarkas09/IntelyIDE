//! Tauri-free agent host (providers-plan 5.2, 5.10): the lazily spawned Node sidecar, the NDJSON loop, policy
//! routing, leases and cancel through `intely-agent-gate`, the JSONL event log, Rewind snapshots and the per-run
//! git shim. `src-tauri` wraps it in commands and a sink that forwards events to the webview.

pub mod accounts;
pub mod config;
pub mod host;
pub mod pictures;
pub mod remote;
pub mod roles;
pub mod run;
pub mod sdk_setup;
pub mod sidecar;

pub use config::{automatic_memory_budget, limits_from_settings, limits_supplier, scrub_env, AcpMock, AgentDefaults, DefaultsSupplier, UserMemorySupplier, EnvSupplier, HostConfig, LaunchSupplier, PolicyFault, ProviderLaunch, RoleResolver, VersionSupplier};
pub use host::{repo_files, AgentHost, AnswerExtra, CreatedHook, HostSink, SetModeOpts, StartOptions, NO_SAFETY_NET};
pub use accounts::{Account, AccountStatus, AccountStore, Project, Projects};
pub use host::{local_origin, ProbeReport, PROBE_ROLE};
pub use host::{CheckpointSettings, ConfigCopy, RepoCheckpoint, RepoCheckpointPlan, RepoCheckpointRestore, RunCheckpoint};
pub use intely_agent_gate::rewind::FileDiff as CheckpointFileDiff;
pub use remote::{Maintenance, NotReady, ServerRegistry, ServersSupplier};
pub use run::{RemoteDirs, RepoRef, RunPicks, TeamRun};
