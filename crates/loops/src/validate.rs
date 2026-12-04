//! Pure validation of a [`LoopDef`]. Every problem is a typed [`Issue`] that names the nodes or edges it is about, so the
//! designer can point at them. A loop with an error is never saved and never started.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::approval::ApprovalMode;
use crate::graph::Graph;
use crate::model::*;
use crate::template::{self, VarRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum IdKind {
    Loop,
    Node,
    Edge,
    Input,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum Issue {
    #[error("schema {found} is not supported (this version reads schema 1)")]
    UnsupportedSchema { found: u32 },
    #[error("{kind:?} id `{id}` must be 1 to 32 characters of a-z, 0-9 and -")]
    BadId { kind: IdKind, id: String },
    #[error("{kind:?} id `{id}` is used twice")]
    DuplicateId { kind: IdKind, id: String },
    #[error("too many {what} (at most {max})")]
    TooMany { what: String, max: u32 },
    /// A value of a field is not acceptable. `node` is set when the field belongs to a node.
    #[error("{field}: {reason}")]
    Field {
        node: Option<String>,
        field: String,
        reason: String,
    },
    #[error("the loop has no start (every node has an incoming edge)")]
    NoStart,
    #[error("the loop has more than one start: {nodes:?}")]
    MultipleStarts { nodes: Vec<String> },
    #[error("edge `{edge}` points at `{node}`, which does not exist")]
    UnknownEndpoint { edge: String, node: String },
    #[error("edge `{edge}` leaves and enters the same node")]
    SelfLoop { edge: String },
    #[error("edge `{edge}` of kind {kind:?} cannot leave a {from_type} step (`{node}`)")]
    EdgeNotAllowed {
        edge: String,
        node: String,
        kind: EdgeKind,
        from_type: String,
    },
    #[error("`{node}` has more than one {kind:?} edge")]
    DuplicateOutcomeEdge {
        node: String,
        kind: EdgeKind,
        edges: Vec<String>,
    },
    #[error("`{node}` is never reached from the start")]
    Unreachable { node: String },
    #[error("these steps form a cycle with no return edge: {nodes:?}")]
    CycleWithoutReturn { nodes: Vec<String> },
    #[error("return edge `{edge}` needs max attempts from 1 to 5")]
    ReturnAttempts { edge: String, found: Option<u8> },
    #[error("edge `{edge}` is not a return edge and has no attempts to set")]
    AttemptsOnNonReturn { edge: String },
    #[error("return edge `{edge}` must go back to the step it leaves or to an earlier step")]
    ReturnNotBackEdge { edge: String },
    #[error("return edge `{edge}` would restart steps of a parallel branch from outside it")]
    ReturnCrossesParallel { edge: String },
    #[error("`{node}` has no way on: every path must end at a human gate or a delivery")]
    DeadEnd { node: String },
    #[error("delivery `{node}` can be reached without the person's approval at a human gate")]
    DeliverNotAfterGate { node: String },
    #[error("the parallel steps that start at `{node}` do not all come together in one join")]
    FanOutNotJoined { node: String },
    #[error("`{node}` is reached by two parallel branches; only a join may collect them")]
    ImplicitJoin { node: String },
    #[error("join `{node}` needs at least two incoming edges")]
    JoinTooFewInputs { node: String },
    #[error("join `{node}` does not close any parallel fan-out")]
    OrphanJoin { node: String },
    #[error("{field}: {reason}")]
    BadPlaceholder {
        node: String,
        field: String,
        reason: String,
    },
    #[error("`{node}` uses the input `{name}`, which the loop does not declare")]
    UnknownInput { node: String, name: String },
    #[error("`{node}` names the step `{step}`, which is not an agent or script step of this loop")]
    UnknownStep { node: String, step: String },
    #[error("`{node}` names the step `{step}`, which does not run before it")]
    StepNotUpstream { node: String, step: String },
    #[error("{field}: variables are not allowed here")]
    PlaceholderNotAllowed { node: String, field: String },
    #[error("environment variable name `{name}` is not allowed")]
    BadEnvName { node: String, name: String },
    #[error("a script may not run `{program}`: it is git or a publisher, or a program that starts another program from its arguments")]
    ScriptProgramForbidden { node: String, program: String },
    #[error("`{node}` asks for a wider approval mode than its parent")]
    ApprovalWidens { node: String },
    #[error("a loop cannot use the Bypass mode")]
    BypassNotAllowed { node: Option<String> },
    #[error("`{path}` is not a relative path inside the repository")]
    BadPath { node: String, path: String },
    #[error("`{node}` runs a shell or interpreter on program text given inline or on standard input; name a program file instead")]
    ShellInline { node: String },
    #[error("parallel steps `{a}` and `{b}` both write `{path}`")]
    ParallelWriteOverlap { a: String, b: String, path: String },
    #[error("the input `{input}` is never used")]
    UnusedInput { input: String },
    #[error("a loop needs both a token cap and a time cap in `budget`")]
    NoRunBudget,
    #[error("`{node}`: {field} is longer than allowed")]
    TooLong { node: String, field: String },
}

impl Issue {
    pub fn severity(&self) -> Severity {
        match self {
            Issue::ParallelWriteOverlap { .. } | Issue::UnusedInput { .. } => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// Nodes the issue is about, for the designer to highlight.
    pub fn node_ids(&self) -> Vec<String> {
        use Issue::*;
        match self {
            Field { node: Some(n), .. } => vec![n.clone()],
            MultipleStarts { nodes } | CycleWithoutReturn { nodes } => nodes.clone(),
            UnknownEndpoint { node, .. }
            | EdgeNotAllowed { node, .. }
            | DuplicateOutcomeEdge { node, .. }
            | Unreachable { node }
            | DeadEnd { node }
            | DeliverNotAfterGate { node }
            | FanOutNotJoined { node }
            | ImplicitJoin { node }
            | JoinTooFewInputs { node }
            | OrphanJoin { node }
            | BadPlaceholder { node, .. }
            | UnknownInput { node, .. }
            | UnknownStep { node, .. }
            | StepNotUpstream { node, .. }
            | PlaceholderNotAllowed { node, .. }
            | BadEnvName { node, .. }
            | ScriptProgramForbidden { node, .. }
            | ApprovalWidens { node }
            | BadPath { node, .. }
            | ShellInline { node } => vec![node.clone()],
            BypassNotAllowed { node: Some(n) } => vec![n.clone()],
            ParallelWriteOverlap { a, b, .. } => vec![a.clone(), b.clone()],
            BadId {
                kind: IdKind::Node,
                id,
            }
            | DuplicateId {
                kind: IdKind::Node,
                id,
            } => vec![id.clone()],
            _ => vec![],
        }
    }

    /// Edges the issue is about.
    pub fn edge_ids(&self) -> Vec<String> {
        use Issue::*;
        match self {
            UnknownEndpoint { edge, .. }
            | SelfLoop { edge }
            | EdgeNotAllowed { edge, .. }
            | ReturnAttempts { edge, .. }
            | AttemptsOnNonReturn { edge }
            | ReturnNotBackEdge { edge }
            | ReturnCrossesParallel { edge } => vec![edge.clone()],
            DuplicateOutcomeEdge { edges, .. } => edges.clone(),
            BadId {
                kind: IdKind::Edge,
                id,
            }
            | DuplicateId {
                kind: IdKind::Edge,
                id,
            } => vec![id.clone()],
            _ => vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub errors: Vec<Issue>,
    pub warnings: Vec<Issue>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
    fn push(&mut self, i: Issue) {
        match i.severity() {
            Severity::Error => self.errors.push(i),
            Severity::Warning => self.warnings.push(i),
        }
    }
}

/// Validates a loop. Pure: no file, no clock, no process.
pub fn validate(def: &LoopDef) -> Report {
    let mut r = Report::default();
    check_header(def, &mut r);
    // a loop over the limits is refused on that alone: nothing below is worth running on a file built to be slow
    if def.nodes.len() > MAX_NODES || def.edges.len() > MAX_EDGES || def.inputs.len() > MAX_INPUTS {
        return r;
    }
    check_nodes(def, &mut r);
    check_edges(def, &mut r);
    check_graph(def, &mut r);
    r
}

/// The warnings of a valid loop, or its errors.
pub fn require_valid(def: &LoopDef) -> Result<Vec<Issue>, Vec<Issue>> {
    let r = validate(def);
    if r.ok() {
        Ok(r.warnings)
    } else {
        Err(r.errors)
    }
}

fn field(node: Option<&str>, f: &str, reason: &str) -> Issue {
    Issue::Field {
        node: node.map(str::to_string),
        field: f.to_string(),
        reason: reason.to_string(),
    }
}

fn check_header(def: &LoopDef, r: &mut Report) {
    if def.schema != SCHEMA {
        r.push(Issue::UnsupportedSchema { found: def.schema });
    }
    if !valid_id(&def.id) {
        r.push(Issue::BadId {
            kind: IdKind::Loop,
            id: def.id.chars().take(40).collect(),
        });
    }
    if def.name.trim().is_empty()
        || def.name.chars().count() > 80
        || def.name.chars().any(char::is_control)
    {
        r.push(field(
            None,
            "name",
            "1 to 80 characters, no control characters",
        ));
    }
    if def.description.chars().count() > 2000 {
        r.push(field(None, "description", "at most 2000 characters"));
    }
    if def.approval == ApprovalMode::Bypass {
        r.push(Issue::BypassNotAllowed { node: None });
    }
    if def.nodes.len() > MAX_NODES {
        r.push(Issue::TooMany {
            what: "steps".into(),
            max: MAX_NODES as u32,
        });
    }
    if def.edges.len() > MAX_EDGES {
        r.push(Issue::TooMany {
            what: "edges".into(),
            max: MAX_EDGES as u32,
        });
    }
    if def.inputs.len() > MAX_INPUTS {
        r.push(Issue::TooMany {
            what: "inputs".into(),
            max: MAX_INPUTS as u32,
        });
    }
    if def.nodes.is_empty() {
        r.push(Issue::NoStart);
    }
    if def.budget.max_tokens.is_none() || def.budget.max_seconds.is_none() {
        r.push(Issue::NoRunBudget);
    }
    if def.budget.max_tokens == Some(0) {
        r.push(field(None, "budget.maxTokens", "must be above 0"));
    }
    if def.budget.max_seconds == Some(0) {
        r.push(field(None, "budget.maxSeconds", "must be above 0"));
    }
    let mut seen = BTreeSet::new();
    for i in &def.inputs {
        if !valid_id(&i.id) {
            r.push(Issue::BadId {
                kind: IdKind::Input,
                id: i.id.chars().take(40).collect(),
            });
        } else if !seen.insert(i.id.as_str()) {
            r.push(Issue::DuplicateId {
                kind: IdKind::Input,
                id: i.id.clone(),
            });
        }
        if i.label.trim().is_empty() || i.label.chars().count() > 80 {
            r.push(field(
                None,
                &format!("inputs.{}.label", i.id),
                "1 to 80 characters",
            ));
        }
        if i.max_chars == 0 || i.max_chars > MAX_INPUT_VALUE_CHARS {
            r.push(field(
                None,
                &format!("inputs.{}.maxChars", i.id),
                "from 1 to 20000",
            ));
        }
        if let Some(d) = &i.default {
            if d.chars().count() > i.max_chars as usize || d.contains('\0') {
                r.push(field(
                    None,
                    &format!("inputs.{}.default", i.id),
                    "longer than maxChars or holds a NUL",
                ));
            }
        }
    }
}

/// The prefix every environment variable a loop binds must carry. The engine's own variables (`LOOP_RUN_ID` and so on) have no
/// `VAR_` after the prefix, so a loop cannot shadow them, and nothing a loop binds can be `PATH`, `LD_PRELOAD`, `GIT_DIR`,
/// `NODE_OPTIONS` or any other name a program reads for its own purposes.
pub const ENV_PREFIX: &str = "LOOP_VAR_";

/// A name a script may bind: `LOOP_VAR_` and then upper-case letters, digits and `_`, at most 64 characters.
pub fn valid_env_name(n: &str) -> bool {
    let Some(rest) = n.strip_prefix(ENV_PREFIX) else {
        return false;
    };
    !rest.is_empty()
        && n.len() <= 64
        && rest
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// Programs a script may never start: they are how a repository changes or something is published.
const FORBIDDEN_PROGRAMS: &[&str] = &["git", "gh", "hub"];
/// Programs that start another program from their arguments, so the real program is not the one named in `argv[0]`.
const WRAPPERS: &[&str] = &[
    "env",
    "xargs",
    "sudo",
    "doas",
    "su",
    "runuser",
    "nice",
    "ionice",
    "nohup",
    "timeout",
    "command",
    "exec",
    "busybox",
    "toybox",
    "time",
    "setsid",
    "stdbuf",
    "chroot",
    "watch",
    "script",
    "unbuffer",
    "flock",
    "nsenter",
    "find",
    "parallel",
    "eval",
    "builtin",
    "start",
    "call",
    "wsl",
    "ssh",
    "taskset",
    "chrt",
    "caffeinate",
    "arch",
    "unshare",
    "firejail",
    "bwrap",
    "proot",
    "fakeroot",
    "strace",
    "ltrace",
    "gdb",
    "lldb",
    // run a command as someone else, in a unit, a container, a package runner or a sandbox
    "pkexec",
    "systemd-run",
    "docker",
    "podman",
    "npx",
    "bunx",
    "pnpx",
    "uv",
    "uvx",
    "pipx",
    "xvfb-run",
    "flatpak",
];
pub const SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "ksh",
    "csh",
    "tcsh",
    "ash",
    "cmd",
    "powershell",
    "pwsh",
];
/// Programs that run text given on the command line or on standard input as a program.
pub const INTERPRETERS: &[&str] = &[
    "python",
    "python2",
    "python3",
    "node",
    "nodejs",
    "deno",
    "bun",
    "perl",
    "ruby",
    "php",
    "lua",
    "luajit",
    "osascript",
    "awk",
    "gawk",
    "mawk",
    "nawk",
    "sed",
    "gsed",
    "tclsh",
    "wish",
    "rscript",
];

/// The program's name as a person would compare it: the last path part, lower case, without a Windows launcher suffix, a
/// version suffix (`python3.12`), trailing dots or spaces.
pub fn program_name(p: &str) -> String {
    let mut n = p
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(p)
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".com", ".ps1", ".sh"] {
        if let Some(stripped) = n.strip_suffix(ext) {
            n = stripped.trim_end_matches(['.', ' ']).to_string();
        }
    }
    // python3.12, ruby3.2
    let trimmed = n.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if !trimmed.is_empty() && INTERPRETERS.contains(&trimmed) {
        n = trimmed.to_string();
    }
    n
}

/// Whether a shell or interpreter would run program text that the loop gives it inline, on standard input, or interactively:
/// text a person cannot review as a file, and the usual way to hide `git push` behind an allowed program name.
///
/// Only the forms that take program text are inline. Options that merely change how a program FILE runs (`bash -e x.sh`,
/// `bash -x x.sh`, `node -r a b.js`, `python3 -m pkg`) are fine. `awk` and `sed` take their program as the first positional
/// argument, so they are inline unless `-f` names a program file. Like the whole program list this is best-effort: it
/// cannot see inside a program file, and it knows only the programs named here.
pub fn runs_inline_program(prog: &str, argv: &[String], stdin: bool) -> bool {
    let Some(rest) = argv.get(1..) else {
        return false;
    };
    let lower: Vec<String> = rest.iter().map(|a| a.to_ascii_lowercase()).collect();
    if matches!(prog, "awk" | "gawk" | "mawk" | "nawk") {
        return text_program_tool(rest, &lower, true);
    }
    if matches!(prog, "sed" | "gsed") {
        return text_program_tool(rest, &lower, false);
    }
    let is_shell = SHELLS.contains(&prog);
    if !is_shell && !INTERPRETERS.contains(&prog) {
        return false;
    }
    if rest.is_empty() || stdin {
        return true;
    }
    // asking for the version or the help runs no program text
    if rest
        .iter()
        .all(|a| matches!(a.as_str(), "--version" | "-V" | "--help" | "-h"))
    {
        return false;
    }
    // a flag that takes program text, or only options: the program reads its text from standard input or a prompt
    has_inline_flag(prog, rest, &lower) || rest.iter().all(|a| a.starts_with('-'))
}

/// `awk` and `sed`: the program is the first positional argument unless `-f`/`--file` names a file, and `-e` (sed) or
/// `--source` (gawk) adds more program text next to a file.
fn text_program_tool(rest: &[String], lower: &[String], awk: bool) -> bool {
    let mut file = false;
    let mut text = false;
    for (a, l) in rest.iter().zip(lower) {
        if a == "--" {
            break;
        }
        if let Some(long) = l.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or("");
            match name {
                "file" => file = true,
                "expression" | "source" => text = true,
                _ => {}
            }
        } else if l.starts_with('-') && l.len() > 1 {
            // a bundle of one-letter options: -f prog.awk, -nf prog.sed, -ne 'p', -F: -f prog.awk
            let letters = &a[1..];
            for c in letters.chars() {
                if awk {
                    // awk: -f prog, -fprog; -F sep and -v var=x take a value, so the bundle ends there
                    match c {
                        'f' => {
                            file = true;
                            break;
                        }
                        'F' | 'v' | 'W' | 'd' => break,
                        'e' => text = true,
                        _ => {}
                    }
                } else {
                    match c {
                        'f' => {
                            file = true;
                            break;
                        }
                        'e' => {
                            text = true;
                            break;
                        }
                        // -i takes an attached suffix, -l a number: the rest of the word is not options
                        'i' | 'l' => break,
                        _ => {}
                    }
                }
            }
        }
    }
    text || !file
}

/// The flags that make a shell or interpreter take program text from the command line or standard input.
fn has_inline_flag(prog: &str, rest: &[String], lower: &[String]) -> bool {
    let is = |a: &str, set: &[&str]| set.contains(&a);
    let bundle = |a: &String, take: &str, stop: &str| -> bool {
        // a bundle of one-letter options (`-lc`, `-pe`); a letter in `stop` takes the rest of the word as its value
        if !a.starts_with('-') || a.starts_with("--") || a.len() < 2 {
            return false;
        }
        if !a[1..].bytes().all(|b| b.is_ascii_alphabetic()) {
            return false;
        }
        for c in a[1..].chars() {
            if take.contains(c) {
                return true;
            }
            if stop.contains(c) {
                return false;
            }
        }
        false
    };
    match prog {
        "powershell" | "pwsh" => {
            // parameters may be shortened (`-Comm`, `-ec`), and powershell.exe takes a bare argument as a command
            let file = lower.iter().any(|a| {
                a.strip_prefix('-')
                    .is_some_and(|r| !r.is_empty() && "file".starts_with(r))
            });
            !file
                || lower.iter().any(|a| {
                    a.strip_prefix(['-', '/']).is_some_and(|r| {
                        !r.is_empty()
                            && ("command".starts_with(r)
                                || "encodedcommand".starts_with(r)
                                || r == "ec"
                                || "commandwithargs".starts_with(r)
                                || r == "cwa")
                    })
                })
        }
        "cmd" => lower
            .iter()
            .any(|a| matches!(a.as_str(), "/c" | "/k" | "/r" | "-c" | "-")),
        _ if SHELLS.contains(&prog) => rest.iter().zip(lower).any(|(a, l)| {
            a == "-"
                || l == "--command"
                || l == "--init-command"
                || (prog == "fish" && (a == "-C" || a == "-c"))
                || bundle(a, "cs", "")
        }),
        "python" | "python2" | "python3" => rest
            .iter()
            .any(|a| a == "-" || a == "-i" || bundle(a, "c", "WXQ")),
        "node" | "nodejs" | "bun" => {
            rest.iter().zip(lower).any(|(a, l)| {
                is(
                    a,
                    &[
                        "-e",
                        "--eval",
                        "-p",
                        "--print",
                        "-pe",
                        "-i",
                        "--interactive",
                        "-",
                    ],
                ) || l.starts_with("--eval=")
                    || l.starts_with("--print=")
            }) || (prog == "bun" && is(rest[0].as_str(), &["repl"]))
        }
        "deno" => rest.iter().any(|a| {
            is(
                a,
                &[
                    "eval",
                    "repl",
                    "-",
                    "-e",
                    "--eval",
                    "-p",
                    "--print",
                    "--eval-file",
                ],
            ) || a.starts_with("--eval=")
        }),
        "perl" => rest
            .iter()
            .any(|a| a == "-" || bundle(a, "eE", "IMmDiFVCxd")),
        "ruby" => rest
            .iter()
            .any(|a| a == "-" || bundle(a, "e", "rIKCxEWFi0")),
        "php" => rest
            .iter()
            .any(|a| a == "-" || bundle(a, "rRBEa", "cdfzhtT")),
        "lua" | "luajit" => rest
            .iter()
            .any(|a| a == "-" || a == "-i" || a.starts_with("-e")),
        "osascript" => rest
            .iter()
            .any(|a| a == "-" || a == "-i" || a.starts_with("-e")),
        "rscript" => rest
            .iter()
            .zip(lower)
            .any(|(a, l)| a == "-e" || l.starts_with("--expression")),
        _ => false,
    }
}

/// A repository-relative path: no `..`, not absolute, forward slashes only.
pub fn valid_rel_path(p: &str) -> bool {
    if p.is_empty()
        || p.len() > 256
        || p.contains(['\0', '\\'])
        || p.starts_with('/')
        || p.starts_with('~')
        || p.chars().any(char::is_control)
    {
        return false;
    }
    if p.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    p.split('/').all(|c| c != "..")
}

fn norm_path(p: &str) -> String {
    let parts: Vec<&str> = p
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    parts.join("/")
}

/// Whether two declared paths are the same or one holds the other.
pub fn paths_overlap(a: &str, b: &str) -> bool {
    let (a, b) = (norm_path(a), norm_path(b));
    if a.is_empty() || b.is_empty() {
        return true;
    }
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

fn check_writes(id: &str, writes: &[String], r: &mut Report) {
    if writes.len() > 32 {
        r.push(Issue::TooMany {
            what: format!("declared paths of `{id}`"),
            max: 32,
        });
    }
    for p in writes {
        if !valid_rel_path(p) {
            r.push(Issue::BadPath {
                node: id.to_string(),
                path: p.chars().take(80).collect(),
            });
        }
    }
}

fn valid_model(m: &str) -> bool {
    !m.is_empty()
        && m.len() <= 128
        && !m.starts_with('-')
        && m.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '@' | '[' | ']')
        })
}

fn check_nodes(def: &LoopDef, r: &mut Report) {
    let mut seen = BTreeSet::new();
    for n in &def.nodes {
        if !valid_id(&n.id) {
            r.push(Issue::BadId {
                kind: IdKind::Node,
                id: n.id.chars().take(40).collect(),
            });
        } else if !seen.insert(n.id.as_str()) {
            r.push(Issue::DuplicateId {
                kind: IdKind::Node,
                id: n.id.clone(),
            });
        }
        if n.title.chars().count() > 80 || n.title.chars().any(char::is_control) {
            r.push(field(
                Some(&n.id),
                "title",
                "at most 80 characters, no control characters",
            ));
        }
        match &n.spec {
            NodeSpec::Agent(a) => check_agent(def, &n.id, a, r),
            NodeSpec::Script(s) => check_script(&n.id, s, r),
            NodeSpec::HumanGate(g) => {
                if g.message.trim().is_empty() || g.message.chars().count() > 2000 {
                    r.push(field(Some(&n.id), "message", "1 to 2000 characters"));
                }
                if g.message.contains("{{") {
                    r.push(Issue::PlaceholderNotAllowed {
                        node: n.id.clone(),
                        field: "message".into(),
                    });
                }
            }
            NodeSpec::Join(_) => {}
            NodeSpec::Deliver(d) => {
                if d.title.trim().is_empty() || d.title.chars().count() > 120 {
                    r.push(field(Some(&n.id), "title", "1 to 120 characters"));
                }
                if d.title.contains("{{") {
                    r.push(Issue::PlaceholderNotAllowed {
                        node: n.id.clone(),
                        field: "title".into(),
                    });
                }
            }
        }
    }
}

fn check_agent(def: &LoopDef, id: &str, a: &AgentSpec, r: &mut Report) {
    let c = a.prompt.chars().count();
    if a.prompt.trim().is_empty() || c > MAX_PROMPT_CHARS || a.prompt.contains('\0') {
        r.push(field(Some(id), "prompt", "1 to 20000 characters"));
    }
    if a.role.is_empty()
        || a.role.len() > 64
        || !a
            .role
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
    {
        r.push(field(
            Some(id),
            "role",
            "1 to 64 characters of letters, digits, - _ . and space",
        ));
    }
    if !valid_id(&a.provider) {
        r.push(field(
            Some(id),
            "provider",
            "1 to 32 characters of a-z, 0-9 and -",
        ));
    }
    if !valid_model(&a.model) {
        r.push(field(Some(id), "model", "not a model id"));
    }
    if let Place::Server { id: sid } = &a.place {
        if !valid_id(sid) {
            r.push(field(Some(id), "place.id", "not a server id"));
        }
    }
    if a.timeout_secs == 0 || a.timeout_secs > 86_400 {
        r.push(field(Some(id), "timeoutSecs", "from 1 to 86400"));
    }
    if a.token_budget == 0 || a.token_budget > 50_000_000 {
        r.push(field(Some(id), "tokenBudget", "from 1 to 50000000"));
    }
    match a.approval {
        Some(ApprovalMode::Bypass) => r.push(Issue::BypassNotAllowed {
            node: Some(id.to_string()),
        }),
        Some(m) if !m.narrows(def.approval) => r.push(Issue::ApprovalWidens {
            node: id.to_string(),
        }),
        _ => {}
    }
    check_writes(id, &a.writes, r);
}

fn check_script(id: &str, s: &ScriptSpec, r: &mut Report) {
    if s.argv.is_empty() || s.argv.len() > 64 || s.argv[0].trim().is_empty() {
        r.push(field(Some(id), "argv", "a program and up to 63 arguments"));
        return;
    }
    if s.argv.iter().any(|a| a.len() > 4096 || a.contains('\0')) {
        r.push(field(
            Some(id),
            "argv",
            "an argument is longer than 4096 bytes or holds a NUL",
        ));
    }
    if s.argv.iter().any(|a| a.contains("{{")) {
        r.push(Issue::PlaceholderNotAllowed {
            node: id.to_string(),
            field: "argv".into(),
        });
    }
    if let Some(st) = &s.stdin {
        if st.contains("{{") {
            r.push(Issue::PlaceholderNotAllowed {
                node: id.to_string(),
                field: "stdin".into(),
            });
        }
        if st.len() > 65_536 || st.contains('\0') {
            r.push(field(
                Some(id),
                "stdin",
                "longer than 64 KiB or holds a NUL",
            ));
        }
    }
    let prog = program_name(&s.argv[0]);
    if FORBIDDEN_PROGRAMS.contains(&prog.as_str())
        || prog.starts_with("git-")
        || prog.starts_with("git.")
        || WRAPPERS.contains(&prog.as_str())
    {
        r.push(Issue::ScriptProgramForbidden {
            node: id.to_string(),
            program: prog.chars().take(40).collect(),
        });
    }
    if runs_inline_program(&prog, &s.argv, s.stdin.is_some()) {
        r.push(Issue::ShellInline {
            node: id.to_string(),
        });
    }
    if s.timeout_secs == 0 || s.timeout_secs > 86_400 {
        r.push(field(Some(id), "timeoutSecs", "from 1 to 86400"));
    }
    if s.env.len() > 32 {
        r.push(Issue::TooMany {
            what: format!("environment variables of `{id}`"),
            max: 32,
        });
    }
    let mut names = BTreeSet::new();
    for e in &s.env {
        if e.value.chars().count() > 4096 {
            r.push(Issue::TooLong {
                node: id.to_string(),
                field: format!("env.{}", e.name.chars().take(40).collect::<String>()),
            });
        }
        if !valid_env_name(&e.name) || !names.insert(e.name.as_str()) {
            r.push(Issue::BadEnvName {
                node: id.to_string(),
                name: e.name.chars().take(40).collect(),
            });
        }
    }
    check_writes(id, &s.writes, r);
}

fn source_allows(spec: &NodeSpec, k: EdgeKind) -> bool {
    use EdgeKind::*;
    match spec {
        NodeSpec::Agent(_) | NodeSpec::Script(_) | NodeSpec::Join(_) => {
            matches!(k, Success | Failure | Always | Return)
        }
        NodeSpec::HumanGate(_) => matches!(k, Approved | Rejected | Return),
        NodeSpec::Deliver(_) => false,
    }
}

fn check_edges(def: &LoopDef, r: &mut Report) {
    let mut seen = BTreeSet::new();
    let nodes: BTreeMap<&str, &Node> = def.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut once: BTreeMap<(&str, EdgeKind), Vec<&str>> = BTreeMap::new();
    for e in &def.edges {
        if !valid_id(&e.id) {
            r.push(Issue::BadId {
                kind: IdKind::Edge,
                id: e.id.chars().take(40).collect(),
            });
        } else if !seen.insert(e.id.as_str()) {
            r.push(Issue::DuplicateId {
                kind: IdKind::Edge,
                id: e.id.clone(),
            });
        }
        for end in [&e.from, &e.to] {
            if !nodes.contains_key(end.as_str()) {
                r.push(Issue::UnknownEndpoint {
                    edge: e.id.clone(),
                    node: end.chars().take(40).collect(),
                });
            }
        }
        if e.from == e.to && e.kind != EdgeKind::Return {
            r.push(Issue::SelfLoop { edge: e.id.clone() });
        }
        if let Some(src) = nodes.get(e.from.as_str()) {
            if !source_allows(&src.spec, e.kind) {
                r.push(Issue::EdgeNotAllowed {
                    edge: e.id.clone(),
                    node: e.from.clone(),
                    kind: e.kind,
                    from_type: src.spec.kind_name().into(),
                });
            }
            if matches!(
                e.kind,
                EdgeKind::Failure | EdgeKind::Approved | EdgeKind::Rejected | EdgeKind::Return
            ) {
                once.entry((e.from.as_str(), e.kind))
                    .or_default()
                    .push(e.id.as_str());
            }
        }
        match (e.kind, e.max_attempts) {
            (EdgeKind::Return, Some(n)) if (1..=MAX_RETURN_ATTEMPTS).contains(&n) => {}
            (EdgeKind::Return, found) => r.push(Issue::ReturnAttempts {
                edge: e.id.clone(),
                found,
            }),
            (_, Some(_)) => r.push(Issue::AttemptsOnNonReturn { edge: e.id.clone() }),
            _ => {}
        }
    }
    for ((node, kind), ids) in once {
        if ids.len() > 1 {
            r.push(Issue::DuplicateOutcomeEdge {
                node: node.to_string(),
                kind,
                edges: ids.into_iter().map(str::to_string).collect(),
            });
        }
    }
}

/// The outcomes a step can end in, and the edge kinds each one follows.
const OUTCOMES: [EdgeKind; 4] = [
    EdgeKind::Success,
    EdgeKind::Failure,
    EdgeKind::Approved,
    EdgeKind::Rejected,
];

/// A parallel fan-out: `node` starts several branches on one outcome; they come together at `join`.
pub(crate) struct Region {
    pub node: usize,
    pub join: usize,
    pub branches: Vec<BTreeSet<usize>>,
}

/// Targets the outcome follows from a node (the outcome's own edges and the `always` ones), without repeats.
pub(crate) fn followed_targets(g: &Graph, n: usize, outcome: EdgeKind) -> Vec<usize> {
    let mut v: Vec<usize> = Vec::new();
    for &(ei, t) in &g.succ[n] {
        let k = g.def.edges[ei].kind;
        if (k == outcome || k == EdgeKind::Always) && !v.contains(&t) {
            v.push(t);
        }
    }
    v
}

struct Analysis {
    regions: Vec<Region>,
}

fn check_graph(def: &LoopDef, r: &mut Report) {
    let g = Graph::new(def);
    if g.is_empty() {
        return;
    }
    let starts = g.starts();
    if starts.is_empty() {
        r.push(Issue::NoStart);
    } else if starts.len() > 1 {
        r.push(Issue::MultipleStarts {
            nodes: starts.iter().map(|&i| g.id(i).to_string()).collect(),
        });
    }
    let reached = g.reach_from_all(&starts);
    for i in 0..g.len() {
        if !reached.contains(&i) {
            r.push(Issue::Unreachable {
                node: g.id(i).to_string(),
            });
        }
    }
    // sinks end at a gate or a delivery
    for i in 0..g.len() {
        if g.succ[i].is_empty()
            && !matches!(
                def.nodes[i].spec,
                NodeSpec::HumanGate(_) | NodeSpec::Deliver(_)
            )
        {
            r.push(Issue::DeadEnd {
                node: g.id(i).to_string(),
            });
        }
    }
    let order = match g.topo() {
        Ok(o) => o,
        Err(cycle) => {
            r.push(Issue::CycleWithoutReturn {
                nodes: cycle.iter().map(|&i| g.id(i).to_string()).collect(),
            });
            check_templates(&g, r, None);
            return;
        }
    };
    let analysis = analyse_regions(&g, &order, r);
    check_returns(&g, &analysis, r);
    check_deliver_guard(&g, &starts, r);
    check_joins(&g, &analysis, r);
    check_write_overlap(&g, &analysis, r);
    check_templates(&g, r, Some(&order));
}

/// The parallel fan-outs of a loop and the joins that close them (empty when the loop has a cycle). The engine uses the same
/// analysis as validation, so "all branches arrived" means the same thing in both.
pub(crate) fn find_regions(def: &LoopDef) -> Vec<Region> {
    let g = Graph::new(def);
    match g.topo() {
        Ok(order) => analyse_regions(&g, &order, &mut Report::default()).regions,
        Err(_) => vec![],
    }
}

fn analyse_regions(g: &Graph, order: &[usize], r: &mut Report) -> Analysis {
    let pdom = g.post_dominators(order);
    let pos: BTreeMap<usize, usize> = order.iter().enumerate().map(|(p, &n)| (n, p)).collect();
    let mut regions = Vec::new();
    for n in 0..g.len() {
        for outcome in OUTCOMES {
            let targets = followed_targets(g, n, outcome);
            if targets.len() < 2 {
                continue;
            }
            // the nearest node every branch must pass through
            let mut common: Option<BTreeSet<usize>> = None;
            for &t in &targets {
                common = Some(match common {
                    None => pdom[t].clone(),
                    Some(c) => c.intersection(&pdom[t]).copied().collect(),
                });
            }
            let join = common
                .unwrap_or_default()
                .into_iter()
                .min_by_key(|j| pos[j]);
            let join = match join {
                Some(j) if matches!(g.def.nodes[j].spec, NodeSpec::Join(_)) => j,
                _ => {
                    r.push(Issue::FanOutNotJoined {
                        node: g.id(n).to_string(),
                    });
                    continue;
                }
            };
            if regions
                .iter()
                .any(|x: &Region| x.node == n && x.join == join)
            {
                continue;
            }
            let branches: Vec<BTreeSet<usize>> = targets
                .iter()
                .map(|&t| {
                    let mut s = g.reach_until(t, Some(join));
                    if t != join {
                        s.insert(t);
                    }
                    s
                })
                .collect();
            // two branches may not share a step that is not the join
            let mut flagged = BTreeSet::new();
            for i in 0..branches.len() {
                for j in i + 1..branches.len() {
                    for &x in branches[i].intersection(&branches[j]) {
                        if flagged.insert(x) {
                            r.push(Issue::ImplicitJoin {
                                node: g.id(x).to_string(),
                            });
                        }
                    }
                }
            }
            regions.push(Region {
                node: n,
                join,
                branches,
            });
        }
    }
    Analysis { regions }
}

fn enclosing(a: &Analysis, n: usize) -> BTreeSet<(usize, usize, usize)> {
    let mut s = BTreeSet::new();
    for reg in &a.regions {
        for (bi, b) in reg.branches.iter().enumerate() {
            if b.contains(&n) {
                s.insert((reg.node, reg.join, bi));
            }
        }
    }
    s
}

fn check_returns(g: &Graph, a: &Analysis, r: &mut Report) {
    for e in g.def.edges.iter().filter(|e| e.kind == EdgeKind::Return) {
        let (Some(s), Some(t)) = (g.index(&e.from), g.index(&e.to)) else {
            continue;
        };
        if s != t && !g.reach(t).contains(&s) {
            r.push(Issue::ReturnNotBackEdge { edge: e.id.clone() });
            continue;
        }
        if enclosing(a, s) != enclosing(a, t) {
            r.push(Issue::ReturnCrossesParallel { edge: e.id.clone() });
        }
    }
}

/// A delivery may only be reached through a gate the person approved.
fn check_deliver_guard(g: &Graph, starts: &[usize], r: &mut Report) {
    let mut seen: BTreeSet<usize> = starts.iter().copied().collect();
    let mut stack: Vec<usize> = starts.to_vec();
    while let Some(n) = stack.pop() {
        let is_gate = matches!(g.def.nodes[n].spec, NodeSpec::HumanGate(_));
        for &(ei, t) in &g.succ[n] {
            // past a gate only a rejection leads on without the person's yes
            if is_gate && g.def.edges[ei].kind != EdgeKind::Rejected {
                continue;
            }
            if seen.insert(t) {
                stack.push(t);
            }
        }
    }
    for &i in &seen {
        if matches!(g.def.nodes[i].spec, NodeSpec::Deliver(_)) {
            r.push(Issue::DeliverNotAfterGate {
                node: g.id(i).to_string(),
            });
        }
    }
}

fn check_joins(g: &Graph, a: &Analysis, r: &mut Report) {
    let closed: BTreeSet<usize> = a.regions.iter().map(|x| x.join).collect();
    for i in 0..g.len() {
        if !matches!(g.def.nodes[i].spec, NodeSpec::Join(_)) {
            continue;
        }
        if g.pred[i].len() < 2 {
            r.push(Issue::JoinTooFewInputs {
                node: g.id(i).to_string(),
            });
        }
        if !closed.contains(&i) {
            r.push(Issue::OrphanJoin {
                node: g.id(i).to_string(),
            });
        }
    }
}

fn check_write_overlap(g: &Graph, a: &Analysis, r: &mut Report) {
    let mut done: BTreeSet<(usize, usize, String)> = BTreeSet::new();
    for reg in &a.regions {
        for i in 0..reg.branches.len() {
            for j in i + 1..reg.branches.len() {
                for &x in &reg.branches[i] {
                    for &y in &reg.branches[j] {
                        for p in g.def.nodes[x].spec.writes() {
                            for q in g.def.nodes[y].spec.writes() {
                                if paths_overlap(p, q)
                                    && done.insert((x.min(y), x.max(y), p.clone()))
                                {
                                    r.push(Issue::ParallelWriteOverlap {
                                        a: g.id(x).to_string(),
                                        b: g.id(y).to_string(),
                                        path: p.clone(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Variables: declared inputs, existing upstream steps. `order` is `None` when the graph has a cycle (no "upstream" then).
fn check_templates(g: &Graph, r: &mut Report, order: Option<&[usize]>) {
    let def = g.def;
    let inputs: BTreeSet<&str> = def.inputs.iter().map(|i| i.id.as_str()).collect();
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut check = |node_i: usize, field: &str, text: &str, r: &mut Report| {
        let id = g.id(node_i).to_string();
        match template::refs(text) {
            Err(e) => r.push(Issue::BadPlaceholder {
                node: id,
                field: field.to_string(),
                reason: e.to_string(),
            }),
            Ok(vars) => {
                for v in vars {
                    match v {
                        VarRef::Input(name) => {
                            used.insert(name.clone());
                            if !inputs.contains(name.as_str()) {
                                r.push(Issue::UnknownInput {
                                    node: id.clone(),
                                    name,
                                });
                            }
                        }
                        VarRef::StepSummary(step) => step_ref(g, node_i, &step, order.is_some(), r),
                    }
                }
            }
        }
    };
    for (i, n) in def.nodes.iter().enumerate() {
        match &n.spec {
            NodeSpec::Agent(a) => check(i, "prompt", &a.prompt, r),
            NodeSpec::Script(s) => {
                for e in &s.env {
                    check(i, &format!("env.{}", e.name), &e.value, r);
                }
            }
            NodeSpec::Deliver(d) => step_ref(g, i, &d.from, order.is_some(), r),
            _ => {}
        }
    }
    for i in &def.inputs {
        if !used.contains(&i.id) {
            r.push(Issue::UnusedInput {
                input: i.id.clone(),
            });
        }
    }
}

fn step_ref(g: &Graph, node_i: usize, step: &str, acyclic: bool, r: &mut Report) {
    let id = g.id(node_i).to_string();
    match g.index(step) {
        Some(s)
            if matches!(
                g.def.nodes[s].spec,
                NodeSpec::Agent(_) | NodeSpec::Script(_)
            ) =>
        {
            if acyclic && !g.reach(s).contains(&node_i) {
                r.push(Issue::StepNotUpstream {
                    node: id,
                    step: step.to_string(),
                });
            }
        }
        _ => r.push(Issue::UnknownStep {
            node: id,
            step: step.chars().take(40).collect(),
        }),
    }
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;
