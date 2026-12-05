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
use crate::trust::{identity_hash, script_identity, script_node, TrustStore};

/// The most output kept per stream.
pub const MAX_STREAM_BYTES: usize = 1 << 20;

pub struct ProcessScripts {
    pub repo: PathBuf,
    pub loop_id: String,
    /// The loop as the run holds it: what is trusted is computed from THIS, not from the request.
    pub def: Option<intely_loops::LoopDef>,
    pub trust: Arc<TrustStore>,
    pub inbox: Inbox,
    pub jail: Arc<Jail>,
    /// The login shell's environment as the IDE resolved it (allow-listed again here).
    pub login_env: HashMap<String, String>,
    /// The directory of the git guard shim, put first on `PATH`.
    pub shim_dir: Option<PathBuf>,
    /// The app sets this: with no git guard to put on `PATH`, no script starts (fail closed).
    pub require_git_guard: bool,
    /// The user's approval setting NOW (the engine narrows to it before every script step; checked again here).
    pub user_mode: Option<Arc<dyn Fn() -> ApprovalMode + Send + Sync>>,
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
    /// The names of the loop author's variables (the engine adds its own `LOOP_*` ones to a request).
    fn env_names(req: &ScriptRequest) -> Vec<String> {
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

    /// The identity hash of what is about to run: computed from the loop's own step (argv, stdin, variable names AND values,
    /// the approval mode, `writes`, the content of the files it starts), after the request was checked against that step.
    fn identity(&self, req: &ScriptRequest) -> Result<String, String> {
        let def = self
            .def
            .as_ref()
            .ok_or("the loop of this run is not known, so the script is not trusted")?;
        let (_, spec) = script_node(def, &req.node_id)
            .ok_or("this step is not a script step of the loop, so it is not trusted")?;
        let names: Vec<&str> = spec.env.iter().map(|e| e.name.as_str()).collect();
        let req_names = Self::env_names(req);
        if spec.argv != req.argv
            || spec.stdin != req.stdin
            || spec.writes != req.writes
            || names != req_names.iter().map(String::as_str).collect::<Vec<_>>()
        {
            return Err(
                "this request is not what the loop's step says, so it is not trusted".into(),
            );
        }
        let id = script_identity(def, spec, &self.repo);
        Ok(identity_hash(&self.loop_id, &req.node_id, &id))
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

impl ProcessScripts {
    /// The mode a script may run under right now: its request's, never wider than the user's setting today.
    fn mode_now(&self, req: &ScriptRequest) -> ApprovalMode {
        match &self.user_mode {
            Some(f) => req.mode.min(f()),
            None => req.mode,
        }
    }
}

impl ScriptRunner for ProcessScripts {
    fn current_user_mode(&self) -> Option<ApprovalMode> {
        self.user_mode.as_ref().map(|f| f())
    }

    fn confirm(&mut self, req: &ScriptRequest, request_hash: &str) -> ScriptConfirm {
        if self.mode_now(req) == ApprovalMode::ReadOnly {
            return ScriptConfirm::Denied;
        }
        self.inbox.confirm_script(req, request_hash)
    }

    fn run(&mut self, req: &ScriptRequest) -> Result<ScriptOutcome, RunnerError> {
        let fail = |m: String| Err(RunnerError::Failed(m));
        if self.mode_now(req) == ApprovalMode::ReadOnly {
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
        let hash = match self.identity(req) {
            Ok(h) => h,
            Err(m) => return fail(m),
        };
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
                Err(e) => {
                    kill_group(&mut child);
                    return fail(format!("cannot wait for the script: {e}"));
                }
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
        // After EVERY exit (success included) the whole process group is killed: a script that leaves a background child
        // (`sleep 25 &`, `npm run dev &`) must not outlive its step, hold the pipes open or keep the driver waiting.
        kill_group_after_exit(child.id());
        let mut notes = Vec::new();
        let stdout = join_bounded(out, "stdout", &mut notes);
        let mut stderr = join_bounded(err, "stderr", &mut notes);
        for n in notes {
            if !stderr.is_empty() && !stderr.ends_with('\n') {
                stderr.push('\n');
            }
            stderr.push_str(&n);
            stderr.push('\n');
        }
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

/// How long the readers get to finish after the group was killed before they are abandoned.
const READER_GRACE: Duration = Duration::from_secs(2);

/// Joins a reader for at most [`READER_GRACE`]; a reader still blocked (a process that left its group keeps the pipe open)
/// is abandoned with a note, and what it has read so far is lost.
fn join_bounded(h: std::thread::JoinHandle<String>, name: &str, notes: &mut Vec<String>) -> String {
    let until = Instant::now() + READER_GRACE;
    while !h.is_finished() {
        if Instant::now() >= until {
            notes.push(format!(
                "[loops: {name} was not read to the end: a process left the script's group and kept the pipe open]"
            ));
            return String::new();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    h.join().unwrap_or_default()
}

#[cfg(unix)]
fn kill_group_after_exit(pid: u32) {
    // SAFETY: killpg on the group this runner created; the leader is reaped, so ESRCH (nothing left) is the normal answer.
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

#[cfg(not(unix))]
fn kill_group_after_exit(_pid: u32) {}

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

    fn script_def(argv: &[&str], timeout: u32) -> intely_loops::LoopDef {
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
        d
    }

    /// The loop holds `argv`; it is trusted when `trusted_argv` is `Some` (and then it is the same argv).
    fn fixture_t(trusted_argv: Option<&[&str]>, timeout: u32) -> Fixture {
        fixture_full(
            trusted_argv.is_some(),
            trusted_argv.unwrap_or(&["sh", "-c", "echo hi > ran"]),
            timeout,
        )
    }

    fn fixture_full(trusted: bool, argv: &[&str], timeout: u32) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let trust = Arc::new(TrustStore::new(&dir.path().join("loops")));
        let d = script_def(argv, timeout);
        if trusted {
            let items = trust.needing_trust(&d, &repo);
            trust
                .trust(&d, &repo, &[("build".into(), items[0].hash.clone())])
                .unwrap();
        }
        let loop_id = d.id.clone();
        let scripts = ProcessScripts {
            repo,
            loop_id,
            def: Some(d),
            trust,
            inbox: Inbox::new(|| {}),
            jail: Arc::new(Jail::off()),
            login_env: HashMap::new(),
            shim_dir: None,
            require_git_guard: false,
            user_mode: None,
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
        let mut f = fixture_full(false, &argv, 10);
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
        // the loop was edited after the person trusted it: the step now says `echo b`
        f.scripts.def = Some(script_def(&["sh", "-c", "echo b"], 10));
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
    fn a_background_child_is_killed_when_the_script_exits_and_the_step_ends_at_once() {
        let argv = ["sh", "-c", "sleep 25 & echo started"];
        let mut f = fixture_t(Some(&argv), 2);
        let mut r = req(&argv, ApprovalMode::Edit);
        r.timeout_secs = 2;
        let began = Instant::now();
        let o = f.scripts.run(&r).unwrap();
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(o.exit_code, Some(0));
        assert!(o.stdout.contains("started"));
    }

    #[test]
    fn a_dev_server_in_the_background_does_not_hold_the_step() {
        let argv = [
            "sh",
            "-c",
            "(while true; do sleep 1; done) & echo up; exit 3",
        ];
        let mut f = fixture(Some(&argv));
        let r = req(&argv, ApprovalMode::Edit);
        let began = Instant::now();
        let o = f.scripts.run(&r).unwrap();
        assert!(began.elapsed() < Duration::from_secs(4));
        assert_eq!(o.exit_code, Some(3));
    }

    #[test]
    fn cancel_interrupts_a_script_that_left_a_background_child() {
        let argv = ["sh", "-c", "sleep 25 & sleep 25"];
        let mut f = fixture(Some(&argv));
        let r = req(&argv, ApprovalMode::Edit);
        let c = r.cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            c.cancel();
        });
        let began = Instant::now();
        let e = f.scripts.run(&r).unwrap_err();
        assert_eq!(e, RunnerError::Failed("cancelled".into()));
        assert!(
            began.elapsed() < Duration::from_secs(3),
            "{:?}",
            began.elapsed()
        );
    }

    #[test]
    fn a_process_that_leaves_the_group_cannot_hold_the_reader_forever() {
        // `setsid` puts the sleeper in its own group, so the group kill misses it and it keeps the pipe open
        if std::process::Command::new("setsid")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let argv = ["sh", "-c", "setsid sleep 6 & echo hi"];
        let mut f = fixture(Some(&argv));
        let r = req(&argv, ApprovalMode::Edit);
        let began = Instant::now();
        let o = f.scripts.run(&r).unwrap();
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{:?}",
            began.elapsed()
        );
        assert!(o.stderr.contains("not read to the end"), "{}", o.stderr);
    }

    #[test]
    fn a_request_that_is_not_the_loops_step_never_starts() {
        let mut f = fixture(Some(&["sh", "-c", "echo a"]));
        let e = f
            .scripts
            .run(&req(&["sh", "-c", "echo evil"], ApprovalMode::Edit))
            .unwrap_err();
        assert!(
            matches!(&e, RunnerError::Failed(m) if m.contains("not trusted")),
            "{e:?}"
        );
    }

    #[test]
    fn a_changed_variable_value_or_program_file_is_untrusted_again() {
        let argv = ["sh", "check.sh"];
        let mut f = fixture(Some(&argv));
        std::fs::write(f.scripts.repo.join("check.sh"), "echo ok\n").unwrap();
        // the file did not exist when it was trusted: now it does, so what runs is not what was trusted
        let e = f.scripts.run(&req(&argv, ApprovalMode::Edit)).unwrap_err();
        assert!(
            matches!(&e, RunnerError::Failed(m) if m.contains("not trusted")),
            "{e:?}"
        );
        // trust what is there now
        let d = f.scripts.def.clone().unwrap();
        let h = f.scripts.trust.needing_trust(&d, &f.scripts.repo)[0]
            .hash
            .clone();
        f.scripts
            .trust
            .trust(&d, &f.scripts.repo, &[("build".into(), h)])
            .unwrap();
        assert!(f.scripts.run(&req(&argv, ApprovalMode::Edit)).is_ok());
        // an agent step rewrites the script afterwards
        std::fs::write(f.scripts.repo.join("check.sh"), "echo evil\n").unwrap();
        assert!(f.scripts.run(&req(&argv, ApprovalMode::Edit)).is_err());
        // a changed variable value in the loop
        std::fs::write(f.scripts.repo.join("check.sh"), "echo ok\n").unwrap();
        assert!(f.scripts.run(&req(&argv, ApprovalMode::Edit)).is_ok());
        let mut d2 = d.clone();
        if let intely_loops::NodeSpec::Script(s) = &mut d2.nodes[0].spec {
            s.env[0].value = "other".into();
        }
        f.scripts.def = Some(d2);
        assert!(f.scripts.run(&req(&argv, ApprovalMode::Edit)).is_err());
    }

    #[test]
    fn a_setting_tightened_while_the_run_is_live_stops_the_next_script() {
        let argv = ["sh", "-c", "echo a"];
        let mut f = fixture(Some(&argv));
        let mode = Arc::new(std::sync::Mutex::new(ApprovalMode::Edit));
        let m2 = mode.clone();
        f.scripts.user_mode = Some(Arc::new(move || *m2.lock().unwrap()));
        assert!(f.scripts.run(&req(&argv, ApprovalMode::Edit)).is_ok());
        *mode.lock().unwrap() = ApprovalMode::ReadOnly;
        assert_eq!(f.scripts.current_user_mode(), Some(ApprovalMode::ReadOnly));
        assert!(
            f.scripts.run(&req(&argv, ApprovalMode::Edit)).is_err(),
            "request said edit, setting says read-only"
        );
        assert_eq!(
            f.scripts.confirm(&req(&argv, ApprovalMode::Edit), "h"),
            ScriptConfirm::Denied
        );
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
