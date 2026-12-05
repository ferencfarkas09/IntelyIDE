//! The git effect of a delivery. It runs only after `Engine::authorize_deliver` accepted the person's click and returned a
//! permit, and it does exactly what the confirmation dialog showed: [`plan`] describes it (the commit message, the target
//! branch, the remote URL, the files and the diffstat), [`execute`] refuses when the plan changed since the person saw it.
//!
//! How it is done, and why:
//!
//! * The commit is built with plumbing on a **temporary index**: the working copy, the checked-out branch and the real index
//!   are never touched, so a failed delivery leaves nothing to clean up in the person's checkout. Only the files the dialog
//!   listed are added, by explicit path (`GIT_LITERAL_PATHSPECS`), never `-A` of the tree. Repository hooks do not run for a
//!   commit made this way (a `pre-push` hook still runs on the push); this is stated in `docs/loops.md`.
//! * The commit goes to a **new local branch** `loop/<run-id>` (it must not exist: nothing is ever overwritten), created with
//!   `update-ref` against the all-zero old value. A failed push removes that branch again.
//! * The push is `refs/heads/<source>:refs/heads/<target>`. **Never a force push**: no `+`, no `--force*`; a non-fast-forward
//!   fails. The target is the same new `loop/<run-id>` branch unless the person chose another; a target that matches the
//!   protected or live patterns, or the remote's default branch, needs the extra confirmation (the exact branch name typed or
//!   ticked: `confirm_protected`) - the same rule as the IDE's own Push (`jail::check_live_push`).
//! * Every git call goes through `hardened_git`, the jail's `check_op` / `check_git` and its environment (read-only and test
//!   jails refuse; a network push is refused by the jail outside a fixture).
//! * Files the commit guard would block (secrets, build junk, huge new files) are never added; they are listed in the plan.
//!   A TRACKED file with a secret-looking name (a modified `.env`, `.npmrc`) is blocked too, unless the person ticks that file
//!   in the dialog (`confirm_sensitive`); a file that is not a regular file at add time (a symlink or folder swapped in) is
//!   never added.
//! * The commit is **unsigned** (`commit.gpgsign` is not used) and **repository hooks other than `pre-push` do not run**; the
//!   dialog says so. It carries a `Signed-off-by:` trailer for the configured `user.name`/`user.email` (checked in the plan,
//!   before the click is spent). It never carries an AI or `Co-Authored-By` trailer.
//! * A push that fails or times out is NOT "nothing happened": the remote may hold the commit. The local branch and a small
//!   record stay, the run stays in `delivering`, and the person decides ([`remote_check`] is a read-only help);
//!   [`discard_attempt`] removes what this run made when they say it did not happen.
//! * The remote URLs are shown and stored with credentials removed ([`redact_text`]); every push URL is listed.
//!
//! No pull request is made here. The IDE's own PR panel (`intely-gitx`, human-initiated) starts from the pushed branch; the
//! result carries a compare URL for GitHub-style remotes as the fallback.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use intely_core::exec::{hardened_git, pinned_git_path};
use intely_core::guard::classify;
use intely_core::jail::{check_live_push, matches_live, Jail};
use intely_core::GuardState;
use intely_gitx::proc::{self, Out};
use intely_loops::store::sha256_hex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeliverError {
    #[error("{0}")]
    Refused(String),
    /// Nothing was changed anywhere.
    #[error("{0}")]
    Failed(String),
    /// The push failed or timed out. The remote may nevertheless hold the commit, so the local branch is kept and the run
    /// stays in `delivering`: the person says whether it happened.
    #[error("{0}")]
    PushFailed(String),
    #[error("the files or the target changed since the confirmation was shown")]
    PlanChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    /// `A` new, `M` changed, `D` deleted.
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffStat {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

/// What the confirmation dialog shows, verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverPlan {
    pub repo_id: String,
    pub remote: String,
    /// The first push URL, credentials removed.
    pub remote_url: String,
    /// EVERY push URL of the remote (`git push` goes to all of them), credentials removed.
    pub remote_urls: Vec<String>,
    /// The new local branch the commit is made on (`loop/<run-id>`).
    pub source_branch: String,
    /// The remote branch that is pushed.
    pub target_branch: String,
    /// The branch the repository has checked out now (informational).
    pub current_branch: Option<String>,
    pub default_branch: Option<String>,
    /// The target is protected, live or the remote's default branch: delivering needs the extra confirmation.
    pub needs_protected_confirm: bool,
    /// The exact commit message.
    pub message: String,
    pub files: Vec<FileChange>,
    /// Files left out by the commit guard (and tracked secret-named files that were not ticked).
    pub blocked: Vec<String>,
    /// Changed tracked files with a secret-looking name: in `files` only when ticked, otherwise in `blocked`.
    pub sensitive: Vec<String>,
    /// The `Signed-off-by` identity (from `user.name` / `user.email`).
    pub signed_off_by: String,
    /// Always true: `commit.gpgsign` is not used.
    pub unsigned: bool,
    /// Always true: only the `pre-push` hook runs.
    pub hooks_skipped: bool,
    pub diffstat: DiffStat,
    /// Hash of everything above and of the files' contents; `execute` checks it.
    pub plan_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverResult {
    pub branch: String,
    pub commit: String,
    /// Credentials removed.
    pub remote_url: String,
    #[serde(default)]
    pub remote_urls: Vec<String>,
    /// A browser link that opens the comparison (GitHub-style remotes); the IDE's PR panel is the other way on.
    pub compare_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeliverInput<'a> {
    pub repo_id: &'a str,
    pub repo: &'a Path,
    pub run_id: &'a str,
    /// First line of the commit message (the Deliver step's title).
    pub title: &'a str,
    pub remote: &'a str,
    /// Another remote branch than the default `loop/<run-id>`.
    pub target_branch: Option<&'a str>,
    /// `protectedBranches` plus the repo's live branches.
    pub live_patterns: &'a [String],
    /// Tracked secret-named files the person ticked in the dialog.
    pub confirm_sensitive: &'a [String],
}

pub fn valid_branch(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with(['-', '/', '.'])
        && !s.ends_with(['/', '.'])
        && !s.ends_with(".lock")
        && !s.contains("..")
        && !s.contains("//")
        && !s.contains("@{")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c))
}

/// Variables that would redirect git away from the repo given with `-C` (core's `exec.rs` scrubs the same ones).
const SCRUBBED_ENV: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
];

/// Removes `user[:password]@` from every `scheme://` URL in `s` (a token as the user name of an `https` URL too). A user name
/// alone on `ssh://` or `git://` is not a secret and stays.
pub fn redact_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c == '/' || c.is_whitespace() || "'\"?#".contains(c))
            .unwrap_or(tail.len());
        let (auth, after) = tail.split_at(end);
        match auth.rfind('@') {
            Some(at) => {
                let user = &auth[..at];
                let web = ["http://", "https://", "ftp://", "ftps://"]
                    .iter()
                    .any(|p| head.to_ascii_lowercase().ends_with(p));
                if user.contains(':') || web {
                    out.push_str("***");
                    out.push_str(&auth[at..]);
                } else {
                    out.push_str(auth);
                }
            }
            None => out.push_str(auth),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn git_command(
    jail: &Jail,
    repo: &Path,
    args: &[&str],
    env: &[(&str, &str)],
) -> std::process::Command {
    let mut cmd = hardened_git(pinned_git_path());
    // Variables that would redirect git away from the repo given with `-C` (the same list as core's `exec.rs`).
    for k in SCRUBBED_ENV {
        cmd.env_remove(k);
    }
    cmd.args(jail.config_args());
    cmd.args([
        "-c",
        "gc.auto=0",
        "-c",
        "maintenance.auto=false",
        "--no-optional-locks",
        "-C",
    ])
    .arg(repo)
    .args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("GIT_LITERAL_PATHSPECS", "1");
    for (k, v) in jail.env() {
        cmd.env(k, v);
    }
    for k in jail.removed_env() {
        cmd.env_remove(k);
    }
    // last: the caller's own variables (the temporary index, the identity) are deliberate
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd
}

fn git(
    jail: &Jail,
    repo: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    secs: u64,
) -> Result<Out, DeliverError> {
    jail.check_git(repo, args)
        .map_err(|e| DeliverError::Refused(e.message))?;
    let cmd = git_command(jail, repo, args, env);
    proc::run(cmd, Duration::from_secs(secs)).map_err(|e| DeliverError::Failed(e.message))
}

fn ok_text(jail: &Jail, repo: &Path, args: &[&str]) -> Result<String, DeliverError> {
    let o = git(jail, repo, args, &[], 30)?;
    if o.ok {
        Ok(o.stdout.trim().to_owned())
    } else {
        Err(DeliverError::Failed(format!(
            "git {}: {}",
            args.first().copied().unwrap_or(""),
            o.stderr.trim()
        )))
    }
}

fn try_text(jail: &Jail, repo: &Path, args: &[&str]) -> Option<String> {
    git(jail, repo, args, &[], 30)
        .ok()
        .filter(|o| o.ok)
        .map(|o| o.stdout.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// `<run-id>` of `loop/<run-id>`.
pub fn source_branch(run_id: &str) -> String {
    format!("loop/{run_id}")
}

pub fn commit_message(title: &str, run_id: &str, loop_id_hint: &str) -> String {
    let first: String = title
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(100)
        .collect();
    let first = if first.is_empty() {
        "Loop result".to_string()
    } else {
        first
    };
    format!("{first}\n\nDelivered from a loop run ({loop_id_hint}, run {run_id}).")
}

/// What the working copy changed: the files to commit, the files left out, and the tracked secret-named ones.
struct Changes {
    files: Vec<FileChange>,
    blocked: Vec<String>,
    sensitive: Vec<String>,
}

/// Changed files of the working copy (staged, unstaged and untracked), minus what the guard blocks. A changed TRACKED file
/// with a secret-looking name is `sensitive`: it is included only when `confirm_sensitive` lists it, otherwise blocked. A
/// path that is a symlink or a folder is never listed (it is blocked).
fn changed_files(
    jail: &Jail,
    repo: &Path,
    confirm_sensitive: &[String],
) -> Result<Changes, DeliverError> {
    let o = git(
        jail,
        repo,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
        &[],
        60,
    )?;
    if !o.ok {
        return Err(DeliverError::Failed(format!(
            "git status: {}",
            o.stderr.trim()
        )));
    }
    let mut ch = Changes {
        files: Vec::new(),
        blocked: Vec::new(),
        sensitive: Vec::new(),
    };
    let mut seen = BTreeSet::new();
    for entry in o.stdout.split('\0').filter(|e| e.len() > 3) {
        let (xy, path) = (&entry[..2], &entry[3..]);
        if !seen.insert(path.to_string())
            || path.starts_with("../")
            || path.starts_with('/')
            || path.contains("/../")
        {
            continue;
        }
        let status = match (xy.as_bytes()[0], xy.as_bytes()[1]) {
            (b'?', _) | (b'A', _) => "A",
            (b'D', _) | (_, b'D') => "D",
            _ => "M",
        };
        let is_new = status == "A";
        let size = std::fs::metadata(repo.join(path)).ok().map(|m| m.len());
        if status != "D" && !is_regular_file(&repo.join(path)) {
            ch.blocked.push(path.to_string());
            continue;
        }
        let file = FileChange {
            path: path.to_string(),
            status: status.into(),
        };
        match classify(path, is_new, size) {
            GuardState::Ok => ch.files.push(file),
            GuardState::Sensitive if status != "D" => {
                ch.sensitive.push(path.to_string());
                if confirm_sensitive.iter().any(|c| c == path) {
                    ch.files.push(file);
                } else {
                    ch.blocked.push(path.to_string());
                }
            }
            GuardState::Sensitive => ch.files.push(file),
            _ => ch.blocked.push(path.to_string()),
        }
    }
    ch.files.sort_by(|a, b| a.path.cmp(&b.path));
    ch.blocked.sort();
    ch.sensitive.sort();
    Ok(ch)
}

/// A regular file, not a symlink and not a folder (looked at without following links).
fn is_regular_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file())
}

/// The configured identity the commit is signed off with. Checked in the plan, before the person's click is spent.
fn identity(jail: &Jail, repo: &Path) -> Result<(String, String), DeliverError> {
    let get = |k: &str| try_text(jail, repo, &["config", "--get", k]);
    let ok = |v: &str| !v.chars().any(|c| c.is_control() || c == '<' || c == '>');
    match (get("user.name"), get("user.email")) {
        (Some(n), Some(e)) if ok(&n) && ok(&e) => Ok((n, e)),
        _ => Err(DeliverError::Refused(
            "git has no usable user.name and user.email for this repository: set them (git config user.name / user.email); the commit is signed off with them".into(),
        )),
    }
}

/// Every push URL of `remote`, as git has them (credentials still in them: only [`redact_text`]ed copies leave this module).
fn push_urls(jail: &Jail, repo: &Path, remote: &str) -> Result<Vec<String>, DeliverError> {
    let t = ok_text(
        jail,
        repo,
        &["remote", "get-url", "--push", "--all", remote],
    )
    .map_err(|_| {
        DeliverError::Refused(format!("the repository has no remote called `{remote}`"))
    })?;
    let v: Vec<String> = t
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    if v.is_empty() {
        return Err(DeliverError::Refused(format!(
            "the remote `{remote}` has no push URL"
        )));
    }
    Ok(v)
}

fn diffstat(jail: &Jail, repo: &Path, files: &[FileChange]) -> DiffStat {
    let mut st = DiffStat {
        files: u32::try_from(files.len()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    let tracked = try_text(jail, repo, &["diff", "--numstat", "HEAD"]).unwrap_or_default();
    let mut counted = BTreeSet::new();
    for l in tracked.lines() {
        let mut p = l.splitn(3, '\t');
        let (a, d, path) = (
            p.next().unwrap_or(""),
            p.next().unwrap_or(""),
            p.next().unwrap_or(""),
        );
        if files.iter().any(|f| f.path == path) {
            st.insertions += a.parse::<u32>().unwrap_or(0);
            st.deletions += d.parse::<u32>().unwrap_or(0);
            counted.insert(path.to_string());
        }
    }
    for f in files
        .iter()
        .filter(|f| f.status == "A" && !counted.contains(&f.path))
    {
        if let Ok(b) = crate::fsutil::read_capped(&repo.join(&f.path), 2 << 20) {
            st.insertions += u32::try_from(b.iter().filter(|c| **c == b'\n').count()).unwrap_or(0);
        }
    }
    st
}

fn remote_default(jail: &Jail, repo: &Path, remote: &str) -> Option<String> {
    let r = format!("refs/remotes/{remote}/HEAD");
    try_text(jail, repo, &["symbolic-ref", "--short", "-q", &r])
        .and_then(|s| s.strip_prefix(&format!("{remote}/")).map(str::to_owned))
}

/// Describes the delivery. Changes nothing.
pub fn plan(jail: &Jail, i: &DeliverInput, loop_id: &str) -> Result<DeliverPlan, DeliverError> {
    jail.check_op("loops_deliver", i.repo)
        .map_err(|e| DeliverError::Refused(e.message))?;
    if !valid_branch(i.remote) {
        return Err(DeliverError::Refused("not a valid remote name".into()));
    }
    let source = source_branch(i.run_id);
    let target = i
        .target_branch
        .map(str::to_owned)
        .unwrap_or_else(|| source.clone());
    if !valid_branch(&source) || !valid_branch(&target) {
        return Err(DeliverError::Refused("not a valid branch name".into()));
    }
    let raw_urls = push_urls(jail, i.repo, i.remote)?;
    let head = ok_text(jail, i.repo, &["rev-parse", "--verify", "HEAD"])
        .map_err(|_| DeliverError::Refused("the repository has no commit yet".into()))?;
    let default_branch = remote_default(jail, i.repo, i.remote);
    let live = matches_live(i.live_patterns, default_branch.as_deref(), &target);
    let ch = changed_files(jail, i.repo, i.confirm_sensitive)?;
    let (files, blocked) = (ch.files, ch.blocked);
    if files.is_empty() {
        return Err(DeliverError::Refused(
            "nothing to deliver: the working copy has no changes".into(),
        ));
    }
    let (name, email) = identity(jail, i.repo)?;
    let signed_off_by = format!("{name} <{email}>");
    let message = format!(
        "{}\n\nSigned-off-by: {signed_off_by}",
        commit_message(i.title, i.run_id, loop_id)
    );
    let stat = diffstat(jail, i.repo, &files);
    // the hash covers what will be committed: the base commit, every push URL, the target, the message and the content of every file
    let mut h = format!(
        "deliver-plan/2\0{head}\0{}\0{}\0{source}\0{target}\0{message}\0",
        i.remote,
        raw_urls.join("\u{1}")
    );
    for f in &files {
        h.push_str(&f.path);
        h.push('\0');
        h.push_str(&f.status);
        h.push('\0');
        if f.status != "D" {
            let blob = try_text(jail, i.repo, &["hash-object", "--", &f.path]).unwrap_or_default();
            h.push_str(&blob);
        }
        h.push('\0');
    }
    let remote_urls: Vec<String> = raw_urls.iter().map(|u| redact_text(u)).collect();
    let remote_url = remote_urls[0].clone();
    Ok(DeliverPlan {
        repo_id: i.repo_id.to_string(),
        remote: i.remote.to_string(),
        remote_url,
        remote_urls,
        source_branch: source,
        target_branch: target,
        current_branch: try_text(jail, i.repo, &["symbolic-ref", "--short", "-q", "HEAD"]),
        default_branch,
        needs_protected_confirm: live,
        message,
        files,
        blocked,
        sensitive: ch.sensitive,
        signed_off_by,
        unsigned: true,
        hooks_skipped: true,
        diffstat: stat,
        plan_hash: sha256_hex(h.as_bytes()),
    })
}

/// A GitHub-style compare link for `branch`, from the remote URL (`https://host/o/r(.git)` or `git@host:o/r(.git)`).
pub fn compare_url(remote_url: &str, base: Option<&str>, branch: &str) -> Option<String> {
    let u = remote_url.trim();
    let (host, path) = if let Some(rest) = u.strip_prefix("https://") {
        let rest = rest.split_once('@').map(|(_, r)| r).unwrap_or(rest);
        rest.split_once('/')?
    } else if let Some(rest) = u.strip_prefix("git@") {
        rest.split_once(':')?
    } else {
        u.strip_prefix("ssh://git@")?.split_once('/')?
    };
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    if host != "github.com"
        || path.split('/').count() != 2
        || !path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
    {
        return None;
    }
    Some(match base {
        Some(b) if valid_branch(b) => {
            format!("https://github.com/{path}/compare/{b}...{branch}?expand=1")
        }
        _ => format!("https://github.com/{path}/compare/{branch}?expand=1"),
    })
}

/// What this run made in the repository, written before the branch is created so that a crash leaves a way to clean up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Attempt {
    commit: String,
    source_branch: String,
    target_branch: String,
    remote: String,
}

fn attempt_path(git_dir: &str, run_id: &str) -> PathBuf {
    PathBuf::from(git_dir).join(format!("loops-delivery-{run_id}"))
}

fn index_path(git_dir: &str, run_id: &str) -> PathBuf {
    PathBuf::from(git_dir).join(format!("loops-index-{run_id}"))
}

/// Does the delivery. `expected_hash` is the plan hash the person saw; `confirm_protected` is the exact target branch name
/// when the person gave the extra confirmation.
pub fn execute(
    jail: &Jail,
    i: &DeliverInput,
    loop_id: &str,
    expected_hash: &str,
    confirm_protected: Option<&str>,
) -> Result<DeliverResult, DeliverError> {
    if !intely_loops::valid_id(i.run_id) {
        return Err(DeliverError::Refused("not a valid run id".into()));
    }
    let p = plan(jail, i, loop_id)?;
    if p.plan_hash != expected_hash {
        return Err(DeliverError::PlanChanged);
    }
    check_live_push(
        p.needs_protected_confirm,
        &p.target_branch,
        confirm_protected,
        false,
    )
    .map_err(|e| DeliverError::Refused(e.message))?;
    let head = ok_text(jail, i.repo, &["rev-parse", "--verify", "HEAD"])?;
    let local_ref = format!("refs/heads/{}", p.source_branch);
    if try_text(jail, i.repo, &["rev-parse", "--verify", "-q", &local_ref]).is_some() {
        return Err(DeliverError::Refused(format!(
            "the branch `{}` already exists here; delivery never overwrites a branch",
            p.source_branch
        )));
    }
    let git_dir = ok_text(jail, i.repo, &["rev-parse", "--absolute-git-dir"])?;
    let index = index_path(&git_dir, i.run_id);
    let index_s = index.to_string_lossy().into_owned();
    let result = commit_and_push(
        jail,
        i,
        loop_id,
        expected_hash,
        &p,
        &head,
        &local_ref,
        &index_s,
        &git_dir,
    );
    let _ = std::fs::remove_file(&index);
    result
}

#[allow(clippy::too_many_arguments)]
fn commit_and_push(
    jail: &Jail,
    i: &DeliverInput,
    loop_id: &str,
    expected_hash: &str,
    p: &DeliverPlan,
    head: &str,
    local_ref: &str,
    index: &str,
    git_dir: &str,
) -> Result<DeliverResult, DeliverError> {
    let (name, email) = identity(jail, i.repo)?;
    let env = [
        ("GIT_INDEX_FILE", index),
        ("GIT_AUTHOR_NAME", name.as_str()),
        ("GIT_AUTHOR_EMAIL", email.as_str()),
        ("GIT_COMMITTER_NAME", name.as_str()),
        ("GIT_COMMITTER_EMAIL", email.as_str()),
    ];
    let must = |args: &[&str], secs: u64| -> Result<Out, DeliverError> {
        let o = git(jail, i.repo, args, &env, secs)?;
        if o.ok {
            Ok(o)
        } else {
            Err(DeliverError::Failed(format!(
                "git {}: {}",
                args.first().copied().unwrap_or(""),
                redact_text(o.stderr.trim())
            )))
        }
    };
    must(&["read-tree", head], 60)?;
    // The last look before the add: the plan is still what the person saw, and every listed path is still a regular file
    // (a folder or a symlink swapped in since would make `add` follow it).
    let again = plan(jail, i, loop_id)?;
    if again.plan_hash != expected_hash {
        return Err(DeliverError::PlanChanged);
    }
    for f in p.files.iter().filter(|f| f.status != "D") {
        if !is_regular_file(&i.repo.join(&f.path)) {
            return Err(DeliverError::PlanChanged);
        }
    }
    for chunk in p.files.chunks(200) {
        let mut args: Vec<&str> = vec!["add", "-A", "--"];
        args.extend(chunk.iter().map(|f| f.path.as_str()));
        must(&args, 120)?;
    }
    let tree = must(&["write-tree"], 60)?.stdout.trim().to_owned();
    let commit = must(&["commit-tree", &tree, "-p", head, "-m", &p.message], 60)?
        .stdout
        .trim()
        .to_owned();
    if commit.len() < 40 {
        return Err(DeliverError::Failed(
            "git commit-tree returned no commit".into(),
        ));
    }
    // Written BEFORE the branch exists: whatever happens next, the commit this run made is on record.
    let att = Attempt {
        commit: commit.clone(),
        source_branch: p.source_branch.clone(),
        target_branch: p.target_branch.clone(),
        remote: p.remote.clone(),
    };
    crate::fsutil::write_private(
        &attempt_path(git_dir, i.run_id),
        &serde_json::to_vec(&att).expect("serialises"),
    )
    .map_err(|e| DeliverError::Failed(format!("cannot record the delivery: {e}")))?;
    // create the local branch only if it does not exist (all-zero old value)
    let zero = "0".repeat(commit.len());
    if let Err(e) = must(&["update-ref", local_ref, &commit, &zero], 30) {
        let _ = std::fs::remove_file(attempt_path(git_dir, i.run_id));
        return Err(e);
    }
    let refspec = format!("{local_ref}:refs/heads/{}", p.target_branch);
    let pushed = git(
        jail,
        i.repo,
        &["push", "--porcelain", &p.remote, &refspec],
        &[],
        180,
    );
    match pushed {
        Ok(o) if o.ok => {
            let _ = std::fs::remove_file(attempt_path(git_dir, i.run_id));
            Ok(DeliverResult {
                branch: p.target_branch.clone(),
                compare_url: compare_url(
                    &p.remote_url,
                    p.default_branch.as_deref(),
                    &p.target_branch,
                ),
                remote_url: p.remote_url.clone(),
                remote_urls: p.remote_urls.clone(),
                commit,
            })
        }
        // A failed or timed-out push is NOT "nothing happened": the remote may hold the commit. The local branch and the
        // record stay; the person decides (see `remote_check` and `discard_attempt`).
        Ok(o) => Err(DeliverError::PushFailed(format!(
            "git push: {}",
            redact_text(o.stderr.trim())
        ))),
        Err(e) => Err(DeliverError::PushFailed(redact_text(&e.to_string()))),
    }
}

/// What a person's "it did not happen" removes: the leftovers of THIS run only (its temporary index, and the local branch
/// `loop/<run>` when it still points at the commit this run recorded). Returns what was kept and why.
pub fn discard_attempt(
    jail: &Jail,
    repo: &Path,
    run_id: &str,
) -> Result<Option<String>, DeliverError> {
    if !intely_loops::valid_id(run_id) {
        return Err(DeliverError::Refused("not a valid run id".into()));
    }
    let git_dir = ok_text(jail, repo, &["rev-parse", "--absolute-git-dir"])?;
    let _ = std::fs::remove_file(index_path(&git_dir, run_id));
    let rec = attempt_path(&git_dir, run_id);
    let Some(att) = crate::fsutil::read_capped(&rec, 1 << 16)
        .ok()
        .and_then(|b| serde_json::from_slice::<Attempt>(&b).ok())
    else {
        return Ok(None);
    };
    let source = source_branch(run_id);
    let local_ref = format!("refs/heads/{source}");
    if att.source_branch != source || !valid_branch(&source) {
        return Ok(Some(
            "the record does not match this run; nothing was removed".into(),
        ));
    }
    let tip = try_text(jail, repo, &["rev-parse", "--verify", "-q", &local_ref]);
    let kept = match tip {
        None => None,
        Some(t) if t == att.commit => {
            // compare-and-delete: only if it still is the commit this run made
            let o = git(
                jail,
                repo,
                &["update-ref", "-d", &local_ref, &att.commit],
                &[],
                30,
            )?;
            (!o.ok).then(|| format!("the branch `{source}` could not be removed: {}", o.stderr.trim()))
        }
        Some(_) => Some(format!(
            "the branch `{source}` points at another commit than this run made, so it was left alone"
        )),
    };
    if kept.is_none() {
        let _ = std::fs::remove_file(&rec);
    }
    Ok(kept)
}

/// What a read-only look at the remote shows about an interrupted delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCheck {
    pub remote: String,
    pub target_branch: String,
    /// The commit the remote has on the target branch now, if any.
    pub remote_commit: Option<String>,
    /// The commit this run made.
    pub local_commit: String,
    /// The remote's branch is exactly this run's commit: it was delivered.
    pub delivered: bool,
}

/// `git ls-remote` of the target branch: read only, changes nothing (it asks the remote's fetch URL).
pub fn remote_check(jail: &Jail, repo: &Path, run_id: &str) -> Result<RemoteCheck, DeliverError> {
    if !intely_loops::valid_id(run_id) {
        return Err(DeliverError::Refused("not a valid run id".into()));
    }
    jail.check_op("loops_deliver", repo)
        .map_err(|e| DeliverError::Refused(e.message))?;
    let git_dir = ok_text(jail, repo, &["rev-parse", "--absolute-git-dir"])?;
    let att: Attempt = crate::fsutil::read_capped(&attempt_path(&git_dir, run_id), 1 << 16)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| {
            DeliverError::Refused("this IDE has no record of a push for this run".into())
        })?;
    if !valid_branch(&att.remote) || !valid_branch(&att.target_branch) {
        return Err(DeliverError::Refused("the record is not valid".into()));
    }
    let r = format!("refs/heads/{}", att.target_branch);
    let o = git(
        jail,
        repo,
        &["ls-remote", "--heads", &att.remote, &r],
        &[],
        60,
    )?;
    if !o.ok {
        return Err(DeliverError::Failed(format!(
            "git ls-remote: {}",
            redact_text(o.stderr.trim())
        )));
    }
    let remote_commit = o
        .stdout
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .find(|(_, name)| *name == r)
        .map(|(c, _)| c.to_owned());
    Ok(RemoteCheck {
        delivered: remote_commit.as_deref() == Some(att.commit.as_str()),
        remote: att.remote,
        target_branch: att.target_branch,
        remote_commit,
        local_commit: att.commit,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let o = hardened_git("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    struct Repo {
        _dir: tempfile::TempDir,
        work: PathBuf,
        bare: PathBuf,
    }

    fn repo() -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("remote.git");
        let work = dir.path().join("work");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        sh(&bare, &["init", "--bare", "-b", "main"]);
        sh(&work, &["init", "-b", "main"]);
        sh(&work, &["config", "user.name", "T"]);
        sh(&work, &["config", "user.email", "t@example.invalid"]);
        std::fs::write(work.join("a.txt"), "one\n").unwrap();
        sh(&work, &["add", "a.txt"]);
        sh(&work, &["commit", "-m", "first"]);
        sh(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        sh(&work, &["push", "-u", "origin", "main"]);
        sh(&work, &["remote", "set-head", "origin", "main"]);
        Repo {
            _dir: dir,
            work,
            bare,
        }
    }

    fn input<'a>(r: &'a Repo, patterns: &'a [String], target: Option<&'a str>) -> DeliverInput<'a> {
        DeliverInput {
            repo_id: "repo",
            repo: &r.work,
            run_id: "run1",
            title: "Add feature",
            remote: "origin",
            target_branch: target,
            live_patterns: patterns,
            confirm_sensitive: &[],
        }
    }

    fn jail() -> Jail {
        Jail::off()
    }

    #[test]
    fn the_plan_shows_the_message_files_and_diffstat_and_changes_nothing() {
        let r = repo();
        std::fs::write(r.work.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(r.work.join("b.txt"), "x\ny\n").unwrap();
        let before = sh(&r.work, &["status", "--porcelain"]);
        let pats = vec!["main".to_string()];
        let p = plan(&jail(), &input(&r, &pats, None), "my-loop").unwrap();
        assert_eq!(p.source_branch, "loop/run1");
        assert_eq!(p.target_branch, "loop/run1");
        assert!(!p.needs_protected_confirm);
        assert_eq!(
            p.files
                .iter()
                .map(|f| (f.path.as_str(), f.status.as_str()))
                .collect::<Vec<_>>(),
            [("a.txt", "M"), ("b.txt", "A")]
        );
        assert_eq!(
            p.diffstat,
            DiffStat {
                files: 2,
                insertions: 3,
                deletions: 0
            }
        );
        assert!(p.message.starts_with("Add feature\n\n"));
        assert_eq!(p.default_branch.as_deref(), Some("main"));
        assert_eq!(
            sh(&r.work, &["status", "--porcelain"]),
            before,
            "planning changed the checkout"
        );
    }

    #[test]
    fn delivery_pushes_a_new_branch_and_leaves_the_checkout_alone() {
        let r = repo();
        std::fs::write(r.work.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(r.work.join("b.txt"), "new\n").unwrap();
        let pats = vec!["main".to_string()];
        let inp = input(&r, &pats, None);
        let p = plan(&jail(), &inp, "my-loop").unwrap();
        let before = sh(&r.work, &["status", "--porcelain"]);
        let res = execute(&jail(), &inp, "my-loop", &p.plan_hash, None).unwrap();
        assert_eq!(res.branch, "loop/run1");
        assert_eq!(
            sh(&r.work, &["status", "--porcelain"]),
            before,
            "the working copy and index are untouched"
        );
        assert_eq!(sh(&r.work, &["rev-parse", "--abbrev-ref", "HEAD"]), "main");
        // the remote has the branch with exactly the shown files
        let files = sh(&r.bare, &["diff", "--name-status", "main", "loop/run1"]);
        assert!(
            files.contains("M\ta.txt") && files.contains("A\tb.txt"),
            "{files}"
        );
        assert_eq!(
            sh(&r.bare, &["log", "-1", "--format=%B", "loop/run1"])
                .lines()
                .next()
                .unwrap(),
            "Add feature"
        );
        // no leftover temp index
        let git_dir = sh(&r.work, &["rev-parse", "--absolute-git-dir"]);
        assert!(!Path::new(&git_dir).join("loops-index-run1").exists());
    }

    #[test]
    fn a_plan_that_changed_since_the_dialog_is_refused() {
        let r = repo();
        std::fs::write(r.work.join("b.txt"), "new\n").unwrap();
        let pats = vec![];
        let inp = input(&r, &pats, None);
        let p = plan(&jail(), &inp, "l").unwrap();
        std::fs::write(r.work.join("b.txt"), "different\n").unwrap();
        assert_eq!(
            execute(&jail(), &inp, "l", &p.plan_hash, None),
            Err(DeliverError::PlanChanged)
        );
        assert!(sh(&r.bare, &["branch", "--list", "loop/run1"]).is_empty());
    }

    #[test]
    fn the_default_branch_needs_the_extra_confirmation_and_never_a_force_push() {
        let r = repo();
        std::fs::write(r.work.join("b.txt"), "new\n").unwrap();
        let pats = vec!["main".to_string()];
        let inp = input(&r, &pats, Some("main"));
        let p = plan(&jail(), &inp, "l").unwrap();
        assert!(p.needs_protected_confirm);
        assert!(
            matches!(execute(&jail(), &inp, "l", &p.plan_hash, None), Err(DeliverError::Refused(m)) if m.contains("live branch"))
        );
        assert!(matches!(
            execute(&jail(), &inp, "l", &p.plan_hash, Some("other")),
            Err(DeliverError::Refused(_))
        ));
        assert!(
            sh(&r.bare, &["log", "--format=%s", "main"]).lines().count() == 1,
            "main was not touched"
        );
        // with the confirmation it is a fast-forward push of the new commit
        execute(&jail(), &inp, "l", &p.plan_hash, Some("main")).unwrap();
        assert_eq!(
            sh(&r.bare, &["log", "--format=%s", "main"]).lines().count(),
            2
        );
    }

    #[test]
    fn a_failed_push_is_not_nothing_happened_the_branch_and_record_stay_until_the_person_says_so() {
        let r = repo();
        // the remote already has loop/run1 with other history, so the push is refused (never forced)
        sh(&r.work, &["branch", "other"]);
        sh(&r.work, &["checkout", "-q", "other"]);
        std::fs::write(r.work.join("z.txt"), "z\n").unwrap();
        sh(&r.work, &["add", "z.txt"]);
        sh(&r.work, &["commit", "-m", "diverge"]);
        sh(&r.work, &["push", "origin", "other:loop/run1"]);
        sh(&r.work, &["checkout", "-q", "main"]);
        std::fs::write(r.work.join("b.txt"), "new\n").unwrap();
        let pats = vec![];
        let inp = input(&r, &pats, None);
        let p = plan(&jail(), &inp, "l").unwrap();
        let e = execute(&jail(), &inp, "l", &p.plan_hash, None).unwrap_err();
        assert!(matches!(e, DeliverError::PushFailed(_)), "{e:?}");
        assert!(
            !sh(&r.work, &["branch", "--list", "loop/run1"]).is_empty(),
            "the local branch stays: the person decides"
        );
        let git_dir = sh(&r.work, &["rev-parse", "--absolute-git-dir"]);
        assert!(Path::new(&git_dir).join("loops-delivery-run1").exists());
        assert!(!Path::new(&git_dir).join("loops-index-run1").exists());
        assert_eq!(
            sh(&r.bare, &["log", "-1", "--format=%s", "loop/run1"]),
            "diverge",
            "the remote branch is untouched"
        );
        // the read-only check says it did not happen
        let c = remote_check(&jail(), &r.work, "run1").unwrap();
        assert!(!c.delivered);
        assert_eq!(c.target_branch, "loop/run1");
        assert_ne!(c.remote_commit.as_deref(), Some(c.local_commit.as_str()));
        // "it did not happen": only what this run made is removed, and a new delivery is possible again
        assert_eq!(discard_attempt(&jail(), &r.work, "run1").unwrap(), None);
        assert!(sh(&r.work, &["branch", "--list", "loop/run1"]).is_empty());
        assert!(!Path::new(&git_dir).join("loops-delivery-run1").exists());
        sh(&r.bare, &["update-ref", "-d", "refs/heads/loop/run1"]);
        execute(
            &jail(),
            &inp,
            "l",
            &plan(&jail(), &inp, "l").unwrap().plan_hash,
            None,
        )
        .unwrap();
    }

    #[test]
    fn a_crash_between_the_branch_and_the_push_leaves_nothing_that_blocks_the_next_click() {
        let r = repo();
        std::fs::write(r.work.join("b.txt"), "new\n").unwrap();
        let pats = vec![];
        let inp = input(&r, &pats, None);
        let p = plan(&jail(), &inp, "l").unwrap();
        // what a crash after `update-ref` leaves: the branch, the record and the temporary index
        let head = sh(&r.work, &["rev-parse", "HEAD"]);
        let git_dir = sh(&r.work, &["rev-parse", "--absolute-git-dir"]);
        sh(&r.work, &["update-ref", "refs/heads/loop/run1", &head]);
        let rec = Attempt {
            commit: head.clone(),
            source_branch: "loop/run1".into(),
            target_branch: "loop/run1".into(),
            remote: "origin".into(),
        };
        std::fs::write(
            Path::new(&git_dir).join("loops-delivery-run1"),
            serde_json::to_vec(&rec).unwrap(),
        )
        .unwrap();
        std::fs::write(Path::new(&git_dir).join("loops-index-run1"), "x").unwrap();
        assert!(matches!(
            execute(&jail(), &inp, "l", &p.plan_hash, None),
            Err(DeliverError::Refused(m)) if m.contains("already exists")
        ));
        assert_eq!(discard_attempt(&jail(), &r.work, "run1").unwrap(), None);
        assert!(sh(&r.work, &["branch", "--list", "loop/run1"]).is_empty());
        assert!(!Path::new(&git_dir).join("loops-index-run1").exists());
        execute(&jail(), &inp, "l", &p.plan_hash, None).unwrap();
    }

    #[test]
    fn discard_never_removes_a_branch_this_run_did_not_make() {
        let r = repo();
        let git_dir = sh(&r.work, &["rev-parse", "--absolute-git-dir"]);
        // a branch of the same name that the person made themselves, and no record: left alone
        sh(&r.work, &["branch", "loop/run1"]);
        assert_eq!(discard_attempt(&jail(), &r.work, "run1").unwrap(), None);
        assert!(!sh(&r.work, &["branch", "--list", "loop/run1"]).is_empty());
        // a record, but the branch moved on since: left alone, and said so
        let old = sh(&r.work, &["rev-parse", "HEAD"]);
        std::fs::write(r.work.join("n.txt"), "n\n").unwrap();
        sh(&r.work, &["add", "n.txt"]);
        sh(&r.work, &["commit", "-m", "next"]);
        sh(&r.work, &["branch", "-f", "loop/run1", "HEAD"]);
        let rec = Attempt {
            commit: old,
            source_branch: "loop/run1".into(),
            target_branch: "loop/run1".into(),
            remote: "origin".into(),
        };
        std::fs::write(
            Path::new(&git_dir).join("loops-delivery-run1"),
            serde_json::to_vec(&rec).unwrap(),
        )
        .unwrap();
        let kept = discard_attempt(&jail(), &r.work, "run1").unwrap();
        assert!(kept.is_some_and(|m| m.contains("another commit")));
        assert!(!sh(&r.work, &["branch", "--list", "loop/run1"]).is_empty());
        // an invalid run id never reaches a path
        assert!(discard_attempt(&jail(), &r.work, "../x").is_err());
    }

    #[test]
    fn a_tracked_secret_file_is_blocked_unless_the_person_ticks_it() {
        let r = repo();
        std::fs::write(r.work.join(".env"), "A=1\n").unwrap();
        std::fs::write(r.work.join(".npmrc"), "x=1\n").unwrap();
        sh(&r.work, &["add", "-f", ".env", ".npmrc"]);
        sh(&r.work, &["commit", "-m", "tracked"]);
        sh(&r.work, &["push", "origin", "main"]);
        std::fs::write(r.work.join(".env"), "A=2\nSECRET=hunter2\n").unwrap();
        std::fs::write(r.work.join(".npmrc"), "x=2\n").unwrap();
        std::fs::write(r.work.join("b.txt"), "ok\n").unwrap();
        let pats = vec![];
        let p = plan(&jail(), &input(&r, &pats, None), "l").unwrap();
        assert_eq!(p.sensitive, [".env", ".npmrc"]);
        assert_eq!(p.blocked, [".env", ".npmrc"]);
        assert!(p.files.iter().all(|f| f.path == "b.txt"));
        execute(&jail(), &input(&r, &pats, None), "l", &p.plan_hash, None).unwrap();
        let committed = sh(&r.bare, &["diff", "--name-only", "main", "loop/run1"]);
        assert_eq!(committed, "b.txt", "no secret went into the commit");
        // ticking one file includes exactly that file, and changes the plan hash
        sh(&r.bare, &["update-ref", "-d", "refs/heads/loop/run1"]);
        sh(&r.work, &["branch", "-D", "loop/run1"]);
        let tick = vec![".npmrc".to_string()];
        let mut inp = input(&r, &pats, None);
        inp.confirm_sensitive = &tick;
        let p2 = plan(&jail(), &inp, "l").unwrap();
        assert_ne!(p2.plan_hash, p.plan_hash);
        assert_eq!(p2.blocked, [".env"]);
        assert!(p2.files.iter().any(|f| f.path == ".npmrc"));
        // a tick for a path that is not a changed secret file adds nothing
        let bogus = vec!["b.txt".to_string(), "nope".to_string()];
        let mut inp3 = input(&r, &pats, None);
        inp3.confirm_sensitive = &bogus;
        assert_eq!(plan(&jail(), &inp3, "l").unwrap().files.len(), 1);
    }

    #[test]
    fn remote_urls_are_shown_and_stored_without_credentials_and_all_push_urls_are_listed() {
        let r = repo();
        let secret = "ghp_SECRET123";
        sh(
            &r.work,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                &format!("https://user:{secret}@example.invalid/o/r.git"),
            ],
        );
        sh(
            &r.work,
            &[
                "remote",
                "set-url",
                "--add",
                "--push",
                "origin",
                &format!("https://{secret}@mirror.invalid/o/r.git"),
            ],
        );
        std::fs::write(r.work.join("b.txt"), "ok\n").unwrap();
        let pats = vec![];
        let p = plan(&jail(), &input(&r, &pats, None), "l").unwrap();
        assert_eq!(p.remote_urls.len(), 2, "git push goes to every push URL");
        assert!(
            p.remote_urls
                .iter()
                .all(|u| !u.contains(secret) && u.contains("***@")),
            "{:?}",
            p.remote_urls
        );
        assert_eq!(p.remote_url, p.remote_urls[0]);
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains(secret), "{json}");
        // the push fails (no such host); what it says is redacted too
        let e = execute(&jail(), &input(&r, &pats, None), "l", &p.plan_hash, None).unwrap_err();
        assert!(
            matches!(&e, DeliverError::PushFailed(m) if !m.contains(secret)),
            "{e:?}"
        );
    }

    #[test]
    fn redaction_handles_userinfo_in_prose_and_leaves_plain_urls_alone() {
        assert_eq!(
            redact_text("https://u:p@h.example/x.git"),
            "https://***@h.example/x.git"
        );
        assert_eq!(
            redact_text("https://tok@h.example/x"),
            "https://***@h.example/x"
        );
        assert_eq!(
            redact_text("ssh://git@h.example/x"),
            "ssh://git@h.example/x"
        );
        assert_eq!(
            redact_text("git@h.example:o/r.git"),
            "git@h.example:o/r.git"
        );
        assert_eq!(
            redact_text("fatal: unable to access 'https://a:b@h.example/r.git/': 403"),
            "fatal: unable to access 'https://***@h.example/r.git/': 403"
        );
        assert_eq!(
            redact_text("https://h.example/a@b"),
            "https://h.example/a@b"
        );
        assert_eq!(redact_text("no url"), "no url");
    }

    #[test]
    fn the_commit_is_signed_off_unsigned_and_never_carries_an_ai_trailer() {
        let r = repo();
        sh(&r.work, &["config", "user.name", "Ada Lovelace"]);
        sh(&r.work, &["config", "user.email", "ada@example.invalid"]);
        // a signing request in the config must not matter (it is not used, and the dialog says so)
        sh(&r.work, &["config", "commit.gpgsign", "true"]);
        std::fs::write(r.work.join("b.txt"), "ok\n").unwrap();
        let pats = vec![];
        let inp = input(&r, &pats, None);
        let p = plan(&jail(), &inp, "l").unwrap();
        assert!(p.unsigned && p.hooks_skipped);
        assert_eq!(p.signed_off_by, "Ada Lovelace <ada@example.invalid>");
        assert!(p
            .message
            .ends_with("Signed-off-by: Ada Lovelace <ada@example.invalid>"));
        execute(&jail(), &inp, "l", &p.plan_hash, None).unwrap();
        let body = sh(&r.bare, &["log", "-1", "--format=%B", "loop/run1"]);
        assert_eq!(body.trim_end(), p.message);
        assert!(!body.to_lowercase().contains("co-authored-by"));
        assert_eq!(
            sh(&r.bare, &["log", "-1", "--format=%an <%ae>", "loop/run1"]),
            "Ada Lovelace <ada@example.invalid>"
        );
        assert_eq!(
            sh(&r.bare, &["log", "-1", "--format=%G?", "loop/run1"]),
            "N",
            "unsigned"
        );
    }

    #[test]
    fn without_a_usable_identity_the_plan_is_refused_before_anything_is_spent() {
        let r = repo();
        sh(&r.work, &["config", "user.name", ""]);
        std::fs::write(r.work.join("b.txt"), "ok\n").unwrap();
        let pats = vec![];
        let e = plan(&jail(), &input(&r, &pats, None), "l").unwrap_err();
        assert!(
            matches!(&e, DeliverError::Refused(m) if m.contains("user.name")),
            "{e:?}"
        );
    }

    #[test]
    fn git_calls_scrub_the_variables_that_redirect_git() {
        let c = git_command(
            &jail(),
            Path::new("/x"),
            &["status"],
            &[("GIT_INDEX_FILE", "/tmp/ix")],
        );
        let envs: std::collections::HashMap<_, _> = c
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        for k in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_COMMON_DIR",
            "GIT_PREFIX",
        ] {
            assert_eq!(envs.get(k), Some(&None), "{k} must be removed");
        }
        assert_eq!(
            envs.get("GIT_INDEX_FILE"),
            Some(&Some("/tmp/ix".to_string())),
            "the deliberate temporary index is kept"
        );
    }

    #[test]
    fn a_path_swapped_for_a_symlink_or_folder_is_never_added() {
        let r = repo();
        std::fs::write(r.work.join("b.txt"), "ok\n").unwrap();
        std::fs::write(r.work.join("c.txt"), "also\n").unwrap();
        let pats = vec![];
        let inp = input(&r, &pats, None);
        let p = plan(&jail(), &inp, "l").unwrap();
        // after the dialog: b.txt becomes a symlink to the same content, c.txt a folder
        std::fs::remove_file(r.work.join("b.txt")).unwrap();
        std::os::unix::fs::symlink(r.work.join("c.txt"), r.work.join("b.txt")).unwrap();
        let e = execute(&jail(), &inp, "l", &p.plan_hash, None);
        assert!(e.is_err(), "{e:?}");
        assert!(sh(&r.bare, &["branch", "--list", "loop/run1"]).is_empty());
        assert!(sh(&r.work, &["branch", "--list", "loop/run1"]).is_empty());
        // and a symlink that is there at plan time is listed as blocked, not as a file
        let p2 = plan(&jail(), &inp, "l").unwrap();
        assert!(p2.blocked.contains(&"b.txt".to_string()));
        assert!(p2.files.iter().all(|f| f.path != "b.txt"));
    }

    #[test]
    fn an_existing_local_branch_is_never_overwritten() {
        let r = repo();
        sh(&r.work, &["branch", "loop/run1"]);
        std::fs::write(r.work.join("b.txt"), "new\n").unwrap();
        let pats = vec![];
        let inp = input(&r, &pats, None);
        let p = plan(&jail(), &inp, "l").unwrap();
        assert!(
            matches!(execute(&jail(), &inp, "l", &p.plan_hash, None), Err(DeliverError::Refused(m)) if m.contains("already exists"))
        );
    }

    #[test]
    fn guard_blocked_files_are_listed_and_never_committed() {
        let r = repo();
        std::fs::write(r.work.join(".env"), "TOKEN=1\n").unwrap();
        std::fs::write(r.work.join("b.txt"), "ok\n").unwrap();
        let pats = vec![];
        let inp = input(&r, &pats, None);
        let p = plan(&jail(), &inp, "l").unwrap();
        assert_eq!(p.blocked, [".env"]);
        assert!(p.files.iter().all(|f| f.path != ".env"));
        execute(&jail(), &inp, "l", &p.plan_hash, None).unwrap();
        assert!(!sh(&r.bare, &["ls-tree", "-r", "--name-only", "loop/run1"]).contains(".env"));
    }

    #[test]
    fn a_read_only_jail_refuses_everything() {
        let r = repo();
        std::fs::write(r.work.join("b.txt"), "new\n").unwrap();
        let pats = vec![];
        let e = plan(&Jail::read_only(), &input(&r, &pats, None), "l").unwrap_err();
        assert!(matches!(e, DeliverError::Refused(_)));
    }

    #[test]
    fn nothing_to_deliver_is_refused() {
        let r = repo();
        let pats = vec![];
        assert!(
            matches!(plan(&jail(), &input(&r, &pats, None), "l"), Err(DeliverError::Refused(m)) if m.contains("nothing to deliver"))
        );
    }

    #[test]
    fn branch_names_are_checked() {
        for ok in ["loop/abc-1", "feature/x.y"] {
            assert!(valid_branch(ok), "{ok}");
        }
        for bad in [
            "", "-x", "a..b", "a b", "x.lock", "a//b", "a/", "x@{1}", "a~b", "/a",
        ] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }

    #[test]
    fn compare_links_only_for_github_style_remotes() {
        // built from pieces: the repository's own path, and no literal address in the file
        let repo = "ferencfarkas09/IntelyIDE";
        let https = format!("https://github.com/{repo}.git");
        let scp = format!("{}@github.com:{repo}.git", "git");
        assert_eq!(
            compare_url(&https, Some("main"), "loop/x").unwrap(),
            format!("https://github.com/{repo}/compare/main...loop/x?expand=1")
        );
        assert_eq!(
            compare_url(&scp, None, "loop/x").unwrap(),
            format!("https://github.com/{repo}/compare/loop/x?expand=1")
        );
        assert!(compare_url("/tmp/remote.git", None, "x").is_none());
        assert!(compare_url("https://evil.example/o/r", None, "x").is_none());
    }
}
