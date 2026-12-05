//! `ScriptRunner`: the process a loop's script step starts, in the IDE's own layers.
//!
//! * **Trust first.** A script runs only when its identity hash is on the trust list ([`crate::trust`]), the first time and
//!   after every change. Otherwise the step fails without starting anything (the app asks for the trust before a run starts).
//! * **No script in `readOnly`.** Also checked here, a second time after the engine.
//! * **The jail.** `Jail::check_op` refuses in the read-only and test jails.
//! * **Scrubbed environment.** The process gets an empty environment plus the allow-listed variables of an unattended run
//!   (`intely_runner::autotest::unattended_env`: no `SSH_AUTH_SOCK`, no tokens), `CI=1`, `GIT_TERMINAL_PROMPT=0`, the request's
//!   own `LOOP_*` variables, and a `PATH` that starts with the git guard (`intely_agent_gate::shim`).
//! * **Confined working directory.** The process starts in the repository's root and nowhere else; a program given as a path
//!   must be absolute or inside the repository, never with `..`.
//! * **Nothing through a shell.** `argv` is passed as it is.
//! * **Limits.** A time limit, a cancel flag (the process group is killed), and output caps.
//!
//! Not promised: what the program does once it runs (see `docs/loops.md`, "What is promised and what is not").

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use intely_core::jail::Jail;
use intely_loops::{
    script_request_hash, ApprovalMode, RunnerError, ScriptConfirm, ScriptOutcome, ScriptRequest,
    ScriptRunner,
};

use crate::inbox::Inbox;
use crate::trust::{identity_hash, TrustStore};

/// The most output kept per stream.
pub const MAX_STREAM_BYTES: usize = 1 << 20;

pub struct ProcessScripts {
    pub repo: PathBuf,
    pub loop_id: String,
    pub trust: Arc<TrustStore>,
    pub inbox: Inbox,
    pub jail: Arc<Jail>,
    /// The login shell's environment as the IDE resolved it (allow-listed again here).
    pub login_env: HashMap<String, String>,
    /// The directory of the git guard shim, put first on `PATH`.
    pub shim_dir: Option<PathBuf>,
    /// The app sets this: with no git guard to put on `PATH`, no script starts (fail closed).
    pub require_git_guard: bool,
}

/// Whether `program` may start: a bare name, an absolute path, or a path inside `repo`; never a relative path with `..`.
pub fn program_allowed(repo: &Path, program: &str) -> Result<(), String> {
    if program.is_empty() {
        return Err("the script has no program".into());
    }
    let p = Path::new(program);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!("`{program}`: a program path may not contain `..`"));
    }
    if p.is_absolute() || p.components().count() == 1 {
        return Ok(());
    }
    // relative with a folder: must stay inside the repository (symlinks resolved)
    let full = repo.join(p);
    match (full.canonicalize(), repo.canonicalize()) {
        (Ok(f), Ok(r)) if f.starts_with(&r) => Ok(()),
        _ => Err(format!("`{program}` is not inside the repository")),
    }
}

impl ProcessScripts {
    fn env_names(req: &ScriptRequest) -> Vec<String> {
        // the engine adds its own LOOP_RUN_ID, LOOP_NODE_ID, LOOP_ATTEMPT, LOOP_RETURN_*: they are not the loop author's
        req.env
            .iter()
            .map(|(k, _)| k.clone())
            .filter(|k| {
                !matches!(
                    k.as_str(),
                    "LOOP_RUN_ID"
                        | "LOOP_NODE_ID"
                        | "LOOP_ATTEMPT"
                        | "LOOP_RETURN_FEEDBACK"
                        | "LOOP_RETURN_FROM"
                )
            })
            .collect()
    }

    fn identity(&self, req: &ScriptRequest) -> String {
        identity_hash(
            &self.loop_id,
            &req.node_id,
            &req.argv,
            req.stdin.as_deref(),
            &Self::env_names(req),
            req.timeout_secs,
        )
    }

    fn build_env(&self, req: &ScriptRequest) -> HashMap<String, String> {
        let mut env = intely_runner::autotest::unattended_env(&self.login_env);
        env.insert("CI".into(), "1".into());
        env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
        let sep = if cfg!(windows) { ";" } else { ":" };
        if let Some(dir) = &self.shim_dir {
            let existing = env.get("PATH").cloned().unwrap_or_default();
            let path = if existing.is_empty() {
                dir.display().to_string()
            } else {
                format!("{}{sep}{existing}", dir.display())
            };
            env.insert("PATH".into(), path);
        }
        // the request's own variables last; names are validated to LOOP_VAR_* and the engine's LOOP_* ones
        for (k, v) in &req.env {
            env.insert(k.clone(), v.clone());
        }
        env
    }
}

impl ScriptRunner for ProcessScripts {
    fn confirm(&mut self, req: &ScriptRequest, request_hash: &str) -> ScriptConfirm {
        if req.mode == ApprovalMode::ReadOnly {
            return ScriptConfirm::Denied;
        }
        self.inbox.confirm_script(req, request_hash)
    }

    fn run(&mut self, req: &ScriptRequest) -> Result<ScriptOutcome, RunnerError> {
        let fail = |m: String| Err(RunnerError::Failed(m));
        if req.mode == ApprovalMode::ReadOnly {
            return fail("no script runs in read-only mode".into());
        }
        if req.cancel.is_cancelled() {
            return fail("cancelled".into());
        }
        if self.require_git_guard && self.shim_dir.is_none() {
            return fail(
                "the git guard for scripts could not be prepared, so no script runs".into(),
            );
        }
        let hash = self.identity(req);
        if !self.trust.is_trusted(&self.loop_id, &req.node_id, &hash) {
            return fail(
                "this script is not trusted as it is now: confirm it in the Loops panel first"
                    .into(),
            );
        }
        if let Err(e) = self.jail.check_op("loops_script", &self.repo) {
            return fail(e.message);
        }
        if !self.repo.is_dir() {
            return fail("the repository folder is not there".into());
        }
        let Some(program) = req.argv.first() else {
            return fail("the script has no program".into());
        };
        if let Err(m) = program_allowed(&self.repo, program) {
            return fail(m);
        }
        let _ = script_request_hash(req); // the hash a person confirms in `ask` mode is computed by the engine
        let mut cmd = Command::new(program);
        cmd.args(&req.argv[1..])
            .current_dir(&self.repo)
            .env_clear()
            .envs(self.build_env(req))
            .stdin(if req.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let began = Instant::now();
        let mut child = cmd
            .spawn()
            .map_err(|e| RunnerError::Failed(format!("cannot start `{program}`: {e}")))?;
        if let (Some(text), Some(mut stdin)) = (req.stdin.clone(), child.stdin.take()) {
            // a thread: a program that never reads must not block the timer
            std::thread::spawn(move || {
                let _ = stdin.write_all(text.as_bytes());
            });
        }
        let out = capture(child.stdout.take());
        let err = capture(child.stderr.take());
        let limit = Duration::from_secs(u64::from(req.timeout_secs));
        let mut timed_out = false;
        let mut cancelled = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) => {}
                Err(e) => return fail(format!("cannot wait for the script: {e}")),
            }
            if req.cancel.is_cancelled() {
                cancelled = true;
            } else if began.elapsed() >= limit {
                timed_out = true;
            }
            if cancelled || timed_out {
                kill_group(&mut child);
                break child.wait().ok();
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let stdout = out.join().unwrap_or_default();
        let stderr = err.join().unwrap_or_default();
        if cancelled {
            return fail("cancelled".into());
        }
        Ok(ScriptOutcome {
            exit_code: status.and_then(|s| s.code()),
            timed_out,
            stdout,
            stderr,
            duration_ms: u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }
}

fn capture<R: Read + Send + 'static>(r: Option<R>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let Some(mut r) = r else { return String::new() };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match r.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    // keep reading (so the process never blocks on a full pipe) but keep only the cap
                    if buf.len() < MAX_STREAM_BYTES {
                        let take = n.min(MAX_STREAM_BYTES - buf.len());
                        buf.extend_from_slice(&chunk[..take]);
                    }
                }
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

#[cfg(unix)]
fn kill_group(child: &mut std::process::Child) {
    // SAFETY: killpg on the process group this runner created (`process_group(0)` makes the child its leader).
    let pid = child.id() as libc::pid_t;
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    let _ = child.kill();
}

#[cfg(not(unix))]
fn kill_group(child: &mut std::process::Child) {
    let _ = child.kill();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use intely_loops::CancelToken;

    struct Fixture {
        dir: tempfile::TempDir,
        scripts: ProcessScripts,
    }

    fn fixture(trusted_argv: Option<&[&str]>) -> Fixture {
        fixture_t(trusted_argv, 10)
    }

    fn fixture_t(trusted_argv: Option<&[&str]>, timeout: u32) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let trust = Arc::new(TrustStore::new(&dir.path().join("loops")));
        if let Some(argv) = trusted_argv {
            let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
            let mut d = intely_loops::testkit::simple();
            d.nodes[0] = intely_loops::testkit::script_with("build", |s| {
                s.argv = argv.clone();
                s.timeout_secs = timeout;
                s.env = vec![intely_loops::EnvBinding {
                    name: "LOOP_VAR_X".into(),
                    value: "x".into(),
                }];
            });
            let items = trust.needing_trust(&d);
            trust
                .trust(&d, &[("build".into(), items[0].hash.clone())])
                .unwrap();
        }
        let loop_id = intely_loops::testkit::simple().id;
        let scripts = ProcessScripts {
            repo,
            loop_id,
            trust,
            inbox: Inbox::new(|| {}),
            jail: Arc::new(Jail::off()),
            login_env: HashMap::new(),
            shim_dir: None,
            require_git_guard: false,
        };
        Fixture { dir, scripts }
    }

    fn req(argv: &[&str], mode: ApprovalMode) -> ScriptRequest {
        ScriptRequest {
            run_id: "r1".into(),
            node_id: "build".into(),
            attempt: 1,
            argv: argv.iter().map(|s| s.to_string()).collect(),
            stdin: None,
            env: vec![
                ("LOOP_RUN_ID".into(), "r1".into()),
                ("LOOP_VAR_X".into(), "hello".into()),
            ],
            timeout_secs: 10,
            mode,
            writes: vec![],
            cancel: CancelToken::new(),
        }
    }

    #[test]
    fn a_trusted_script_runs_in_the_repo_with_a_scrubbed_environment() {
        std::env::set_var("LOOPS_HOST_TEST_SECRET", "leak");
        std::env::set_var("SSH_AUTH_SOCK", "/tmp/agent");
        let argv = ["sh", "-c", "pwd; echo \"x=$LOOP_VAR_X secret=${LOOPS_HOST_TEST_SECRET:-none} ssh=${SSH_AUTH_SOCK:-none}\""];
        let mut f = fixture(Some(&argv));
        let o = f.scripts.run(&req(&argv, ApprovalMode::Edit)).unwrap();
        assert_eq!(o.exit_code, Some(0), "{}", o.stderr);
        let repo = f.scripts.repo.canonicalize().unwrap();
        assert!(
            o.stdout
                .lines()
                .next()
                .unwrap()
                .ends_with(repo.file_name().unwrap().to_str().unwrap()),
            "{}",
            o.stdout
        );
        assert!(
            o.stdout.contains("x=hello secret=none ssh=none"),
            "{}",
            o.stdout
        );
        drop(f.dir);
    }

    #[test]
    fn an_untrusted_script_never_starts() {
        let argv = ["sh", "-c", "echo hi > ran"];
        let mut f = fixture(None);
        let e = f
            .scripts
            .run(&req(&argv, ApprovalMode::Automatic))
            .unwrap_err();
        assert!(
            matches!(&e, RunnerError::Failed(m) if m.contains("not trusted")),
            "{e:?}"
        );
        assert!(!f.scripts.repo.join("ran").exists());
    }

    #[test]
    fn a_changed_script_is_untrusted_again() {
        let mut f = fixture(Some(&["sh", "-c", "echo a"]));
        let e = f
            .scripts
            .run(&req(&["sh", "-c", "echo b"], ApprovalMode::Edit))
            .unwrap_err();
        assert!(matches!(&e, RunnerError::Failed(m) if m.contains("not trusted")));
    }

    #[test]
    fn nothing_runs_in_read_only() {
        let argv = ["sh", "-c", "echo a"];
        let mut f = fixture(Some(&argv));
        assert!(f.scripts.run(&req(&argv, ApprovalMode::ReadOnly)).is_err());
        assert_eq!(
            f.scripts.confirm(&req(&argv, ApprovalMode::ReadOnly), "h"),
            ScriptConfirm::Denied
        );
    }

    #[test]
    fn the_jail_refuses() {
        let argv = ["sh", "-c", "echo a"];
        let mut f = fixture(Some(&argv));
        f.scripts.jail = Arc::new(Jail::read_only());
        let e = f.scripts.run(&req(&argv, ApprovalMode::Edit)).unwrap_err();
        assert!(
            matches!(&e, RunnerError::Failed(m) if m.contains("read-only")),
            "{e:?}"
        );
    }

    #[test]
    fn a_program_path_with_dots_or_outside_the_repo_is_refused() {
        let repo = tempfile::tempdir().unwrap();
        assert!(program_allowed(repo.path(), "make").is_ok());
        assert!(program_allowed(repo.path(), "/usr/bin/make").is_ok());
        assert!(program_allowed(repo.path(), "../evil.sh").is_err());
        assert!(program_allowed(repo.path(), "tools/../../evil.sh").is_err());
        assert!(
            program_allowed(repo.path(), "tools/check.sh").is_err(),
            "does not exist, so it is not inside"
        );
        std::fs::create_dir_all(repo.path().join("tools")).unwrap();
        std::fs::write(repo.path().join("tools/check.sh"), "").unwrap();
        assert!(program_allowed(repo.path(), "tools/check.sh").is_ok());
    }

    #[test]
    fn the_time_limit_kills_the_whole_process_group() {
        let argv = ["sh", "-c", "sleep 30 & sleep 30"];
        let mut f = fixture_t(Some(&argv), 1);
        let mut r = req(&argv, ApprovalMode::Edit);
        r.timeout_secs = 1;
        let began = Instant::now();
        let o = f.scripts.run(&r).unwrap();
        assert!(o.timed_out);
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn cancel_stops_a_running_script() {
        let argv = ["sh", "-c", "sleep 30"];
        let mut f = fixture(Some(&argv));
        let r = req(&argv, ApprovalMode::Edit);
        let c = r.cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c.cancel();
        });
        let began = Instant::now();
        let e = f.scripts.run(&r).unwrap_err();
        assert_eq!(e, RunnerError::Failed("cancelled".into()));
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn without_a_git_guard_no_script_runs_when_one_is_required() {
        let argv = ["sh", "-c", "echo a"];
        let mut f = fixture(Some(&argv));
        f.scripts.require_git_guard = true;
        let e = f.scripts.run(&req(&argv, ApprovalMode::Edit)).unwrap_err();
        assert!(
            matches!(&e, RunnerError::Failed(m) if m.contains("git guard")),
            "{e:?}"
        );
    }

    #[test]
    fn the_git_guard_comes_first_on_the_path() {
        let argv = ["sh", "-c", "echo $PATH"];
        let mut f = fixture(Some(&argv));
        f.scripts.shim_dir = Some(PathBuf::from("/shim/dir"));
        let o = f.scripts.run(&req(&argv, ApprovalMode::Edit)).unwrap();
        assert!(o.stdout.trim().starts_with("/shim/dir:"), "{}", o.stdout);
    }
}
