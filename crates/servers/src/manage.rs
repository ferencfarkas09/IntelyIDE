//! `intely_servers::manage`: what changes a server or reads its health on a person's behalf. **UI-only.**
//!
//! Update, rollback, uninstall and the health read are a person's decision, made on a screen of the app with a confirmation. An agent never
//! calls them, and neither does the permission broker, the agent host, the MCP server or the sidecar: the static test
//! `tests/manage_guard.rs` fails when any of those names a function of this module. Only the Tauri commands of `modules/servers.rs`
//! (which the UI calls) and the implementation files may.

pub use crate::audit::{event as audit_event, Audit, AuditError, Entry as AuditEntry};
pub use crate::health::{
    health_script, parse_health, read_health, Decision, HealthFailure, HealthRing, HostInfo,
    Poller, Reading, Sample, StopReason,
};
pub use crate::stream::{Chunk, LineStream};
pub use crate::uninstall::{
    uninstall_plan, uninstall_run, Item, Pending, UninstallError, UninstallOutcome, UninstallPlan,
    UninstallRequest,
};
pub use crate::update::{
    local_manifest, update_apply, update_plan, update_rollback, UpdateError, UpdateEvent,
    UpdateOptions, UpdateOutcome, UpdatePlan, UpdateStep, Verdict,
};
