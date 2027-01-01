//! Normalized `AgentEvent` (providers-plan 1.5). Wire format: camelCase, `kind` strings like `tool.start`,
//! times in epoch milliseconds, absent options omitted. A payload field can never be called `kind`
//! (the tag), hence `tool_kind`.

#[cfg(feature = "specta")]
use specta_typescript::{Number, Unknown};

use crate::delegates::DelegateInfo;
use crate::policy::confirm::ConfirmOffer;
use crate::policy::decide::SessionAllowOffer;
use crate::policy::intent::ToolIntent;
use crate::providers::{AuthMode, CapDelta, Effort, ModelInfo, PermissionMode, ProviderCaps};
use crate::usage::UsageRecord;

wire_enums! {
    /// The ACP tool taxonomy.
    pub enum ToolKind {
        Read,
        Edit,
        Delete,
        Move,
        Search,
        Exec,
        Fetch,
        Think,
        Mcp,
        Other,
    }

    pub enum ToolStatus {
        Running,
        Ok,
        Error,
        Denied,
        Cancelled,
    }

    /// Where a note the user added to a running agent stands.
    pub enum NoteState {
        /// Accepted; it waits for the target's next tool call.
        Queued,
        /// Handed to the target together with that tool call.
        Delivered,
        /// The target can no longer see it (its work ended first).
        Dropped,
    }

    /// Who decided a permission request.
    pub enum DecidedBy {
        HardStop,
        RoleDeny,
        Saved,
        User,
        /// A built-in class rule, or nobody yet (an `ask`).
        Default,
        /// The policy channel was down, slow or garbled.
        FailClosed,
    }

    /// How far an allowed tier-2 card reaches.
    pub enum StopGrantScope {
        /// This one tool call.
        Once,
        /// Every stop of the same kind until Stop is pressed or the session ends.
        Run,
        /// "Allow like this for this session": every later call that matches the card's pattern, until Stop or the end of the session.
        Like,
        /// "Allow everything for this session": every card and every question of the run except the hard stops, until Stop, the end of the
        /// session, a mode switch or the revoke on the run header.
        All,
    }

    pub enum PermissionOutcome {
        Allow,
        Deny,
        Cancelled,
    }

    /// What the user can answer a permission request with; `once` variants only for shell and write.
    pub enum PermissionOption {
        #[serde(rename = "allow_once")]
        AllowOnce,
        /// "Allow like this for this session" (a saved allow, or the pattern of a card, the host keeps for the run). Offered only when
        /// `session_allow` or the card's `like` is present (for a 1.15 secret card: every secret file of the run).
        #[serde(rename = "allow_run")]
        AllowRun,
        /// "Allow everything for this session" (a second click on a warning; the host refuses it without `confirmBroad`).
        #[serde(rename = "allow_all")]
        AllowAll,
        #[serde(rename = "deny")]
        Deny,
    }

    /// Why a run's permission mode changed (`EffectiveChange.reason`).
    pub enum ModeChangeReason {
        User,
        PlanApproved,
        ResumeDowngrade,
        /// A repository role narrowed a resumed run.
        RoleChanged,
        Provider,
    }

    pub enum StatusState {
        Idle,
        Thinking,
        Running,
        WaitingUser,
        Throttled,
        Retrying,
        Compacting,
    }

    pub enum ErrorClass {
        Auth,
        Rate,
        Network,
        Protocol,
        Provider,
        Policy,
        Internal,
    }

    pub enum StopReason {
        EndTurn,
        MaxTokens,
        MaxTurns,
        Refusal,
        Cancelled,
        Error,
    }
}

wire_types! {
    /// One attachment of a `user.message`: what the transcript shows and the log keeps (never the contents).
    #[serde(rename_all = "camelCase")]
    pub struct AttachmentRef {
        pub id: String,
        pub name: String,
        pub mime: String,
        /// Bytes (an attachment is at most 40 MB, so u32 is exact and TypeScript-safe).
        pub size: u32,
        /// `image` | `text` | `pdf` | `file`
        pub kind: String,
        pub sha256: String,
    }
}

wire_types! {
    /// What the provider actually applied (the generalized init-assert compares it with the role).
    #[serde(rename_all = "camelCase")]
    pub struct Effective {
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub effort: Option<Effort>,
        pub permission: PermissionMode,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub sandbox: Option<String>,
    }

    /// The credential a session actually runs on, so the header can warn when it differs from the configured mode.
    #[serde(rename_all = "camelCase")]
    pub struct AuthFact {
        pub mode: AuthMode,
        /// What the CLI reports (`apiKeySource`), e.g. `none` for the subscription login.
        pub source: String,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub warning: Option<String>,
    }

    /// A mid-run change of model, effort or permission mode.
    #[serde(rename_all = "camelCase")]
    pub struct EffectiveChange {
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub model: Option<String>,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub effort: Option<Effort>,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub permission: Option<PermissionMode>,
        /// Why `permission` changed; absent = `user`.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub reason: Option<ModeChangeReason>,
    }

    #[serde(rename_all = "camelCase")]
    pub struct ToolDiff {
        pub path: String,
        /// Absent for a new file.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub old: Option<String>,
        pub new: String,
    }

    #[serde(rename_all = "camelCase")]
    pub struct QuestionOption {
        pub label: String,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub description: Option<String>,
    }

    /// What the card of a `peer_send` call tells the person about the run it would message: made by the host (never by the sidecar),
    /// shown with the card and not part of the stored intent.
    #[serde(rename_all = "camelCase")]
    pub struct ComputerView {
        pub chrome: bool,
        pub terminal: bool,
        /// The epoch of the switches (moves on every revoke); the window shows it nowhere, a test reads it.
        pub epoch: u32,
    }

    #[serde(rename_all = "camelCase")]
    pub struct PeerCard {
        /// The target run's title.
        pub title: String,
        /// `local` or the server's name.
        pub location: String,
        /// The mode the target works in.
        pub mode: PermissionMode,
        /// A bounded excerpt (400 characters) of the message text.
        pub text: String,
        /// The target is more permissive than the sender: this card is shown for every message and cannot be saved for the run.
        pub riskier: bool,
    }

    #[serde(rename_all = "camelCase")]
    pub struct PlanItem {
        pub content: String,
        /// Provider wording (`pending`, `in_progress`, `completed`).
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub status: Option<String>,
        /// The provider's own id of the task, when it has one (Claude's task tools): what a resumed session matches updates by.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub id: Option<String>,
        /// The step in the words of somebody doing it ("Running the tests"), shown while it is under way.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub active: Option<String>,
    }

    #[serde(tag = "kind", rename_all_fields = "camelCase")]
    pub enum EventKind {
        #[serde(rename = "session.started")]
        SessionStarted {
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            native_id: Option<String>,
            model: String,
            effective: Effective,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            auth: Option<AuthFact>,
            /// Init-assert mismatches between the role and what the provider reports.
            #[serde(default)]
            assertions: Vec<String>,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            caps_delta: CapDelta,
        },
        /// The user's prompt, emitted by the sidecar host when a turn begins so a log rebuilds the whole transcript.
        #[serde(rename = "user.message")]
        UserMessage {
            message_id: String,
            text: String,
            /// Files the user attached (drag-drop, paste, picker). Metadata only; the bytes stay in the attachment store.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            attachments: Vec<AttachmentRef>,
        },
        #[serde(rename = "text.delta")]
        TextDelta {
            message_id: String,
            text: String,
            /// Set for text produced inside a subagent.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            parent_tool_id: Option<String>,
        },
        #[serde(rename = "text.done")]
        TextDone {
            message_id: String,
            text: String,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            parent_tool_id: Option<String>,
        },
        /// Summary text only; opaque reasoning blobs stay in `raw`.
        #[serde(rename = "thinking.delta")]
        ThinkingDelta {
            message_id: String,
            text: String,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            parent_tool_id: Option<String>,
        },
        #[serde(rename = "tool.start")]
        ToolStart {
            tool_id: String,
            name: String,
            tool_kind: ToolKind,
            /// Redacted input.
            #[cfg_attr(feature = "specta", specta(type = Unknown))]
            input: serde_json::Value,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            parent_tool_id: Option<String>,
        },
        #[serde(rename = "tool.update")]
        ToolUpdate {
            tool_id: String,
            status: ToolStatus,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            output: Option<String>,
        },
        #[serde(rename = "tool.result")]
        ToolResult {
            tool_id: String,
            status: ToolStatus,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            output: Option<String>,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            diff: Option<ToolDiff>,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            duration_ms: Option<u32>,
            /// Pictures the tool returned (a screenshot, an image file it read), as references into the attachment store. The
            /// bytes never travel in an event: the sidecar sends them next to it (`BatchEvent.blobs`) and the host stores them.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            images: Vec<AttachmentRef>,
        },
        #[serde(rename = "permission.request")]
        PermissionRequest {
            req_id: String,
            tool_id: String,
            intent: ToolIntent,
            #[serde(default)]
            options: Vec<PermissionOption>,
            /// What the `allow_run` button would allow (display only; the host derives its own).
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            session_allow: Option<SessionAllowOffer>,
            /// ExitPlanMode: the FULL plan text, redacted, at most 64 KiB.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            plan: Option<String>,
            /// The plan was cut at 64 KiB.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            plan_truncated: Option<bool>,
            /// ExitPlanMode: the working modes the card offers (ask, edit, automatic).
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            modes: Vec<PermissionMode>,
            /// `peer_send`: who the message would go to and a bounded excerpt of it (host-made).
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            peer: Option<PeerCard>,
            /// A tier-2 stop (`policy::confirm`): the card is a "may this one thing be allowed?" card. Display only: the host judges the
            /// request again when it is answered and trusts only its own result.
            #[serde(default)]
            #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
            #[cfg_attr(feature = "specta", specta(optional))]
            confirm: Option<ConfirmOffer>,
        },
        #[serde(rename = "permission.resolved")]
        PermissionResolved {
            req_id: String,
            outcome: PermissionOutcome,
            by: DecidedBy,
            /// A tier-2 card that was allowed: how far the person's yes reaches. The run log, the run summary and the Needs-You inbox
            /// read "you allowed reading .env once" from this and the request's `confirm`.
            #[serde(default)]
            #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
            #[cfg_attr(feature = "specta", specta(optional))]
            grant: Option<StopGrantScope>,
        },
        /// What the person allowed for the whole session changed (host-made): "Allow everything for this session" was given, revoked, or
        /// ended by Stop, a mode switch or the end of the session. The run header shows "Accepting everything this session" while it is on.
        #[serde(rename = "permission.grants")]
        PermissionGrants {
            #[serde(default)]
            accept_all: bool,
            /// What the run may use of the person's computer right now (Chrome, the Agent terminal): the run header's chip. Absent = unchanged
            /// from what the window last knew (every older event); present on every host-made change of the switches.
            #[serde(default)]
            #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
            #[cfg_attr(feature = "specta", specta(optional))]
            computer: Option<ComputerView>,
        },
        #[serde(rename = "question.request")]
        QuestionRequest {
            req_id: String,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            tool_id: Option<String>,
            prompt: String,
            #[serde(default)]
            options: Vec<QuestionOption>,
        },
        #[serde(rename = "plan")]
        Plan { items: Vec<PlanItem> },
        /// A note the user added to a running agent, the lead or one sub-agent. One event per state, joined by `note_id`.
        #[serde(rename = "note")]
        Note {
            note_id: String,
            state: NoteState,
            /// The sub-agent's `Agent` tool call; absent for the lead.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            parent_tool_id: Option<String>,
            /// `queued` only: what the user wrote.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            text: Option<String>,
            /// `delivered` only: the tool call the note rode on.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            tool_id: Option<String>,
            /// `dropped` only: `finished`, `turnEnded`, `cancelled` or `error`.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            reason: Option<String>,
            /// A message another run of the same person sent to this one (`run 'title' (where)`), not a note of the user.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            from: Option<String>,
            /// This run sent the text to that other run (same label form); the row is the sender's record of it.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            to: Option<String>,
        },
        #[serde(rename = "usage")]
        Usage { usage: UsageRecord },
        #[serde(rename = "status")]
        Status {
            state: StatusState,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            retry_after_ms: Option<u32>,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            scope: Option<String>,
        },
        #[serde(rename = "error")]
        Error { class: ErrorClass, message: String, retryable: bool },
        #[serde(rename = "turn.end")]
        TurnEnd { stop_reason: StopReason },
        #[serde(rename = "session.info")]
        SessionInfo {
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            title: Option<String>,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            native_id: Option<String>,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            models: Vec<ModelInfo>,
            /// The capability matrix computed for this session (runtime truth beats the static table).
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            caps: Option<ProviderCaps>,
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            effective: Option<EffectiveChange>,
            /// The roles the lead may delegate to, emitted once after init (never the prompts).
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            delegates: Vec<DelegateInfo>,
            /// The CLI's slash commands of this session (names without the slash), from `system/init`.
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            slash_commands: Vec<String>,
            /// The MCP servers of this session and their state at init (`{name, status, error?, tools?}`).
            #[serde(default)]
            #[cfg_attr(feature = "specta", specta(optional))]
            mcp_servers: Vec<McpServerInfo>,
        },
    }

    /// The envelope: `{ agentId, seq, ts, turnId?, provider, kind, ...payload, raw? }`.
    #[serde(rename_all = "camelCase")]
    pub struct AgentEvent {
        pub agent_id: String,
        /// Per agent, starts at 1 (or at the `nextSeq` of a resumed session), strictly +1.
        #[cfg_attr(feature = "specta", specta(type = Number))]
        pub seq: u64,
        #[cfg_attr(feature = "specta", specta(type = Number))]
        pub ts: u64,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub turn_id: Option<String>,
        pub provider: String,
        #[serde(flatten)]
        pub kind: EventKind,
        /// The untouched provider message (size-capped by the host), for the Inspector's raw view.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional, type = Unknown))]
        pub raw: Option<serde_json::Value>,
    }
}

wire_enums! {
    /// Connection state of an MCP server of a run, as the claude CLI reports it (`needs-auth` is `needsAuth` on the wire).
    pub enum McpServerState {
        Connected,
        Failed,
        Pending,
        NeedsAuth,
        Disabled,
    }
}

wire_types! {
    /// One MCP server of a run in `session.info` (from the CLI's `system/init`): never the config, env or headers.
    #[serde(rename_all = "camelCase")]
    pub struct McpServerInfo {
        pub name: String,
        pub status: McpServerState,
        /// The CLI's error text of a failed server (redacted by the sidecar).
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub error: Option<String>,
        /// How many tools the server offers, when known.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub tools: Option<u32>,
    }

    /// A tool of an MCP server as `session/mcp-status` lists it.
    #[serde(rename_all = "camelCase")]
    pub struct McpToolInfo {
        pub name: String,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub description: Option<String>,
    }

    /// One server of the live `session/mcp-status` answer.
    #[serde(rename_all = "camelCase")]
    pub struct McpServerStatus {
        pub name: String,
        pub status: McpServerState,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub error: Option<String>,
        #[serde(default)]
        pub tools: Vec<McpToolInfo>,
    }
}

wire_types! {
    /// The bytes of one picture of a `tool.result`, on their way from the sidecar to the host's attachment store.
    #[serde(rename_all = "camelCase")]
    pub struct ImageBlob {
        /// `image/png` | `image/jpeg` | `image/gif` | `image/webp`
        pub mime: String,
        /// The file's name, when the tool read one.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub name: Option<String>,
        /// Base64 (standard alphabet).
        pub data: String,
    }
}

wire_types! {
    /// An event inside `events/batch`: `agentId` and `provider` are batch-level.
    #[serde(rename_all = "camelCase")]
    pub struct BatchEvent {
        #[cfg_attr(feature = "specta", specta(type = Number))]
        pub seq: u64,
        #[cfg_attr(feature = "specta", specta(type = Number))]
        pub ts: u64,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub turn_id: Option<String>,
        #[serde(flatten)]
        pub kind: EventKind,
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional, type = Unknown))]
        pub raw: Option<serde_json::Value>,
        /// `tool.result` only: the pictures the tool returned. The host stores them, puts references into the event and drops
        /// this field, so neither the log nor a window ever sees the bytes here.
        #[serde(default)]
        #[cfg_attr(feature = "specta", specta(optional))]
        pub blobs: Option<Vec<ImageBlob>>,
    }
}

impl AgentEvent {
    pub fn to_batch(&self) -> BatchEvent {
        BatchEvent { seq: self.seq, ts: self.ts, turn_id: self.turn_id.clone(), kind: self.kind.clone(), raw: self.raw.clone(), blobs: None }
    }
}

impl BatchEvent {
    /// The full event, with the batch's `agentId` and `provider`.
    pub fn into_event(self, agent_id: &str, provider: &str) -> AgentEvent {
        AgentEvent { agent_id: agent_id.to_string(), seq: self.seq, ts: self.ts, turn_id: self.turn_id, provider: provider.to_string(), kind: self.kind, raw: self.raw }
    }
}

/// Every `kind` string; `EventKind::name` is an exhaustive match, so a new variant cannot be forgotten
/// (the samples test compares both lists).
pub const ALL_KINDS: [&str; 19] = [
    "session.started",
    "user.message",
    "text.delta",
    "text.done",
    "thinking.delta",
    "tool.start",
    "tool.update",
    "tool.result",
    "permission.request",
    "permission.resolved",
    "permission.grants",
    "question.request",
    "plan",
    "note",
    "usage",
    "status",
    "error",
    "turn.end",
    "session.info",
];

impl EventKind {
    pub fn name(&self) -> &'static str {
        match self {
            EventKind::SessionStarted { .. } => "session.started",
            EventKind::UserMessage { .. } => "user.message",
            EventKind::TextDelta { .. } => "text.delta",
            EventKind::TextDone { .. } => "text.done",
            EventKind::ThinkingDelta { .. } => "thinking.delta",
            EventKind::ToolStart { .. } => "tool.start",
            EventKind::ToolUpdate { .. } => "tool.update",
            EventKind::ToolResult { .. } => "tool.result",
            EventKind::PermissionRequest { .. } => "permission.request",
            EventKind::PermissionResolved { .. } => "permission.resolved",
            EventKind::PermissionGrants { .. } => "permission.grants",
            EventKind::QuestionRequest { .. } => "question.request",
            EventKind::Plan { .. } => "plan",
            EventKind::Note { .. } => "note",
            EventKind::Usage { .. } => "usage",
            EventKind::Status { .. } => "status",
            EventKind::Error { .. } => "error",
            EventKind::TurnEnd { .. } => "turn.end",
            EventKind::SessionInfo { .. } => "session.info",
        }
    }
}
