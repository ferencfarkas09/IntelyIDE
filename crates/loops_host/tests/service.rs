//! The service end to end with a fake agent port, the real file store and the real script runner, in a temp state folder.
//! (The delivery click needs the UI-only gesture token, so the full delivery path is tested in the app's own module tests.)

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use intely_core::jail::Jail;
use intely_loops::{ApprovalMode, LoopDef, NodeStatus, RunStatus};
use intely_loops_host::agent::{AgentPort, AgentSnapshot, AgentStart, AgentState, PortError};
use intely_loops_host::service::{Deps, LoopsService, ServiceError, SystemClock};

struct FakePort {
    user: Mutex<ApprovalMode>,
    starts: Mutex<Vec<AgentStart>>,
    /// How long a run "works" (polls) before it is done; `u32::MAX` never ends.
    polls_to_finish: AtomicU32,
    interrupted: Mutex<Vec<String>>,
    seen: Mutex<std::collections::HashMap<String, u32>>,
}

impl FakePort {
    fn new(polls: u32) -> Arc<Self> {
        Arc::new(FakePort {
            user: Mutex::new(ApprovalMode::Automatic),
            starts: Mutex::default(),
            polls_to_finish: AtomicU32::new(polls),
            interrupted: Mutex::default(),
            seen: Mutex::default(),
        })
    }
}

impl AgentPort for FakePort {
    fn user_mode(&self) -> ApprovalMode {
        *self.user.lock().unwrap()
    }
    fn start(&self, s: &AgentStart) -> Result<String, PortError> {
        let mut st = self.starts.lock().unwrap();
        st.push(s.clone());
        Ok(format!("agent-{}", st.len()))
    }
    fn snapshot(&self, id: &str) -> Result<AgentSnapshot, PortError> {
        let mut seen = self.seen.lock().unwrap();
        let n = seen.entry(id.to_string()).or_default();
        *n += 1;
        let done = *n > self.polls_to_finish.load(Ordering::SeqCst);
        Ok(AgentSnapshot {
            state: if done {
                AgentState::Done
            } else {
                AgentState::Running
            },
            tokens: 100,
            last_text: done.then(|| "built it".to_string()),
            error: None,
        })
    }
    fn interrupt(&self, id: &str) {
        self.interrupted.lock().unwrap().push(id.into());
    }
}

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    port: Arc<FakePort>,
    svc: LoopsService,
}

fn env(port: Arc<FakePort>) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("loops");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("check.sh"), "echo checked > checked.txt\n").unwrap();
    let svc = LoopsService::new(Deps {
        root: root.clone(),
        port: port.clone(),
        jail: Arc::new(Jail::off()),
        clock: Arc::new(SystemClock),
        login_env: Arc::new(Default::default),
        shim_dir: None,
        require_git_guard: false,
        live_patterns: Arc::new(|_, _| vec!["main".into()]),
        on_change: Arc::new(|_| {}),
        idle_wait: Duration::from_millis(10),
    });
    Env {
        _dir: dir,
        root,
        repo,
        port,
        svc,
    }
}

fn def(json: &str) -> LoopDef {
    serde_json::from_str(json).unwrap()
}

const AGENT_GATE_DELIVER: &str = r#"{
  "schema": 1, "id": "t1", "name": "T1", "approval": "automatic",
  "inputs": [{"id":"task","label":"Task","required":true,"maxChars":100}],
  "nodes": [
    {"id":"build","layout":{"x":0,"y":0},"spec":{"type":"agent","prompt":"do {{inputs.task}}","role":"coder","provider":"claude","model":"m","place":{"kind":"local"},"timeoutSecs":30,"tokenBudget":100000}},
    {"id":"review","layout":{"x":1,"y":0},"spec":{"type":"humanGate","message":"look"}},
    {"id":"ship","layout":{"x":2,"y":0},"spec":{"type":"deliver","title":"Ship it","from":"build"}}
  ],
  "edges": [
    {"id":"e1","from":"build","to":"review","kind":"success"},
    {"id":"e2","from":"review","to":"ship","kind":"approved"},
    {"id":"r1","from":"review","to":"build","kind":"return","maxAttempts":2}
  ]
}"#;

const WITH_SCRIPT: &str = r#"{
  "schema": 1, "id": "t2", "name": "T2", "approval": "edit",
  "nodes": [
    {"id":"check","layout":{"x":0,"y":0},"spec":{"type":"script","argv":["sh","check.sh"],"timeoutSecs":20}},
    {"id":"review","layout":{"x":1,"y":0},"spec":{"type":"humanGate","message":"look"}},
    {"id":"ship","layout":{"x":2,"y":0},"spec":{"type":"deliver","title":"Ship","from":"check"}}
  ],
  "edges": [
    {"id":"e1","from":"check","to":"review","kind":"success"},
    {"id":"e2","from":"review","to":"ship","kind":"approved"}
  ]
}"#;

fn inputs() -> BTreeMap<String, String> {
    BTreeMap::from([("task".to_string(), "the thing".to_string())])
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn a_run_goes_through_the_agent_and_waits_at_the_gate_in_the_inbox() {
    let e = env(FakePort::new(2));
    let id = e
        .svc
        .start(def(AGENT_GATE_DELIVER), inputs(), "repo", &e.repo, &[])
        .unwrap();
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    let v = e.svc.run(&id).unwrap();
    assert_eq!(v.state.nodes["build"].status, NodeStatus::Succeeded);
    assert_eq!(
        v.state.tokens_used, 100,
        "tokens come from the real run data"
    );
    assert_eq!(v.state.nodes["build"].versions.len(), 1);
    assert!(e
        .svc
        .deliverable(&id, "build", 1)
        .unwrap()
        .contains("built it"));
    // the agent got the repository, the role and the narrowed mode, and the input only inside an untrusted-data block
    let s = e.port.starts.lock().unwrap()[0].clone();
    assert_eq!((s.repo_id.as_str(), s.role.as_str()), ("repo", "coder"));
    assert!(s.prompt.contains("UNTRUSTED-DATA") && s.prompt.contains("the thing"));
    // approve: the run reaches the delivery and waits for a click
    let gate = e.svc.inbox().pending();
    let intely_loops_host::InboxItem::Gate { request_id, .. } = &gate[0] else {
        panic!("{gate:?}")
    };
    e.svc.answer_gate(request_id, true, None).unwrap();
    wait_for("the delivery", || {
        e.svc.pending_deliver(&id).unwrap().is_some()
    });
    assert!(e.svc.runs().iter().any(|r| r.run_id == id && r.driving));
    // delivery is not possible without a plan that matches: nothing to commit in an empty repository
    assert!(e.svc.deliver_plan(&id, None, &[]).is_err());
}

#[test]
fn a_rejection_returns_to_the_build_step_with_the_note() {
    let e = env(FakePort::new(0));
    let id = e
        .svc
        .start(def(AGENT_GATE_DELIVER), inputs(), "repo", &e.repo, &[])
        .unwrap();
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    let intely_loops_host::InboxItem::Gate { request_id, .. } = e.svc.inbox().pending()[0].clone()
    else {
        panic!()
    };
    e.svc
        .answer_gate(&request_id, false, Some("fix the tests".into()))
        .unwrap();
    wait_for("the second build", || {
        e.port.starts.lock().unwrap().len() == 2
    });
    assert!(e.port.starts.lock().unwrap()[1]
        .prompt
        .contains("fix the tests"));
    assert!(!e.svc.run(&id).unwrap().state.nodes["build"]
        .versions
        .is_empty());
}

#[test]
fn a_script_loop_cannot_start_until_the_person_trusted_exactly_what_it_runs() {
    let e = env(FakePort::new(0));
    let d = def(WITH_SCRIPT);
    let err = e
        .svc
        .start(d.clone(), BTreeMap::new(), "repo", &e.repo, &[])
        .unwrap_err();
    let ServiceError::NeedsTrust(items) = err else {
        panic!("{err:?}")
    };
    assert_eq!(items.len(), 1);
    assert!(items[0].first_time);
    assert_eq!(items[0].identity.argv[0], "sh");
    assert!(!e.repo.join("checked.txt").exists());
    // a confirmation of another hash trusts nothing
    assert!(matches!(
        e.svc.start(
            d.clone(),
            BTreeMap::new(),
            "repo",
            &e.repo,
            &[("check".into(), "0".repeat(64))]
        ),
        Err(ServiceError::NeedsTrust(_))
    ));
    // the real hash starts the run, and the script ran in the repository
    let id = e
        .svc
        .start(
            d.clone(),
            BTreeMap::new(),
            "repo",
            &e.repo,
            &[("check".into(), items[0].hash.clone())],
        )
        .unwrap();
    wait_for("the script", || e.repo.join("checked.txt").exists());
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    assert_eq!(
        e.svc.run(&id).unwrap().state.nodes["check"].status,
        NodeStatus::Succeeded
    );
    // an edited script is untrusted again
    let mut edited = d;
    if let intely_loops::NodeSpec::Script(s) = &mut edited.nodes[0].spec {
        s.argv[1] = "other.sh".into();
    }
    let ServiceError::NeedsTrust(items) = e
        .svc
        .start(edited, BTreeMap::new(), "repo", &e.repo, &[])
        .unwrap_err()
    else {
        panic!()
    };
    assert!(!items[0].first_time);
}

#[test]
fn no_script_runs_when_the_user_mode_is_read_only() {
    let port = FakePort::new(0);
    *port.user.lock().unwrap() = ApprovalMode::ReadOnly;
    let e = env(port);
    let d = def(WITH_SCRIPT);
    let ServiceError::NeedsTrust(items) = e
        .svc
        .start(d.clone(), BTreeMap::new(), "repo", &e.repo, &[])
        .unwrap_err()
    else {
        panic!()
    };
    let id = e
        .svc
        .start(
            d,
            BTreeMap::new(),
            "repo",
            &e.repo,
            &[("check".into(), items[0].hash.clone())],
        )
        .unwrap();
    wait_for("the run to end", || {
        e.svc.run(&id).unwrap().state.status.is_terminal()
    });
    assert!(matches!(
        e.svc.run(&id).unwrap().state.status,
        RunStatus::Failed { .. }
    ));
    assert!(!e.repo.join("checked.txt").exists());
}

#[test]
fn cancel_interrupts_the_running_agent_and_ends_the_run() {
    let e = env(FakePort::new(u32::MAX));
    let id = e
        .svc
        .start(def(AGENT_GATE_DELIVER), inputs(), "repo", &e.repo, &[])
        .unwrap();
    wait_for("the agent to start", || {
        !e.port.starts.lock().unwrap().is_empty()
    });
    e.svc.cancel(&id).unwrap();
    wait_for("the run to end", || {
        e.svc.run(&id).unwrap().state.status == RunStatus::Cancelled
    });
    assert_eq!(
        e.port.interrupted.lock().unwrap().len(),
        1,
        "the agent run was really interrupted"
    );
    wait_for("the driver to stop", || {
        !e.svc.runs().iter().any(|r| r.run_id == id && r.driving)
    });
}

#[test]
fn a_run_that_was_interrupted_continues_only_when_asked_and_with_the_users_current_mode() {
    let port = FakePort::new(0);
    let e = env(port.clone());
    let id = e
        .svc
        .start(def(AGENT_GATE_DELIVER), inputs(), "repo", &e.repo, &[])
        .unwrap();
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    // "restart": a new service on the same state folder; nothing is driven by itself
    let again = LoopsService::new(Deps {
        root: e.root.clone(),
        port: port.clone(),
        jail: Arc::new(Jail::off()),
        clock: Arc::new(SystemClock),
        login_env: Arc::new(Default::default),
        shim_dir: None,
        require_git_guard: false,
        live_patterns: Arc::new(|_, _| vec![]),
        on_change: Arc::new(|_| {}),
        idle_wait: Duration::from_millis(10),
    });
    // the old process is gone: its drivers (and their locks) with it
    e.svc.release_all();
    std::thread::sleep(Duration::from_millis(300));
    let row = again.runs().into_iter().find(|r| r.run_id == id).unwrap();
    assert!(!row.driving && row.status == RunStatus::Running);
    // the user tightens the setting while the run is stopped; resuming reads the setting now
    *port.user.lock().unwrap() = ApprovalMode::ReadOnly;
    again.resume(&id).unwrap();
    wait_for("the gate again", || !again.inbox().pending().is_empty());
    let v = again.run(&id).unwrap();
    assert_eq!(v.state.user_mode, ApprovalMode::ReadOnly);
    assert_eq!(v.state.run_mode, ApprovalMode::ReadOnly);
    again.cancel(&id).unwrap();
}

#[test]
fn pause_resume_and_rerun_from_a_step() {
    let e = env(FakePort::new(0));
    let id = e
        .svc
        .start(def(AGENT_GATE_DELIVER), inputs(), "repo", &e.repo, &[])
        .unwrap();
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    e.svc.pause(&id).unwrap();
    assert_eq!(e.svc.run(&id).unwrap().state.status, RunStatus::Paused);
    e.svc.resume(&id).unwrap();
    wait_for("running", || {
        e.svc.run(&id).unwrap().state.status == RunStatus::Running
    });
    e.svc.rerun_from(&id, "build").unwrap();
    wait_for("the second agent run", || {
        e.port.starts.lock().unwrap().len() == 2
    });
    wait_for("v2", || {
        e.svc.run(&id).unwrap().state.nodes["build"].versions.len() == 2
    });
    assert!(
        e.svc
            .deliverable(&id, "build", 1)
            .unwrap()
            .contains("built it"),
        "earlier versions are kept"
    );
    e.svc.cancel(&id).unwrap();
}

#[test]
fn the_files_of_a_run_are_private() {
    let e = env(FakePort::new(0));
    let id = e
        .svc
        .start(def(AGENT_GATE_DELIVER), inputs(), "repo", &e.repo, &[])
        .unwrap();
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(e.root.join("runs").join(&id)), 0o700);
        assert_eq!(
            mode(e.root.join("runs").join(&id).join("state.json")),
            0o600
        );
        assert_eq!(mode(e.root.join("runs").join(&id).join("host.json")), 0o600);
    }
    e.svc.cancel(&id).unwrap();
}

#[test]
fn library_templates_and_import_review() {
    let e = env(FakePort::new(0));
    assert_eq!(e.svc.templates().len(), 3);
    let t = e.svc.templates().remove(0);
    e.svc.save(&t, false).unwrap();
    assert!(matches!(
        e.svc.save(&t, false),
        Err(ServiceError::Library(_))
    ));
    assert_eq!(e.svc.list().loops.len(), 1);
    assert!(e.svc.review_import("{ not json").parse_error.is_some());
    e.svc.delete(&t.id).unwrap();
    assert!(e.svc.list().loops.is_empty());
}

fn second_service(e: &Env, port: Arc<FakePort>) -> LoopsService {
    LoopsService::new(Deps {
        root: e.root.clone(),
        port,
        jail: Arc::new(Jail::off()),
        clock: Arc::new(SystemClock),
        login_env: Arc::new(Default::default),
        shim_dir: None,
        require_git_guard: false,
        live_patterns: Arc::new(|_, _| vec![]),
        on_change: Arc::new(|_| {}),
        idle_wait: Duration::from_millis(10),
    })
}

#[test]
fn a_second_process_cannot_drive_a_run_whose_driver_is_alive_elsewhere() {
    let port = FakePort::new(0);
    let e = env(port.clone());
    let id = e
        .svc
        .start(def(AGENT_GATE_DELIVER), inputs(), "repo", &e.repo, &[])
        .unwrap();
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    let other = second_service(&e, port);
    for r in [
        other.resume(&id),
        other.pause(&id),
        other.cancel(&id),
        other.rerun_from(&id, "build"),
    ] {
        assert!(
            matches!(&r, Err(ServiceError::Invalid(m)) if m.contains("already being driven")),
            "{r:?}"
        );
    }
    // nothing of the run changed
    assert_eq!(e.svc.run(&id).unwrap().state.status, RunStatus::Running);
    // once the first driver is gone the second can take over
    e.svc.release_all();
    std::thread::sleep(Duration::from_millis(300));
    other.resume(&id).unwrap();
    other.cancel(&id).unwrap();
}

#[test]
fn many_callers_at_once_still_make_one_driver() {
    let port = FakePort::new(0);
    let e = env(port.clone());
    let id = e
        .svc
        .start(def(AGENT_GATE_DELIVER), inputs(), "repo", &e.repo, &[])
        .unwrap();
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    e.svc.release_all();
    std::thread::sleep(Duration::from_millis(300));
    let svc = Arc::new(e.svc);
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (svc, id) = (svc.clone(), id.clone());
            std::thread::spawn(move || {
                let r = svc.resume(&id);
                if let Err(e) = &r {
                    eprintln!("resume: {e}");
                }
                r.is_ok()
            })
        })
        .collect();
    let ok = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|x| *x)
        .count();
    assert_eq!(ok, 8, "every caller reaches the one driver");
    assert_eq!(svc.runs().iter().filter(|r| r.driving).count(), 1);
    svc.cancel(&id).unwrap();
}

const SCRIPT_BG: &str = r#"{
  "schema": 1, "id": "t3", "name": "T3", "approval": "edit",
  "nodes": [
    {"id":"check","layout":{"x":0,"y":0},"spec":{"type":"script","argv":["sh","bg.sh"],"timeoutSecs":2}},
    {"id":"review","layout":{"x":1,"y":0},"spec":{"type":"humanGate","message":"look"}},
    {"id":"ship","layout":{"x":2,"y":0},"spec":{"type":"deliver","title":"Ship","from":"check"}}
  ],
  "edges": [
    {"id":"e1","from":"check","to":"review","kind":"success"},
    {"id":"e2","from":"review","to":"ship","kind":"approved"}
  ]
}"#;

fn trusted_start(e: &Env, d: &LoopDef) -> String {
    let err = e
        .svc
        .start(d.clone(), BTreeMap::new(), "repo", &e.repo, &[])
        .unwrap_err();
    let ServiceError::NeedsTrust(items) = err else {
        panic!("start did not ask for trust: {err:?}")
    };
    e.svc
        .start(
            d.clone(),
            BTreeMap::new(),
            "repo",
            &e.repo,
            &[("check".into(), items[0].hash.clone())],
        )
        .unwrap()
}

#[test]
fn a_script_that_leaves_a_background_child_ends_its_step_at_once() {
    let e = env(FakePort::new(0));
    std::fs::write(e.repo.join("bg.sh"), "sleep 25 &\necho started\n").unwrap();
    let began = Instant::now();
    let id = trusted_start(&e, &def(SCRIPT_BG));
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    assert!(
        began.elapsed() < Duration::from_secs(10),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(
        e.svc.run(&id).unwrap().state.nodes["check"].status,
        NodeStatus::Succeeded
    );
}

#[test]
fn cancel_returns_promptly_and_ends_the_run_when_the_script_left_a_child() {
    let e = env(FakePort::new(0));
    std::fs::write(e.repo.join("bg.sh"), "sleep 25 &\nsleep 25\n").unwrap();
    let d = def(&SCRIPT_BG.replace(r#""timeoutSecs":2"#, r#""timeoutSecs":60"#));
    let id = trusted_start(&e, &d);
    std::thread::sleep(Duration::from_millis(400));
    let began = Instant::now();
    e.svc.cancel(&id).unwrap();
    assert!(
        began.elapsed() < Duration::from_secs(3),
        "{:?}",
        began.elapsed()
    );
    wait_for("cancelled", || {
        e.svc.run(&id).unwrap().state.status == RunStatus::Cancelled
    });
    wait_for("the driver to stop", || {
        !e.svc.runs().iter().any(|r| r.run_id == id && r.driving)
    });
}

#[test]
fn a_setting_tightened_during_a_step_reaches_the_next_script_of_the_live_run() {
    // the agent runs a while; the person tightens the setting meanwhile; the script after it must not run
    let port = FakePort::new(30);
    let e = env(port.clone());
    let d = def(r#"{
  "schema": 1, "id": "t4", "name": "T4", "approval": "automatic",
  "nodes": [
    {"id":"build","layout":{"x":0,"y":0},"spec":{"type":"agent","prompt":"go","role":"coder","provider":"claude","model":"m","place":{"kind":"local"},"timeoutSecs":30,"tokenBudget":100000}},
    {"id":"check","layout":{"x":1,"y":0},"spec":{"type":"script","argv":["sh","check.sh"],"timeoutSecs":20}},
    {"id":"review","layout":{"x":2,"y":0},"spec":{"type":"humanGate","message":"look"}},
    {"id":"ship","layout":{"x":3,"y":0},"spec":{"type":"deliver","title":"Ship","from":"build"}}
  ],
  "edges": [
    {"id":"e0","from":"build","to":"check","kind":"success"},
    {"id":"e1","from":"check","to":"review","kind":"success"},
    {"id":"e2","from":"review","to":"ship","kind":"approved"}
  ]
}"#);
    let id = trusted_start(&e, &d);
    wait_for("the agent", || !port.starts.lock().unwrap().is_empty());
    *port.user.lock().unwrap() = ApprovalMode::ReadOnly;
    wait_for("the run to end", || {
        e.svc.run(&id).unwrap().state.status.is_terminal()
    });
    assert!(
        !e.repo.join("checked.txt").exists(),
        "the script must not run"
    );
    let v = e.svc.run(&id).unwrap();
    assert_eq!(v.state.user_mode, ApprovalMode::ReadOnly);
}

#[test]
fn a_rerun_uses_the_current_setting_not_the_stored_one() {
    let port = FakePort::new(0);
    let e = env(port.clone());
    let id = trusted_start(&e, &def(WITH_SCRIPT));
    wait_for("the gate", || !e.svc.inbox().pending().is_empty());
    assert!(e.repo.join("checked.txt").exists());
    std::fs::remove_file(e.repo.join("checked.txt")).unwrap();
    *port.user.lock().unwrap() = ApprovalMode::ReadOnly;
    e.svc.rerun_from(&id, "check").unwrap();
    wait_for("the run to end", || {
        e.svc.run(&id).unwrap().state.status.is_terminal()
    });
    assert!(
        !e.repo.join("checked.txt").exists(),
        "no script runs after the setting was tightened"
    );
    assert_eq!(
        e.svc.run(&id).unwrap().state.user_mode,
        ApprovalMode::ReadOnly
    );
}
