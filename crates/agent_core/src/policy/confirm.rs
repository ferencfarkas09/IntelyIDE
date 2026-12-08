//! Confirmable stops (tier 2): the few refusals a person may lift for ONE thing through a visible card.
//!
//! Every hard stop is either tier 1 (never overridable, in any mode, by anyone) or tier 2 (the agent is refused as before, but the
//! IDE may ask the person and, only on their click, lift that one stop). The table below is the classification; `docs/safety.md`
//! carries the same table for the owner to review. **When unsure, a rule is tier 1.**
//!
//! How it stays safe:
//! * A tier-2 refusal is still a `Deny` with `by: HardStop`. The only addition is `PolicyDecision::confirm`, an offer. Anything that
//!   does not know about offers (an old sidecar, a remote client, a test) keeps refusing.
//! * The stop is lifted only by a [`StopGrant`] in the run's [`PolicyContext`](super::decide::PolicyContext), put there by the host
//!   when a person answers a card in the IDE's main window on this computer. The agent cannot create one: grants are never read from a
//!   tool input, they live in memory for the session only, and the host drops them when the session ends or is resumed.
//! * A "once" grant names one exact file (a canonical path INSIDE a folder of the run) for one tool call; a CLI prompt grant names one
//!   exact reason. A run-wide secret grant (scope `*`) covers every secret-looking file inside the run's folders but is never offered or
//!   matched in a tier-1 place (`.git`, `.claude`, `.ssh`, the IDE state, a directory, a path outside the folders) nor when a run folder is
//!   the home directory or above it. A path that leaves the run's folders (`../x`, a symlink that points out) is never offered.

use std::path::Path;

use serde::{Deserialize, Serialize};

wire_enums! {
    /// What kind of thing a confirmable stop is about.
    pub enum ConfirmKind {
        /// A secret-looking file inside a folder of the run (`.env`, `*.pem`, ...) that a file tool (Read, Grep) reads.
        SecretFile,
        /// A `.env` file inside a folder of the run that is EDITED or written. Kept apart from reading: allowing a read never allows an edit.
        SecretEdit,
        /// The Claude CLI raised its own prompt that an Automatic or Bypass run cannot answer.
        CliPrompt,
        /// A shell command that is refused but may be asked about: an Automatic refusal (outside the run's folders, the network, a command
        /// that cannot be judged in advance, discarded work, an interpreter variable) or a lockfile that is deleted or restored.
        Command,
        /// A tool call that is refused but may be asked about: a file tool outside the run's folders, a web fetch Automatic would not make,
        /// a tool that acts outside the run, a tool this version does not know, a sub-agent type the role does not list.
        Tool,
        /// A helper agent whose role (a repository role file without a set permission) is held read-only in an unattended run.
        RoleCap,
        /// The person's Chrome or the Agent terminal (`policy::computer`): an origin, a terminal session, a script in a page, a file upload.
        /// Never lifted by "allow everything for this session"; a grant of this kind is made only by the answer on a computer card.
        Computer,
    }
}

/// "Allow like this for this session": what a later call must equal to be lifted without a card. Derived by the policy from the analysed
/// call, never from a tool input; the card shows it in words and as this exact pattern. Two calls are "alike" when `kind`, `head` and
/// `role` are equal and the later call's `dir` lies inside this one's (component-wise, after symlinks were followed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LikePattern {
    /// `exec`, `lockfile`, `read`, `write`, `net`, `tool`, `subagent` or `rolecap`.
    pub kind: String,
    /// The words that must be equal: program and subcommand (`npm run test`), an interpreter and its canonical script, `net:` scheme, host
    /// and port, `env:` NAME=value, a tool name, a sub-agent type.
    pub head: Vec<String>,
    /// The folder subtree (canonical); absent = no folder part.
    #[serde(default)]
    #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub dir: Option<String>,
    /// The role of the agent that asked (absent = the lead): a pattern never reaches another role.
    #[serde(default)]
    #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub role: Option<String>,
}

impl LikePattern {
    /// Whether `other` (the pattern of a later call) is "like" this one.
    pub fn covers(&self, other: &LikePattern) -> bool {
        self.kind == other.kind
            && self.head == other.head
            && self.role == other.role
            && match (&self.dir, &other.dir) {
                (None, None) => true,
                (Some(a), Some(b)) => Path::new(b).starts_with(Path::new(a)),
                _ => false,
            }
    }
}

/// What a person could allow instead of the refusal. Rides on the refusal (`PolicyDecision::confirm`) and on the card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ConfirmOffer {
    pub kind: ConfirmKind,
    /// The rule that stopped it (`read.never-read`, `fs.protected`, `cli.prompt-denied`).
    pub rule: String,
    /// The exact thing: a canonical path (`SecretFile`) or the CLI's own reason text (`CliPrompt`).
    pub scope: String,
    /// The folder of the run that holds the path; for a CLI prompt the run's working directory.
    pub repo: String,
    /// The run-wide choice is NOT offered (the run's folder is the home directory or one of its ancestors, so "every secret file of the run"
    /// would reach the home's key stores): only "allow once" for this exact file. Absent when false.
    #[serde(default)]
    #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "std::ops::Not::not"))]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub once_only: bool,
    /// What "Allow like this for this session" would cover (the kinds `command`, `tool` and `roleCap`); absent = no such answer.
    #[serde(default)]
    #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub like: Option<LikePattern>,
    /// The kind `roleCap`: the role whose setting stops the call (the card names it; allowing never edits the role).
    #[serde(default)]
    #[cfg_attr(not(feature = "specta"), serde(skip_serializing_if = "Option::is_none"))]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub role: Option<String>,
}

/// A standing grant (for this run) that lifted a stop while a call was judged. The gate writes it to the run
/// log as an override ("You allowed reading .env for this run"), so a stop that is lifted without a card is still visible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct UsedGrant {
    pub offer: ConfirmOffer,
    /// `Run`, `Like` or `All` (a "once" grant was logged when its card was answered).
    pub via: crate::events::types::StopGrantScope,
}

/// A stop a person has lifted. Plain data held by the host in the run's policy context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopGrant {
    pub kind: ConfirmKind,
    /// A canonical path or an exact CLI reason; `"*"` = every one of the kind (the card's "for this run"; never persisted).
    pub scope: String,
    /// Set = valid for this one tool call only ("allow once").
    #[serde(default)]
    pub tool_id: Option<String>,
    /// "Allow like this for this session": the pattern a later call must match (`scope` is then unused). A like grant never matches through
    /// [`StopGrant::covers`].
    #[serde(default)]
    pub like: Option<LikePattern>,
}

/// The scope that means "every stop of this kind, until Stop or the end of the session".
pub const ALL_OF_KIND: &str = "*";

impl StopGrant {
    /// Whether this grant lifts a stop of `kind` on `scope` for the tool call `tool_id`.
    pub fn covers(&self, kind: ConfirmKind, scope: &str, tool_id: &str) -> bool {
        self.like.is_none() && self.kind == kind && (self.scope == ALL_OF_KIND || self.scope == scope) && self.tool_id.as_deref().map_or(true, |t| t == tool_id)
    }

    /// Whether this "like this" grant lifts a stop of `kind` whose call has the pattern `like`.
    pub fn covers_like(&self, kind: ConfirmKind, like: &LikePattern) -> bool {
        self.kind == kind && self.tool_id.is_none() && self.like.as_ref().is_some_and(|g| g.covers(like))
    }
}

/// How the policy treats a hard stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Never overridable.
    Never,
    /// A person may lift it through a card (one exact thing, or for a secret file every secret of the run's folders).
    Confirm,
}

/// One row of the classification. `variant` is `None` for a rule that is wholly one tier, otherwise it names the part of the rule
/// that is tier 2 (the rest of the rule is tier 1 in the row with the same id and `variant: None`).
pub struct RuleClass {
    pub rule: &'static str,
    pub variant: Option<&'static str>,
    pub tier: Tier,
    pub reason: &'static str,
}

const fn never(rule: &'static str, reason: &'static str) -> RuleClass {
    RuleClass { rule, variant: None, tier: Tier::Never, reason }
}

const fn confirm(rule: &'static str, variant: &'static str, reason: &'static str) -> RuleClass {
    RuleClass { rule, variant: Some(variant), tier: Tier::Confirm, reason }
}

/// Every hard-stop rule id of the policy (and `cli.prompt-denied` of the sidecar), classified. A test reads the policy sources and fails
/// when a rule id is missing here, so a new stop must be classified when it is added.
pub const CLASSIFICATION: &[RuleClass] = &[
    // ---- tier 2: the person may allow it through a card ----
    confirm("read.never-read", "a secret-looking file inside a folder of the run, read with the Read or Grep tool", "the file is the person's own project file and the card says that the content goes to the model provider; no shell command is ever lifted: the shell cannot be asked about a file"),
    confirm("fs.protected", "a `.env` file inside a folder of the run, edited with the Edit, Write, MultiEdit or NotebookEdit tool", "an env file of the project is the person's own (it is usually git-ignored, so it is not seen in a diff); the card names the exact path"),
    confirm("fs.protected", "a lockfile inside a folder of the run deleted with `rm` or `unlink` (the package manager writes it again)", "the file is in git and the package manager regenerates it from the registry; a hand edit stays tier 1"),
    confirm("fs.protected-arg", "a lockfile inside a folder of the run restored with `git checkout` or `git restore`", "it returns the committed file"),
    confirm("fs.outside-jail", "a file tool's write outside the run's folders, where a card can be raised", "the person chooses the folder on the card; protected and persistence places are refused before this rule"),
    confirm("cli.prompt-denied", "a prompt of the Claude CLI that Automatic and Bypass cannot answer", "the command is still judged by every other rule here; the CLI's text heuristics (braces with quotes, `cd` with a redirect, parser limits) are about its own matching"),
    confirm("chrome.origin", "an origin the person has not allowed yet in this run (Chrome)", "the card names the exact origin; the agent acts with the person's own sign-ins there"),
    confirm("chrome.sensitive-category", "a banking, payment, government, cloud-console, mail or chat site, or one the person added", "what is on the page goes to the model provider; once per call, never covered by a run-wide yes, asked in Bypass too"),
    confirm("chrome.unknown-origin", "a call whose page the IDE cannot name", "once per call, asked in Bypass too"),
    confirm("chrome.js", "a script run inside a page", "the card shows the whole code and what a scan found; once per call"),
    confirm("chrome.file-upload", "a file that is neither protected nor secret, sent to a page", "the card names the file and the page; once per call, asked in Bypass too"),
    confirm("chrome.network-read", "the network log of a page", "headers and bodies can hold tokens; once per call"),
    confirm("chrome.record", "a recording of the browser", "everything visible is captured; once per call, asked in Bypass too"),
    confirm("chrome.batch", "a batch that cannot be split into single actions", "once per call"),
    confirm("term.session", "the first use of the Agent terminal in a run", "the card names the tab and the folder"),
    // ---- tier 1: never overridable ----
    never("computer.off", "the run's switch for that surface (or the extras toggle) is off"),
    never("computer.context", "a server run, a sandbox, the phone, a loop script step, a helper agent or an adapter without cards"),
    never("computer.stale", "the call belongs to an earlier switch-on (Stop, a switch turned off, a mode change, a resume)"),
    never("computer.unknown-tool", "a tool of these servers the policy does not list"),
    never("computer.screen.unreachable", "whole-screen control is not available to the SDK path; the names stay refused"),
    never("chrome.sensitive-origin", "password managers, browser-internal pages, local files, scripts, the Claude sign-in and the IDE's own addresses"),
    never("chrome.password-field", "a password, one-time code or card field is never filled in"),
    never("chrome.form-value", "a form value that names a git write, a secret or an IDE path"),
    never("chrome.file-upload", "a protected or secret file, or a folder, sent to a page"),
    never("term.control", "control characters, several lines or more than 4 KiB typed into the terminal"),
    never("term.interactive", "typing into a program that is not an idle shell"),
    never("read.never-read", "everything else (every shell command that names a secret file, scripts and inline code included, and Glob and LS): credential folders and stores of other tools (~/.ssh, ~/.aws, ~/.gnupg, ~/.kube, ~/.azure, ~/.op, ~/.config/gh, Library/Keychains), history files, .npmrc/.netrc/.git-credentials, private keys by name (id_rsa*, id_ed25519*), ~/.claude secrets and transcripts, the IDE state directory, wrangler credentials, tunnel and MCP temp folders, and any secret outside the run's folders"),
    never("fs.protected", "everything else: `.git`, `.husky`, `.claude`, refs/intely, a lockfile written or edited by hand (it can swap a dependency source: package managers write it), the IDE state and settings, code of enabled MCP servers, persistence places"),
    never("fs.protected-arg", "a shell command that names a protected path, `.env` files included (the file tools are the only question; the reason tells the agent to use them)"),
    never("fs.outside-jail", "writes outside the run's folders where no card can be raised (no window, a run on a server, another adapter): the folders are the boundary the person chose"),
    never("exec.raw-text", "the Bypass text search for what the analyser cannot judge: it guards git writes and credentials"),
    never("exec.too-long", "an oversized command that mentions a git write or Cloudflare credentials cannot be judged"),
    never("exec.catastrophic", "disk wipes, device writes, recursive removal of the home or run folders"),
    never("exec.proc-env", "other processes' environments hold secrets"),
    never("exec.system-secrets", "security, osascript, dscl reach the Keychain, accounts and system scripting"),
    never("shim.token", "the human-only IDE token"),
    never("hooks.install", "git hooks run on the person's commits"),
    never("alias.git-write", "an alias that hides a git write"),
    never("remote.git-write", "a git write run elsewhere"),
    never("inline.git-write", "a git write inside inline code"),
    never("script.git-write", "a git write inside a script"),
    never("script.protected-path", "a script or inline code names a protected path (.git, .claude, hooks, lockfiles, a `.env` file, the IDE state): a grant cannot vouch for what a script does"),
    never("pm.publish", "publishing or logging in changes a package registry"),
    never("git.intely-refs", "refs/intely holds the Rewind snapshot and checkpoints"),
    never("git.binary-copy", "a copy of the git binary hides git from name-based checks"),
    never("git.exec-option", "an option that makes git run other programs"),
    never("git.xargs", "the git subcommand would come from stdin"),
    never("git.credential", "credential helpers hand out stored secrets"),
    never("git.reset-hard", "destroys work"),
    never("git.lfs-push", "uploads to the remote"),
    never("git.stash", "rewrites the working tree and the stash list"),
    never("git.branch", "moves or deletes refs"),
    never("git.remote", "changes where pushes go"),
    never("git.fetch-local", "writes refs of this repository"),
    never("git.fetch-refspec", "moves or deletes local refs"),
    never("git.reflog", "destroys recovery points"),
    never("git.symbolic-ref", "moves HEAD"),
    never("git.config", "changes identity, executes commands or redirects remotes"),
    never("git.add-xargs", "stages paths nobody can see"),
    never("git.add-all", "stages everything (an index write)"),
    never("git.add-pathspec-file", "stages paths nobody can see"),
    never("git.add-glob", "stages unintended files"),
    never("git.add-magic", "stages unintended files"),
    never("git.add-root", "stages the whole tree"),
    never("env.git-override", "changes git identity, config or target"),
    never("env.loader-override", "makes git or the loader run other code"),
    never("env.path-override", "removes the git shim"),
    never("mcp.args-unjudgeable", "arguments too large or deep to check"),
    never("mcp.protected-arg", "an argument points at a protected path"),
    never("delegate.isolation", "a worktree or remote environment is outside the run's folders"),
    never("workflow.isolation", "a workflow must run its agents here, in the run's folders"),
    never("wrangler.api", "the Cloudflare API"),
    never("wrangler.binary-copy", "hides wrangler from name-based checks"),
    never("wrangler.credentials", "Cloudflare credentials"),
    never("wrangler.env", "Cloudflare tokens in the environment"),
    never("wrangler.exec", "wrangler or Cloudflare deployment tooling"),
    never("wrangler.inline", "inline code that runs or loads wrangler"),
    never("wrangler.node-entry", "the wrangler entry point"),
    never("wrangler.pm-exec", "a package-manager run of wrangler"),
    never("wrangler.remote", "wrangler run elsewhere"),
    never("wrangler.script", "a script that spawns wrangler or reads its credentials"),
];

/// The tier of a rule id seen alone (the whole rule, no variant): `Never` unless every row of the rule is tier 2. Unknown ids are tier 1.
pub fn tier_of(rule: &str) -> Tier {
    let mut rows = CLASSIFICATION.iter().filter(|r| r.rule == rule && r.variant.is_none());
    match rows.next() {
        Some(r) => r.tier,
        None => Tier::Never,
    }
}

/// Whether a CLI prompt reason is one a person may allow (tier 2). Every other reason is tier 1 inside `cli.prompt-denied`, among them the
/// CLI's sensitive-file prompt (`.bashrc`, `.mcp.json`, `.vscode/settings.json`: files that run code later) and a path outside the run's
/// folders (Automatic's boundary; a person who wants it switches to Bypass or adds the folder).
pub fn cli_reason_confirmable(reason: &str) -> bool {
    let r = reason.trim();
    // ASCII only: another spelling (a no-break space, a look-alike letter) is a reason nobody verified
    r.is_ascii() && CONFIRMABLE_CLI_REASONS.iter().any(|p| r.starts_with(p))
}

/// The CLI prompt reasons a person may allow: an ALLOW-LIST of the texts that were seen in the owner's runs. The first five are about the
/// CLI's own text matching; the last four are the CLI's last-resort guards that a person used to answer in Ask mode (a substitution, a
/// `find -delete`, a `..` path, a path outside its directories): the policy has already judged every path it can see, and the card shows the
/// command. Everything else (the CLI's sensitive-file prompt for files that run code later, a reason a newer CLI adds) stays a refusal.
pub const CONFIRMABLE_CLI_REASONS: &[&str] = &[
    "Contains brace with quote character",
    "Compound command contains cd with output redirection",
    "Parser skipped input between top-level statements",
    "Parser aborted",
    "Contains zsh <N-M> numeric-range glob",
    "Contains command_substitution",
    "find with '-delete'",
    "Path contains '..' traversal",
    "Path is outside allowed working directories",
];

/// Basenames a person may allow, inside a folder of the run. A positive list: the credential files of OTHER tools (`.npmrc`, `.netrc`,
/// `.git-credentials`, history files, `id_rsa*`, `id_ed25519*`, `.vault-token`, `.pypirc`, `.terraformrc`, `.credentials.json`) stay tier 1
/// even when a repository happens to contain one.
pub fn confirmable_secret_name(base: &str) -> bool {
    let b = base.to_ascii_lowercase();
    if b.ends_with(".pub") || b == ".envrc" {
        return false;
    }
    // (a name that an exact entry of the never-read list also matches, `id_rsa.pem` or `id_ed25519.key`, is a private key by name: tier 1)
    b == ".env"
        || b.starts_with(".env.")
        || b == "google-services.json"
        || b == "credentials.json"
        || ([".pem", ".key", ".p8", ".p12", ".pfx", ".jks", ".keystore"].iter().any(|e| b.ends_with(e) && b.len() > e.len()) && super::paths::secret_by_extension_only(&b))
}

/// A `.env` file for a WRITE (`protected_reason` says `.env*`): `.env` and `.env.<anything>`, never `.envrc` (direnv runs it).
pub fn confirmable_env_write_name(base: &str) -> bool {
    let b = base.to_ascii_lowercase();
    b == ".env" || b.starts_with(".env.")
}

/// Whether `p` has a confirmable secret file name.
pub fn confirmable_secret_path(p: &Path) -> bool {
    p.file_name().is_some_and(|n| confirmable_secret_name(&n.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_rules_are_tier_one() {
        assert_eq!(tier_of("something.new"), Tier::Never);
        assert_eq!(tier_of("git.add-all"), Tier::Never);
        // a rule that is partly tier 2 is tier 1 as a whole: the offer is made by the code that checks the variant
        assert_eq!(tier_of("read.never-read"), Tier::Never);
    }

    #[test]
    fn every_rule_id_in_the_sources_is_classified() {
        let sources = [
            include_str!("decide.rs"),
            include_str!("hardstop.rs"),
            include_str!("hardstop/facts.rs"),
            include_str!("hardstop/scripts.rs"),
            include_str!("hardstop/protected_args.rs"),
            include_str!("hardstop/vars.rs"),
            include_str!("computer.rs"),
        ];
        let mut found = std::collections::BTreeSet::new();
        for src in sources {
            for call in ["hard_stop(\"", "stop(\"", "cf_stop(\"", "stop_confirmable(\"", "hard_stop_offer(eff, \"", "computer_stop(\"", "cx.card(\""] {
                for part in src.split(call).skip(1) {
                    if let Some(id) = part.split('"').next() {
                        // (the test module of this very file is not among the sources)
                        if id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-')) && id.contains('.') {
                            found.insert(id.to_string());
                        }
                    }
                }
            }
        }
        assert!(found.len() > 40, "the scan found {} ids", found.len());
        for id in &found {
            assert!(CLASSIFICATION.iter().any(|r| r.rule == id), "rule id {id} is not classified in policy/confirm.rs and docs/safety.md");
        }
        for r in CLASSIFICATION {
            assert!(found.contains(r.rule) || r.rule == "cli.prompt-denied", "{} is classified but no longer exists", r.rule);
        }
    }

    #[test]
    fn a_tier_two_variant_always_has_a_tier_one_row_of_the_same_rule() {
        // The rules of `policy::computer` are cards through and through: their tier-1 neighbours are rules of their own (`chrome.sensitive-origin`,
        // `computer.*`, `term.control`, ...), so they have no tier-1 row under the same id. Anything else keeps the invariant.
        const ONLY_CARD: &[&str] = &["chrome.origin", "chrome.sensitive-category", "chrome.unknown-origin", "chrome.js", "chrome.network-read", "chrome.record", "chrome.batch", "term.session"];
        for r in CLASSIFICATION.iter().filter(|r| r.tier == Tier::Confirm) {
            assert!(r.variant.is_some());
            let has_never = CLASSIFICATION.iter().any(|o| o.rule == r.rule && o.tier == Tier::Never && o.variant.is_none());
            // (cli.prompt-denied keeps its tier-1 part in `cli_reason_confirmable`)
            assert!(has_never || r.rule == "cli.prompt-denied" || ONLY_CARD.contains(&r.rule), "{}", r.rule);
        }
    }

    #[test]
    fn the_secret_names_a_person_may_allow() {
        for n in [".env", ".env.local", ".env.production", "server.pem", "AuthKey_X.p8", "a.key", "x.p12", "s.pfx", "t.jks", "r.keystore", "google-services.json", "credentials.json"] {
            assert!(confirmable_secret_name(n), "{n}");
        }
        for n in ["id_rsa.pem", "id_rsa.key", "id_ed25519.pem", "id_ed25519.key", ".npmrc", ".netrc", ".git-credentials", ".zsh_history", ".bash_history", "id_rsa", "id_rsa.old", "id_ed25519", ".vault-token", ".pypirc", ".terraformrc", ".credentials.json", ".envrc", "id.pub", "key", ".key", "notes.txt"] {
            assert!(!confirmable_secret_name(n), "{n}");
        }
    }

    #[test]
    fn the_cli_reasons_that_stay_refusals() {
        assert!(cli_reason_confirmable("Contains brace with quote character (expansion obfuscation)"));
        for r in [
            "Claude requested permissions to edit /home/u/.bashrc which is a sensitive file.",
            // a no-break space or a look-alike letter in an otherwise allowed text
            "Contains brace with quote\u{a0}character (expansion obfuscation)",
            "Contains brace with quote charаcter",
            "Claude requested permissions to edit /x which is a sensitive\u{a0}file.",
        ] {
            assert!(!cli_reason_confirmable(r), "{r}");
        }
        assert!(cli_reason_confirmable("Compound command contains cd with output redirection - manual approval required to prevent path resolution bypass"));
        assert!(!cli_reason_confirmable("Claude requested permissions to edit /home/u/.bashrc which is a sensitive file."));
        assert!(!cli_reason_confirmable(""));
        assert!(!cli_reason_confirmable("path outside the run's folders: /etc"));
        // the CLI's last-resort guards are a question now (the card shows the command)
        for r in [
            "Contains command_substitution",
            "Path contains '..' traversal after a directory segment, which may follow a symlink outside the working directory",
            "find with '-delete' executes commands or modifies files",
            "Path is outside allowed working directories",
        ] {
            assert!(cli_reason_confirmable(r), "{r}");
        }
    }

    #[test]
    fn a_grant_names_one_thing() {
        let once = StopGrant { kind: ConfirmKind::SecretFile, scope: "/r/.env".into(), tool_id: Some("t1".into()), like: None };
        assert!(once.covers(ConfirmKind::SecretFile, "/r/.env", "t1"));
        assert!(!once.covers(ConfirmKind::SecretFile, "/r/.env", "t2"));
        assert!(!once.covers(ConfirmKind::SecretFile, "/r/other.env", "t1"));
        assert!(!once.covers(ConfirmKind::CliPrompt, "/r/.env", "t1"));
        let run = StopGrant { kind: ConfirmKind::SecretFile, scope: ALL_OF_KIND.into(), tool_id: None, like: None };
        assert!(run.covers(ConfirmKind::SecretFile, "/anything", "t9"));
        assert!(!run.covers(ConfirmKind::CliPrompt, "x", "t9"));
    }

    #[test]
    fn a_like_grant_matches_only_its_pattern() {
        let p = |head: &[&str], dir: Option<&str>, role: Option<&str>| LikePattern { kind: "exec".into(), head: head.iter().map(|s| s.to_string()).collect(), dir: dir.map(str::to_string), role: role.map(str::to_string) };
        let g = StopGrant { kind: ConfirmKind::Command, scope: String::new(), tool_id: None, like: Some(p(&["npm", "run", "test"], Some("/r/app"), None)) };
        assert!(g.covers_like(ConfirmKind::Command, &p(&["npm", "run", "test"], Some("/r/app"), None)));
        assert!(g.covers_like(ConfirmKind::Command, &p(&["npm", "run", "test"], Some("/r/app/sub"), None)));
        assert!(!g.covers_like(ConfirmKind::Command, &p(&["npm", "run", "test"], Some("/r/application"), None)), "a component, not a prefix");
        assert!(!g.covers_like(ConfirmKind::Command, &p(&["npm", "run", "test"], Some("/r"), None)));
        assert!(!g.covers_like(ConfirmKind::Command, &p(&["npm", "run", "test-evil"], Some("/r/app"), None)));
        assert!(!g.covers_like(ConfirmKind::Command, &p(&["npm", "run", "test"], Some("/r/app"), Some("helper"))), "another role");
        assert!(!g.covers_like(ConfirmKind::Tool, &p(&["npm", "run", "test"], Some("/r/app"), None)));
        assert!(!g.covers(ConfirmKind::Command, "", "t1"), "a like grant never matches by scope");
        let once = StopGrant { tool_id: Some("t1".into()), ..g.clone() };
        assert!(!once.covers_like(ConfirmKind::Command, &p(&["npm", "run", "test"], Some("/r/app"), None)));
    }
}
