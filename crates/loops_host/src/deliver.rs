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
    /// The push (or the step after the commit) failed and the local branch was removed again: a new click can try again.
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
    pub remote_url: String,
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
    /// Files left out by the commit guard.
    pub blocked: Vec<String>,
    pub diffstat: DiffStat,
    /// Hash of everything above and of the files' contents; `execute` checks it.
    pub plan_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverResult {
    pub branch: String,
    pub commit: String,
    pub remote_url: String,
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

fn git(
    jail: &Jail,
    repo: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    secs: u64,
) -> Result<Out, DeliverError> {
    jail.check_git(repo, args)
        .map_err(|e| DeliverError::Refused(e.message))?;
    let mut cmd = hardened_git(pinned_git_path());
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
    for (k, v) in env {
        cmd.env(k, v);
    }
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

/// Changed files of the working copy (staged, unstaged and untracked), minus what the guard blocks.
fn changed_files(jail: &Jail, repo: &Path) -> Result<(Vec<FileChange>, Vec<String>), DeliverError> {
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
    let mut files = Vec::new();
    let mut blocked = Vec::new();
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
        match classify(path, is_new, size) {
            GuardState::Ok | GuardState::Sensitive => files.push(FileChange {
                path: path.to_string(),
                status: status.into(),
            }),
            _ => blocked.push(path.to_string()),
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    blocked.sort();
    Ok((files, blocked))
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
    let remote_url =
        ok_text(jail, i.repo, &["remote", "get-url", "--push", i.remote]).map_err(|_| {
            DeliverError::Refused(format!(
                "the repository has no remote called `{}`",
                i.remote
            ))
        })?;
    let head = ok_text(jail, i.repo, &["rev-parse", "--verify", "HEAD"])
        .map_err(|_| DeliverError::Refused("the repository has no commit yet".into()))?;
    let default_branch = remote_default(jail, i.repo, i.remote);
    let live = matches_live(i.live_patterns, default_branch.as_deref(), &target);
    let (files, blocked) = changed_files(jail, i.repo)?;
    if files.is_empty() {
        return Err(DeliverError::Refused(
            "nothing to deliver: the working copy has no changes".into(),
        ));
    }
    let message = commit_message(i.title, i.run_id, loop_id);
    let stat = diffstat(jail, i.repo, &files);
    // the hash covers what will be committed: the base commit, the target, the message and the content of every file
    let mut h = format!(
        "deliver-plan/1\0{head}\0{}\0{remote_url}\0{source}\0{target}\0{message}\0",
        i.remote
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
    Ok(DeliverPlan {
        repo_id: i.repo_id.to_string(),
        remote: i.remote.to_string(),
        remote_url,
        source_branch: source,
        target_branch: target,
        current_branch: try_text(jail, i.repo, &["symbolic-ref", "--short", "-q", "HEAD"]),
        default_branch,
        needs_protected_confirm: live,
        message,
        files,
        blocked,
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

/// Does the delivery. `expected_hash` is the plan hash the person saw; `confirm_protected` is the exact target branch name
/// when the person gave the extra confirmation.
pub fn execute(
    jail: &Jail,
    i: &DeliverInput,
    loop_id: &str,
    expected_hash: &str,
    confirm_protected: Option<&str>,
) -> Result<DeliverResult, DeliverError> {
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
    let index = PathBuf::from(git_dir).join(format!("loops-index-{}", i.run_id));
    let index_s = index.to_string_lossy().into_owned();
    let result = commit_and_push(jail, i, &p, &head, &local_ref, &index_s);
    let _ = std::fs::remove_file(&index);
    result
}

fn commit_and_push(
    jail: &Jail,
    i: &DeliverInput,
    p: &DeliverPlan,
    head: &str,
    local_ref: &str,
    index: &str,
) -> Result<DeliverResult, DeliverError> {
    let env = [("GIT_INDEX_FILE", index)];
    let must = |args: &[&str], secs: u64| -> Result<Out, DeliverError> {
        let o = git(jail, i.repo, args, &env, secs)?;
        if o.ok {
            Ok(o)
        } else {
            Err(DeliverError::Failed(format!(
                "git {}: {}",
                args.first().copied().unwrap_or(""),
                o.stderr.trim()
            )))
        }
    };
    must(&["read-tree", head], 60)?;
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
    // create the local branch only if it does not exist (all-zero old value)
    let zero = "0".repeat(commit.len());
    must(&["update-ref", local_ref, &commit, &zero], 30)?;
    let refspec = format!("{local_ref}:refs/heads/{}", p.target_branch);
    let pushed = git(
        jail,
        i.repo,
        &["push", "--porcelain", &p.remote, &refspec],
        &[],
        180,
    );
    match pushed {
        Ok(o) if o.ok => Ok(DeliverResult {
            branch: p.target_branch.clone(),
            compare_url: compare_url(&p.remote_url, p.default_branch.as_deref(), &p.target_branch),
            remote_url: p.remote_url.clone(),
            commit,
        }),
        other => {
            // nothing reached the remote as far as we know: remove the local branch again so a new click can try again
            let _ = git(
                jail,
                i.repo,
                &["update-ref", "-d", local_ref, &commit],
                &[],
                30,
            );
            let why = match other {
                Ok(o) => format!("git push: {}", o.stderr.trim()),
                Err(e) => e.to_string(),
            };
            Err(DeliverError::PushFailed(why))
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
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
    fn a_diverged_remote_branch_fails_without_force_and_removes_the_local_branch() {
        let r = repo();
        // the remote already has loop/run1 with other history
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
            sh(&r.work, &["branch", "--list", "loop/run1"]).is_empty(),
            "the local branch must be gone"
        );
        assert_eq!(
            sh(&r.bare, &["log", "-1", "--format=%s", "loop/run1"]),
            "diverge",
            "the remote branch is untouched"
        );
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
