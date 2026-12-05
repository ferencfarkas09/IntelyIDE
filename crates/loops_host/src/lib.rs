//! The IDE side of Loops (`docs/loops.md`): everything the `intely-loops` engine asks the IDE to do.
//!
//! * [`agent`]: `AgentRunner` on top of the IDE's agent runs. The runs themselves are started and watched through the
//!   [`agent::AgentPort`] trait, so this crate is tested with a fake and the app supplies the real one.
//! * [`inbox`]: the Needs-You side of human gates and of script confirmations (`GateWaiter`, `ScriptRunner::confirm`).
//! * [`script`]: `ScriptRunner`: the jail check, a scrubbed environment, the working directory fixed to the repository, the
//!   git guard on `PATH`, and the trust list ([`trust`]) that a script must be on before it ever starts.
//! * [`deliver`]: the git effect of a delivery. It runs only after `Engine::authorize_deliver` returned a permit.
//! * [`view`]: the report and import review as the UI receives them (issues with the steps and edges they point at).
//! * [`service`]: runs, drivers (one thread per run), and the commands' logic, still without a window.
//!
//! Nothing here can make a delivery gesture token: only the app's UI module can (`tests/guards.rs` of `intely-loops`).

pub mod agent;
pub mod deliver;
pub mod fsutil;
pub mod inbox;
pub mod script;
pub mod service;
pub mod trust;
pub mod view;

pub use agent::{AgentPort, AgentSnapshot, AgentStart, AgentState, PortError, PortRunner};
pub use deliver::{DeliverPlan, DeliverResult, FileChange};
pub use inbox::{Inbox, InboxItem};
pub use script::ProcessScripts;
pub use service::{LoopsService, RunMeta, RunRow, ServiceError};
pub use trust::{ScriptTrustItem, TrustStore};
