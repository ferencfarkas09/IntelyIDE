//! The loop definition: versioned, plain data, no code. Layout (`x`, `y`) is kept apart from the meaning of a node, so the
//! visual designer can move boxes without touching what a loop does.

use serde::{Deserialize, Serialize};

use crate::approval::ApprovalMode;

/// The only schema this build reads and writes.
pub const SCHEMA: u32 = 1;
/// Largest `max_attempts` of a return edge.
pub const MAX_RETURN_ATTEMPTS: u8 = 5;
pub const MAX_NODES: usize = 64;
pub const MAX_EDGES: usize = 256;
pub const MAX_INPUTS: usize = 16;
pub const MAX_PROMPT_CHARS: usize = 20_000;
pub const MAX_INPUT_VALUE_CHARS: u32 = 20_000;

/// `[a-z0-9-]{1,32}`: ids of loops, nodes, edges and inputs. The same spelling is a safe folder name and a safe variable name.
pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoopDef {
    /// Always [`SCHEMA`].
    pub schema: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub inputs: Vec<InputDef>,
    /// The loop's approval mode. It can only narrow the user's setting; no node may widen it.
    pub approval: ApprovalMode,
    /// Both caps are required. A file that leaves `budget` out gets [`default_loop_budget`].
    #[serde(default = "default_loop_budget")]
    pub budget: RunBudget,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

/// What a loop gets when its file names no budget: two million tokens and four hours.
pub fn default_loop_budget() -> RunBudget {
    RunBudget {
        max_tokens: Some(2_000_000),
        max_seconds: Some(14_400),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunBudget {
    /// Stops the run when the agents together used more tokens than this. `None`: no cap of the loop itself.
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// Stops the run when the steps together took longer than this. `None`: no cap.
    #[serde(default)]
    pub max_seconds: Option<u32>,
}

/// One value the person fills in when the loop starts. Reached as `{{inputs.<id>}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputDef {
    pub id: String,
    pub label: String,
    #[serde(default = "yes")]
    pub required: bool,
    #[serde(default)]
    pub default: Option<String>,
    /// At most [`MAX_INPUT_VALUE_CHARS`].
    #[serde(default = "default_input_len")]
    pub max_chars: u32,
}

fn yes() -> bool {
    true
}
fn default_input_len() -> u32 {
    4000
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Layout {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Node {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// Where the designer drew the node. Never read by validation or the engine.
    #[serde(default)]
    pub layout: Layout,
    pub spec: NodeSpec,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum NodeSpec {
    Agent(AgentSpec),
    Script(ScriptSpec),
    HumanGate(GateSpec),
    Join(JoinSpec),
    Deliver(DeliverSpec),
}

impl NodeSpec {
    pub fn kind_name(&self) -> &'static str {
        match self {
            NodeSpec::Agent(_) => "agent",
            NodeSpec::Script(_) => "script",
            NodeSpec::HumanGate(_) => "humanGate",
            NodeSpec::Join(_) => "join",
            NodeSpec::Deliver(_) => "deliver",
        }
    }

    /// Declared written paths of an agent or script step.
    pub fn writes(&self) -> &[String] {
        match self {
            NodeSpec::Agent(a) => &a.writes,
            NodeSpec::Script(s) => &s.writes,
            _ => &[],
        }
    }
}

/// Where an agent step runs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Place {
    #[default]
    Local,
    /// A managed server, by the id of its entry in the IDE's server list.
    Server {
        id: String,
    },
    Sandbox,
}

/// Read by hand because serde ignores extra fields next to the tag of a variant without fields.
impl<'de> Deserialize<'de> for Place {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            kind: String,
            #[serde(default)]
            id: Option<String>,
        }
        let r = Raw::deserialize(d)?;
        match (r.kind.as_str(), r.id) {
            ("local", None) => Ok(Place::Local),
            ("sandbox", None) => Ok(Place::Sandbox),
            ("server", Some(id)) => Ok(Place::Server { id }),
            ("server", None) => Err(serde::de::Error::missing_field("id")),
            ("local" | "sandbox", Some(_)) => Err(serde::de::Error::unknown_field("id", &["kind"])),
            (other, _) => Err(serde::de::Error::unknown_variant(
                other,
                &["local", "server", "sandbox"],
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSpec {
    /// A template: text plus `{{inputs.x}}` and `{{steps.<id>.summary}}`. Variables reach the agent only inside a delimited
    /// untrusted-data block.
    pub prompt: String,
    pub role: String,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub place: Place,
    /// `None`: the loop's mode. Can only narrow it.
    #[serde(default)]
    pub approval: Option<ApprovalMode>,
    pub timeout_secs: u32,
    pub token_budget: u32,
    /// Paths (relative, forward slashes) this step declares it writes. Used only to warn about parallel branches that overlap.
    #[serde(default)]
    pub writes: Vec<String>,
}

/// A program and its arguments, exactly as given: they are never joined into a string, never go through a shell the loop
/// supplies and never contain a variable. Variables reach the process only as environment variables listed in `env`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptSpec {
    pub argv: Vec<String>,
    /// Fixed text written to the process's standard input. No variables.
    #[serde(default)]
    pub stdin: Option<String>,
    #[serde(default)]
    pub env: Vec<EnvBinding>,
    pub timeout_secs: u32,
    #[serde(default)]
    pub writes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvBinding {
    /// `LOOP_VAR_` followed by upper-case letters, digits and `_` (at most 64 characters in all). The prefix keeps every name a
    /// program reads for its own purposes (`PATH`, `LD_*`, `GIT_*`, `NODE_*`, `BASH_ENV`, ...) out of reach, and the names the
    /// engine adds (`LOOP_RUN_ID` and so on) cannot be shadowed.
    pub name: String,
    /// Text with `{{inputs.x}}` and `{{steps.<id>.summary}}`, substituted as plain text into the variable's value.
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GateSpec {
    /// What the person is asked to look at. Plain text, no variables.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum JoinMode {
    /// Waits for every incoming branch to succeed.
    All,
    /// Goes on with the first branch that succeeds.
    Any,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JoinSpec {
    pub mode: JoinMode,
}

/// The end of a loop that hands a result to the person. The loop itself never changes a repository: the IDE does that, after
/// the person's own click on the delivery request this node raises.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeliverSpec {
    pub title: String,
    /// The step whose latest deliverable is offered.
    pub from: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum EdgeKind {
    /// Taken when the step succeeded.
    Success,
    /// Taken when the step failed (and no return attempt is left).
    Failure,
    /// Taken whatever the outcome (but not instead of a return).
    Always,
    /// Gate only: the person approved.
    Approved,
    /// Gate only: the person rejected.
    Rejected,
    /// A bounded back-edge to an earlier step. Taken when the source fails (or a gate rejects) and attempts are left; carries
    /// the failing output or the reviewer's note to the target as untrusted data.
    Return,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Edge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    /// Return edges only, 1..=[`MAX_RETURN_ATTEMPTS`]: how often this edge may be taken in one run.
    #[serde(default)]
    pub max_attempts: Option<u8>,
}

impl LoopDef {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn edge(&self, id: &str) -> Option<&Edge> {
        self.edges.iter().find(|e| e.id == id)
    }

    /// Edges that are not return edges.
    pub fn forward_edges(&self) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(|e| e.kind != EdgeKind::Return)
    }

    /// The node without an incoming forward edge, when there is exactly one.
    pub fn start(&self) -> Option<&Node> {
        let mut starts = self
            .nodes
            .iter()
            .filter(|n| !self.forward_edges().any(|e| e.to == n.id));
        let first = starts.next()?;
        if starts.next().is_some() {
            None
        } else {
            Some(first)
        }
    }

    /// Pretty JSON, the form the library stores.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a loop serialises")
    }
}
