//! Importing a loop file: parse, validate and summarise. Nothing is saved here; the UI shows the review, and saving goes
//! through `Library::save`, which validates again.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::approval::ApprovalMode;
use crate::model::*;
use crate::stages::{derive_stages, Stage};
use crate::validate::{validate, Report};

/// A loop file is a few kilobytes; anything bigger is not one.
pub const MAX_IMPORT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "flag", rename_all = "camelCase")]
pub enum ReviewFlag {
    /// The loop runs these programs on this computer.
    RunsScripts { nodes: Vec<String> },
    /// Agent steps run on a managed server.
    UsesServer { id: String, nodes: Vec<String> },
    /// Agents of the loop work without asking, inside the run's folders.
    AutomaticApproval { nodes: Vec<String> },
    /// A shell runs an inline program.
    ShellInline { nodes: Vec<String> },
    /// The loop sets no token or time cap of its own.
    NoRunBudget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct AgentReview {
    pub node: String,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub place: Place,
    /// The loop's mode narrowed by the step's own: what the step can have at most (the user's setting narrows it further).
    pub approval: ApprovalMode,
    pub token_budget: u32,
    pub timeout_secs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ScriptReview {
    pub node: String,
    pub program: String,
    pub args: u32,
    pub env_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LoopSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub approval: ApprovalMode,
    pub budget: RunBudget,
    pub agents: Vec<AgentReview>,
    pub scripts: Vec<ScriptReview>,
    pub gates: u32,
    pub joins: u32,
    pub delivers: u32,
    pub inputs: Vec<String>,
    /// Sum of the `maxAttempts` of every return edge: the most extra rounds the loop can make.
    pub max_returns: u32,
    pub stages: Vec<Stage>,
    pub flags: Vec<ReviewFlag>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ImportReview {
    /// Set when the text is not a loop file at all.
    pub parse_error: Option<String>,
    pub report: Report,
    /// Present when the text parsed (a loop with errors still shows what it holds).
    pub summary: Option<LoopSummary>,
    pub def: Option<LoopDef>,
    /// The loop is valid, so saving is allowed.
    pub can_save: bool,
}

/// Parses, validates and summarises a loop file.
pub fn review_import(json: &str) -> ImportReview {
    let fail = |m: String| ImportReview {
        parse_error: Some(m),
        report: Report::default(),
        summary: None,
        def: None,
        can_save: false,
    };
    if json.len() > MAX_IMPORT_BYTES {
        return fail(format!(
            "the file is larger than {} KiB",
            MAX_IMPORT_BYTES / 1024
        ));
    }
    let def: LoopDef = match serde_json::from_str(json) {
        Ok(d) => d,
        Err(e) => return fail(e.to_string()),
    };
    let report = validate(&def);
    let can_save = report.ok();
    let summary = Some(summarise(&def));
    ImportReview {
        parse_error: None,
        report,
        summary,
        def: Some(def),
        can_save,
    }
}

pub fn summarise(def: &LoopDef) -> LoopSummary {
    let mut agents = Vec::new();
    let mut scripts = Vec::new();
    let (mut gates, mut joins, mut delivers) = (0, 0, 0);
    let mut automatic = Vec::new();
    let mut servers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut shell = Vec::new();
    for n in &def.nodes {
        match &n.spec {
            NodeSpec::Agent(a) => {
                let approval = a.approval.map_or(def.approval, |m| m.min(def.approval));
                if approval == ApprovalMode::Automatic {
                    automatic.push(n.id.clone());
                }
                if let Place::Server { id } = &a.place {
                    servers.entry(id.clone()).or_default().push(n.id.clone());
                }
                agents.push(AgentReview {
                    node: n.id.clone(),
                    role: a.role.clone(),
                    provider: a.provider.clone(),
                    model: a.model.clone(),
                    place: a.place.clone(),
                    approval,
                    token_budget: a.token_budget,
                    timeout_secs: a.timeout_secs,
                });
            }
            NodeSpec::Script(s) => {
                let prog = s.argv.first().cloned().unwrap_or_default();
                let base = prog
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if [
                    "sh",
                    "bash",
                    "zsh",
                    "dash",
                    "fish",
                    "ksh",
                    "cmd",
                    "cmd.exe",
                    "powershell",
                    "pwsh",
                ]
                .contains(&base.as_str())
                    && s.argv.iter().skip(1).any(|a| {
                        matches!(a.to_ascii_lowercase().as_str(), "-c" | "-command" | "/c")
                    })
                {
                    shell.push(n.id.clone());
                }
                scripts.push(ScriptReview {
                    node: n.id.clone(),
                    program: prog.chars().take(120).collect(),
                    args: s.argv.len().saturating_sub(1) as u32,
                    env_names: s.env.iter().map(|e| e.name.clone()).collect(),
                });
            }
            NodeSpec::HumanGate(_) => gates += 1,
            NodeSpec::Join(_) => joins += 1,
            NodeSpec::Deliver(_) => delivers += 1,
        }
    }
    let mut flags = Vec::new();
    if !scripts.is_empty() {
        flags.push(ReviewFlag::RunsScripts {
            nodes: scripts.iter().map(|s| s.node.clone()).collect(),
        });
    }
    for (id, nodes) in servers {
        flags.push(ReviewFlag::UsesServer { id, nodes });
    }
    if !automatic.is_empty() {
        flags.push(ReviewFlag::AutomaticApproval { nodes: automatic });
    }
    if !shell.is_empty() {
        flags.push(ReviewFlag::ShellInline { nodes: shell });
    }
    if def.budget.max_tokens.is_none() && def.budget.max_seconds.is_none() {
        flags.push(ReviewFlag::NoRunBudget);
    }
    LoopSummary {
        id: def.id.clone(),
        name: def.name.clone(),
        description: def.description.clone(),
        approval: def.approval,
        budget: def.budget,
        agents,
        scripts,
        gates,
        joins,
        delivers,
        inputs: def.inputs.iter().map(|i| i.id.clone()).collect(),
        max_returns: def
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Return)
            .map(|e| e.max_attempts.unwrap_or(0) as u32)
            .sum(),
        stages: derive_stages(def).unwrap_or_default(),
        flags,
    }
}
