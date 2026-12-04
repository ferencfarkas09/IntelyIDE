//! Loops: a validated graph of agent, script, human-gate, join and deliver steps, and the deterministic engine that runs it.
//!
//! * `model`: the schema-1 loop definition (layout kept apart from meaning). `template`: the only two variables.
//! * `validate`: pure validation with typed issues. `stages`: derived stages for the run view.
//! * `engine`: the state machine, persisted after every step; talks to the IDE through the `AgentRunner`, `ScriptRunner`,
//!   `GateWaiter`, `Clock` and `Store` traits.
//! * `store`, `library`, `import`: per-user storage under `<state>/loops/` and the import review.
//! * `ui_gate`: the delivery gesture token, minted only by UI-facing code.
//!
//! The crate has no network, starts no process and never touches a repository: it has no git-write path at all
//! (`tests/guards.rs` checks it). See `docs/loops.md`.

#![forbid(unsafe_code)]

pub mod approval;
pub mod engine;
pub mod graph;
pub mod import;
pub mod library;
pub mod model;
pub mod stages;
pub mod state;
pub mod store;
pub mod template;
pub mod testkit;
pub mod ui_gate;
pub mod validate;

pub use approval::{effective_mode, ApprovalMode};
pub use engine::{
    script_request_hash, AgentOutcome, AgentRequest, AgentRunner, CancelToken, Clock,
    DeliverOutcome, Engine, EngineError, GateAnswer, GateRequest, GateWaiter, InterruptedDelivery,
    NeedsYou, Ports, RunnerError, ScriptConfirm, ScriptOutcome, ScriptRequest, ScriptRunner,
    StartParams, StepSummary, Tick,
};
pub use import::{review_import, summarise, ImportReview, LoopSummary, ReviewFlag};
pub use library::{Library, LibraryEntry, LibraryError};
pub use model::*;
pub use stages::{derive_stages, Stage};
pub use state::*;
pub use store::{loops_root, FsStore, MemStore, Store, StoreError};
pub use ui_gate::{DeliverPermit, GestureToken};
pub use validate::{require_valid, validate, IdKind, Issue, Report, Severity};

#[cfg(feature = "specta")]
pub mod types {
    /// Every type the UI receives, for `examples/gen_bindings.rs`.
    pub fn type_collection() -> specta::Types {
        specta::Types::default()
            .register::<crate::LoopDef>()
            .register::<crate::ImportReview>()
            .register::<crate::LibraryEntry>()
            .register::<crate::RunState>()
            .register::<crate::NeedsYou>()
            .register::<crate::DeliverRequest>()
            .register::<crate::GateRequest>()
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn the_type_collection_exports_to_typescript() {
            specta_typescript::Typescript::default()
                .export(&super::type_collection(), specta_serde::Format)
                .expect("export");
        }
    }
}
