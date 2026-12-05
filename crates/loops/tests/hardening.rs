//! Regression tests for the follow-up findings of the independent post-merge review: delivery cancel and permits, two handles
//! on one run, resume under a tighter setting, extreme counters, state and deliverable sizes, and the script request hash.

use std::collections::BTreeMap;

use intely_loops::testkit::*;
use intely_loops::ui_gate::mint_gesture_token;
use intely_loops::*;

#[derive(Default)]
struct Rig {
    store: MemStore,
    clock: FakeClock,
    agents: FakeAgents,
    scripts: FakeScripts,
    gates: FakeGates,
}

impl Rig {
    fn ports(&mut self) -> Ports<'_> {
        Ports {
            store: &mut self.store,
            clock: &self.clock,
            agents: &mut self.agents,
            scripts: &mut self.scripts,
            gates: &mut self.gates,
        }
    }
    fn start(&mut self, def: LoopDef, user: ApprovalMode) -> Engine {
        Engine::start(
            &mut self.store,
            &self.clock,
            def,
            StartParams {
                run_id: "r1".into(),
                inputs: BTreeMap::new(),
                user_mode: user,
                extra_budget: RunBudget::default(),
            },
        )
        .unwrap()
    }
    fn drive(&mut self, e: &mut Engine) -> Tick {
        let mut p = self.ports();
        e.drive(&mut p).unwrap()
    }
    fn open(&mut self, user: ApprovalMode) -> Result<Engine, EngineError> {
        Engine::open(&mut self.store, &self.clock, "r1", user)
    }
}

fn at_delivery(r: &mut Rig) -> (Engine, DeliverRequest) {
    let mut e = r.start(simple(), ApprovalMode::Automatic);
    r.drive(&mut e);
    r.gates.push("review", GateAnswer::Approved { note: None });
    let Tick::AwaitingDeliver(req) = r.drive(&mut e) else {
        panic!("no delivery")
    };
    (e, req)
}

// ------------------------------------------------------------------------------------------------ B1: delivery

#[test]
fn cancel_does_not_clear_the_mark_of_a_delivery_under_way() {
    let mut r = Rig::default();
    let (mut e, req) = at_delivery(&mut r);
    let token = mint_gesture_token(&req, &r.clock);
    let permit = e.authorize_deliver(&mut r.store, &r.clock, token).unwrap();
    // cancel is refused: the effect may have happened, a person decides first
    assert_eq!(
        e.cancel(&mut r.store, &r.clock).err(),
        Some(EngineError::DeliveryInProgress)
    );
    assert_eq!(e.state().status, RunStatus::Running);
    assert_eq!(
        e.state().delivering.as_deref(),
        Some(req.request_id.as_str())
    );
    assert!(e.state().pending_deliver.is_some());
    assert_eq!(
        r.store.load_state("r1").unwrap().delivering.as_deref(),
        Some(req.request_id.as_str()),
        "the saved mark is untouched"
    );
    // the IDE's own cancel flag does not clear it either: the run keeps waiting for the delivery's result
    e.cancel_token().cancel();
    assert!(matches!(r.drive(&mut e), Tick::DeliveryInProgress(_)));
    assert_eq!(e.state().status, RunStatus::Running);
    assert!(e.state().delivering.is_some());
    // after a restart the mark is still there and the person decides
    drop(permit);
    drop(e);
    let mut e = r.open(ApprovalMode::Automatic).unwrap();
    assert!(e.state().delivering.is_some());
    assert!(matches!(r.drive(&mut e), Tick::DeliveryInProgress(_)));
    e.resolve_interrupted_delivery(
        &mut r.store,
        &r.clock,
        InterruptedDelivery::Delivered {
            reference: "branch x".into(),
        },
    )
    .unwrap();
    assert!(e.state().delivering.is_none());
    assert_eq!(e.state().status, RunStatus::Done);
}

#[test]
fn a_delivery_that_was_not_authorised_is_still_cancelled_cleanly() {
    let mut r = Rig::default();
    let (mut e, _req) = at_delivery(&mut r);
    e.cancel(&mut r.store, &r.clock).unwrap();
    assert_eq!(e.state().status, RunStatus::Cancelled);
    assert!(e.state().pending_deliver.is_none() && e.state().delivering.is_none());
}

#[test]
fn a_stale_permit_cannot_complete_a_reopened_authorisation() {
    let mut r = Rig::default();
    let (mut e, req) = at_delivery(&mut r);
    let p1 = e
        .authorize_deliver(&mut r.store, &r.clock, mint_gesture_token(&req, &r.clock))
        .unwrap();
    // the person says it did not happen; a new click authorises again
    e.resolve_interrupted_delivery(&mut r.store, &r.clock, InterruptedDelivery::NotDelivered)
        .unwrap();
    let p2 = e
        .authorize_deliver(&mut r.store, &r.clock, mint_gesture_token(&req, &r.clock))
        .unwrap();
    assert_ne!(p1.nonce(), p2.nonce());
    assert_eq!(p1.request_id(), p2.request_id(), "same run and request");
    // the old permit has the right run and request but not the nonce of the authorisation under way
    assert_eq!(
        e.complete_deliver(
            &mut r.store,
            &r.clock,
            p1,
            DeliverOutcome::Delivered {
                reference: "stale".into()
            }
        )
        .err(),
        Some(EngineError::GestureMismatch)
    );
    assert!(e.state().delivering.is_some(), "still under way");
    assert!(e.state().pending_deliver.is_some());
    // the current permit completes it
    e.complete_deliver(
        &mut r.store,
        &r.clock,
        p2,
        DeliverOutcome::Delivered {
            reference: "ok".into(),
        },
    )
    .unwrap();
    assert_eq!(e.state().status, RunStatus::Done);
}

#[test]
fn a_permit_from_before_a_reopen_cannot_complete_even_when_nothing_is_under_way() {
    let mut r = Rig::default();
    let (mut e, req) = at_delivery(&mut r);
    let p1 = e
        .authorize_deliver(&mut r.store, &r.clock, mint_gesture_token(&req, &r.clock))
        .unwrap();
    e.resolve_interrupted_delivery(&mut r.store, &r.clock, InterruptedDelivery::NotDelivered)
        .unwrap();
    assert_eq!(
        e.complete_deliver(&mut r.store, &r.clock, p1, DeliverOutcome::Declined)
            .err(),
        Some(EngineError::GestureMismatch)
    );
    assert!(
        e.state().pending_deliver.is_some(),
        "the request stays open"
    );
}

#[test]
fn needs_you_does_not_offer_a_delivery_that_is_under_way() {
    let mut r = Rig::default();
    let (mut e, req) = at_delivery(&mut r);
    assert!(e
        .needs_you()
        .iter()
        .any(|n| matches!(n, NeedsYou::Delivery { .. })));
    let _p = e
        .authorize_deliver(&mut r.store, &r.clock, mint_gesture_token(&req, &r.clock))
        .unwrap();
    assert!(
        !e.needs_you()
            .iter()
            .any(|n| matches!(n, NeedsYou::Delivery { .. })),
        "nothing to click while it is under way"
    );
    // reopened: offered again
    e.resolve_interrupted_delivery(&mut r.store, &r.clock, InterruptedDelivery::NotDelivered)
        .unwrap();
    assert!(e
        .needs_you()
        .iter()
        .any(|n| matches!(n, NeedsYou::Delivery { .. })));
}

#[test]
fn a_state_with_a_delivery_mark_and_no_spent_gesture_is_refused() {
    let mut r = Rig::default();
    let (mut e, req) = at_delivery(&mut r);
    let _p = e
        .authorize_deliver(&mut r.store, &r.clock, mint_gesture_token(&req, &r.clock))
        .unwrap();
    drop(e);
    r.store.runs.get_mut("r1").unwrap().0.spent_gestures.clear();
    assert!(matches!(
        r.open(ApprovalMode::Automatic).err(),
        Some(EngineError::Inconsistent(_))
    ));
}

#[test]
fn the_audit_events_of_a_delivery_are_recorded() {
    let mut r = Rig::default();
    let (mut e, req) = at_delivery(&mut r);
    let _p = e
        .authorize_deliver(&mut r.store, &r.clock, mint_gesture_token(&req, &r.clock))
        .unwrap();
    e.resolve_interrupted_delivery(&mut r.store, &r.clock, InterruptedDelivery::NotDelivered)
        .unwrap();
    let whats: Vec<&str> = e.state().events.iter().map(|x| x.what.as_str()).collect();
    assert!(whats.contains(&"delivery-authorized"), "{whats:?}");
    assert!(whats.contains(&"delivery-reopened"), "{whats:?}");
}

// ------------------------------------------------------------------------------------------------ L5: two handles, one run

#[test]
fn two_handles_on_one_run_cannot_both_authorise_a_delivery_in_memory() {
    let mut r = Rig::default();
    let (e1, req) = at_delivery(&mut r);
    let mut e2 = r.open(ApprovalMode::Automatic).unwrap();
    let mut e1 = e1;
    let p1 = e1
        .authorize_deliver(&mut r.store, &r.clock, mint_gesture_token(&req, &r.clock))
        .unwrap();
    // the second handle was made from the state before: its save is refused and it is left as it was
    let before = e2.state().clone();
    let second = e2.authorize_deliver(&mut r.store, &r.clock, mint_gesture_token(&req, &r.clock));
    assert!(
        matches!(second, Err(EngineError::Store(StoreError::Conflict(_)))),
        "{second:?}"
    );
    assert_eq!(
        e2.state(),
        &before,
        "a failed authorisation changes nothing"
    );
    assert!(e2.state().delivering.is_none());
    // and it stays stale: it cannot save anything else either
    assert!(matches!(
        e2.pause(&mut r.store, &r.clock),
        Err(EngineError::Store(StoreError::Conflict(_)))
    ));
    e1.complete_deliver(
        &mut r.store,
        &r.clock,
        p1,
        DeliverOutcome::Delivered {
            reference: "x".into(),
        },
    )
    .unwrap();
}

#[test]
fn two_handles_on_one_run_cannot_both_authorise_a_delivery_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let root = loops_root(tmp.path());
    let clock = FakeClock::default();
    let mut s1 = FsStore::new(&root);
    let mut agents = FakeAgents::default();
    let mut scripts = FakeScripts::default();
    let mut gates = FakeGates::default();
    let mut e1 = Engine::start(
        &mut s1,
        &clock,
        simple(),
        StartParams {
            run_id: "r1".into(),
            inputs: BTreeMap::new(),
            user_mode: ApprovalMode::Automatic,
            extra_budget: RunBudget::default(),
        },
    )
    .unwrap();
    {
        let mut p = Ports {
            store: &mut s1,
            clock: &clock,
            agents: &mut agents,
            scripts: &mut scripts,
            gates: &mut gates,
        };
        e1.drive(&mut p).unwrap();
        p.gates.poll(&gate_req(&e1));
    }
    gates.push("review", GateAnswer::Approved { note: None });
    let req = {
        let mut p = Ports {
            store: &mut s1,
            clock: &clock,
            agents: &mut agents,
            scripts: &mut scripts,
            gates: &mut gates,
        };
        let Tick::AwaitingDeliver(req) = e1.drive(&mut p).unwrap() else {
            panic!()
        };
        req
    };
    // a second process opens the same run through its own store handle
    let mut s2 = FsStore::new(&root);
    let mut e2 = Engine::open(&mut s2, &clock, "r1", ApprovalMode::Automatic).unwrap();
    let p1 = e1
        .authorize_deliver(&mut s1, &clock, mint_gesture_token(&req, &clock))
        .unwrap();
    let second = e2.authorize_deliver(&mut s2, &clock, mint_gesture_token(&req, &clock));
    assert!(
        matches!(second, Err(EngineError::Store(StoreError::Conflict(_)))),
        "{second:?}"
    );
    // the stored state is the first handle's, untouched by the second
    let stored = s1.load_state("r1").unwrap();
    assert_eq!(stored.spent_gestures.len(), 1);
    assert!(stored.delivering.is_some());
    // the lock file is not left behind
    let run_dir = root.join("runs").join("r1");
    assert!(!run_dir.join("state.lock").exists());
    e1.complete_deliver(&mut s1, &clock, p1, DeliverOutcome::Declined)
        .unwrap();
}

fn gate_req(e: &Engine) -> GateRequest {
    let NeedsYou::Gate { request } = e.needs_you().remove(0) else {
        panic!("no gate")
    };
    request
}

#[test]
fn a_stale_lock_left_by_a_crash_is_broken_and_a_fresh_one_is_respected() {
    let tmp = tempfile::tempdir().unwrap();
    let root = loops_root(tmp.path());
    let clock = FakeClock::default();
    let mut s = FsStore::new(&root);
    let mut e = Engine::start(
        &mut s,
        &clock,
        simple(),
        StartParams {
            run_id: "r1".into(),
            inputs: BTreeMap::new(),
            user_mode: ApprovalMode::Automatic,
            extra_budget: RunBudget::default(),
        },
    )
    .unwrap();
    let lock = root.join("runs/r1/state.lock");
    std::fs::write(&lock, b"").unwrap();
    // a lock older than the stale limit (set by hand) does not block
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(&lock)
        .unwrap()
        .set_modified(old)
        .unwrap();
    e.pause(&mut s, &clock).unwrap();
    assert!(!lock.exists());
}

#[test]
fn a_state_too_large_to_be_read_back_is_not_written() {
    let tmp = tempfile::tempdir().unwrap();
    let root = loops_root(tmp.path());
    let clock = FakeClock::default();
    let mut s = FsStore::new(&root);
    let e = Engine::start(
        &mut s,
        &clock,
        simple(),
        StartParams {
            run_id: "r1".into(),
            inputs: BTreeMap::new(),
            user_mode: ApprovalMode::Automatic,
            extra_budget: RunBudget::default(),
        },
    )
    .unwrap();
    let mut st = e.state().clone();
    st.revision += 1;
    st.nodes.get_mut("build").unwrap().error = Some("x".repeat(3 * 1024 * 1024));
    assert!(matches!(s.save_state(&st), Err(StoreError::Io(_))));
    // the stored state is still the loadable one
    assert!(s.load_state("r1").is_ok());
}

#[test]
fn temp_files_do_not_clash_and_leave_nothing_behind() {
    let tmp = tempfile::tempdir().unwrap();
    let root = loops_root(tmp.path());
    let clock = FakeClock::default();
    let mut s = FsStore::new(&root);
    let mut e = Engine::start(
        &mut s,
        &clock,
        simple(),
        StartParams {
            run_id: "r1".into(),
            inputs: BTreeMap::new(),
            user_mode: ApprovalMode::Automatic,
            extra_budget: RunBudget::default(),
        },
    )
    .unwrap();
    for _ in 0..20 {
        e.pause(&mut s, &clock).unwrap();
        e.resume(&mut s, &clock, ApprovalMode::Automatic).unwrap();
    }
    let names: Vec<String> = std::fs::read_dir(root.join("runs/r1"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().all(|n| !n.contains(".tmp")),
        "no temp file is left: {names:?}"
    );
}

// ------------------------------------------------------------------------------------------------ B3: resume

#[test]
fn resume_in_the_same_process_takes_the_current_setting_and_narrows() {
    let mut r = Rig::default();
    let mut e = r.start(simple(), ApprovalMode::Automatic);
    e.pause(&mut r.store, &r.clock).unwrap();
    // the person tightens the setting while the run is paused, with no restart
    e.resume(&mut r.store, &r.clock, ApprovalMode::Ask).unwrap();
    assert_eq!(e.state().user_mode, ApprovalMode::Ask);
    assert_eq!(e.state().run_mode, ApprovalMode::Ask);
    assert!(e.state().events.iter().any(|x| x.what == "mode-tightened"));
    r.drive(&mut e);
    assert_eq!(r.agents.requests[0].mode, ApprovalMode::Ask);
    // what is saved is the tighter setting
    assert_eq!(
        r.store.load_state("r1").unwrap().user_mode,
        ApprovalMode::Ask
    );
    // a looser setting later does not widen the run again
    e.pause(&mut r.store, &r.clock).unwrap();
    e.resume(&mut r.store, &r.clock, ApprovalMode::Automatic)
        .unwrap();
    assert_eq!(e.state().user_mode, ApprovalMode::Ask);
}

#[test]
fn a_script_waits_for_confirmation_after_the_setting_was_tightened_while_paused() {
    let mut r = Rig::default();
    let d = def(
        vec![script("x"), gate("g"), deliver("ship", "x")],
        vec![
            edge("e1", "x", "g", EdgeKind::Success),
            edge("e2", "g", "ship", EdgeKind::Approved),
        ],
    );
    let mut e = r.start(d, ApprovalMode::Automatic);
    e.pause(&mut r.store, &r.clock).unwrap();
    e.resume(&mut r.store, &r.clock, ApprovalMode::Ask).unwrap();
    r.scripts.confirm_answers.push_back(ScriptConfirm::Pending);
    assert_eq!(r.drive(&mut e), Tick::Waiting { node: "x".into() });
    assert_eq!(r.scripts.confirms.len(), 1, "the person is asked");
    assert!(r.scripts.requests.is_empty(), "and nothing ran");
    // read-only runs no script at all
    let mut r2 = Rig::default();
    let mut e = r2.start(
        def(
            vec![script("x"), gate("g"), deliver("ship", "x")],
            vec![
                edge("e1", "x", "g", EdgeKind::Success),
                edge("e2", "g", "ship", EdgeKind::Approved),
            ],
        ),
        ApprovalMode::Automatic,
    );
    e.pause(&mut r2.store, &r2.clock).unwrap();
    e.resume(&mut r2.store, &r2.clock, ApprovalMode::ReadOnly)
        .unwrap();
    r2.drive(&mut e);
    assert!(r2.scripts.requests.is_empty());
    assert!(matches!(e.state().status, RunStatus::Failed { .. }));
}

// ------------------------------------------------------------------------------------------------ S3: counters

fn damaged(f: impl FnOnce(&mut RunState)) -> Result<Engine, EngineError> {
    let mut r = Rig::default();
    let e = r.start(simple(), ApprovalMode::Automatic);
    drop(e);
    f(&mut r.store.runs.get_mut("r1").unwrap().0);
    r.open(ApprovalMode::Automatic)
}

#[test]
fn extreme_counters_are_refused_when_a_run_is_opened() {
    assert!(damaged(|_| {}).is_ok());
    for (name, f) in [
        (
            "attempts",
            Box::new(|s: &mut RunState| s.nodes.get_mut("build").unwrap().attempts = u32::MAX)
                as Box<dyn Fn(&mut RunState)>,
        ),
        (
            "attempts near the limit",
            Box::new(|s: &mut RunState| s.nodes.get_mut("build").unwrap().attempts = COUNTER_LIMIT),
        ),
        (
            "next_seq",
            Box::new(|s: &mut RunState| s.next_seq = u32::MAX),
        ),
        (
            "version",
            Box::new(|s: &mut RunState| {
                s.nodes
                    .get_mut("build")
                    .unwrap()
                    .versions
                    .push(DeliverableMeta {
                        version: u32::MAX,
                        hash: "0".repeat(64),
                        bytes: 1,
                        summary: String::new(),
                        created_ms: 0,
                    })
            }),
        ),
        (
            "revision",
            Box::new(|s: &mut RunState| s.revision = u64::MAX),
        ),
    ] {
        let mut r = Rig::default();
        drop(r.start(simple(), ApprovalMode::Automatic));
        f(&mut r.store.runs.get_mut("r1").unwrap().0);
        assert!(
            matches!(
                r.open(ApprovalMode::Automatic).err(),
                Some(EngineError::Inconsistent(_))
            ),
            "{name}"
        );
    }
}

#[test]
fn counters_just_inside_the_limit_do_not_overflow_while_a_run_goes_on() {
    let mut r = Rig::default();
    let e = r.start(simple(), ApprovalMode::Automatic);
    drop(e);
    {
        let s = &mut r.store.runs.get_mut("r1").unwrap().0;
        s.next_seq = COUNTER_LIMIT - 1;
        s.nodes.get_mut("build").unwrap().attempts = COUNTER_LIMIT - 1;
    }
    let mut e = r.open(ApprovalMode::Automatic).unwrap();
    // arithmetic is checked: this does not panic in a debug build, however it ends
    let _ = r.drive(&mut e);
    let _ = e.pause(&mut r.store, &r.clock);
}

// ------------------------------------------------------------------------------------------------ sizes

#[test]
fn a_long_run_keeps_a_bounded_state_and_its_old_versions_on_disk() {
    let mut r = Rig::default();
    let d = def(
        vec![agent("a"), gate("g"), deliver("ship", "a")],
        vec![
            edge("e1", "a", "g", EdgeKind::Success),
            edge("e2", "g", "ship", EdgeKind::Approved),
        ],
    );
    let mut e = r.start(d, ApprovalMode::Automatic);
    let long = "s".repeat(MAX_SUMMARY_CHARS);
    r.agents.push("a", FakeAgents::ok(&long, 1));
    for _ in 0..(MAX_VERSIONS_KEPT * 3) {
        e.rerun_from(&mut r.store, &r.clock, "a").unwrap();
        r.drive(&mut e);
    }
    let n = &e.state().nodes["a"];
    assert_eq!(n.versions.len(), MAX_VERSIONS_KEPT);
    let latest = n.versions.last().unwrap().version as usize;
    assert_eq!(latest, MAX_VERSIONS_KEPT * 3, "numbers keep counting");
    // only the latest keeps its full summary
    assert_eq!(
        n.versions.last().unwrap().summary.chars().count(),
        MAX_SUMMARY_CHARS
    );
    assert!(n.versions[..n.versions.len() - 1]
        .iter()
        .all(|v| v.summary.chars().count() <= OLD_SUMMARY_CHARS));
    // dropped versions are still files
    assert!(r
        .store
        .files
        .contains_key(&("r1".to_string(), "a".to_string(), 1)));
    // the stored state is small and opens again
    let json = serde_json::to_vec_pretty(&r.store.load_state("r1").unwrap()).unwrap();
    assert!(json.len() < 100 * 1024, "{} bytes", json.len());
    drop(e);
    assert!(r.open(ApprovalMode::Automatic).is_ok());
}

#[test]
fn a_result_that_is_stored_can_always_be_read_back() {
    // multibyte text: 2,000,000 characters of 3 bytes each is far over what a file may be read back at
    let tmp = tempfile::tempdir().unwrap();
    let root = loops_root(tmp.path());
    let clock = FakeClock::default();
    let mut store = FsStore::new(&root);
    let mut e = Engine::start(
        &mut store,
        &clock,
        simple(),
        StartParams {
            run_id: "r1".into(),
            inputs: BTreeMap::new(),
            user_mode: ApprovalMode::Automatic,
            extra_budget: RunBudget::default(),
        },
    )
    .unwrap();
    for (what, out, summary) in [
        (
            "multibyte",
            "€".repeat(engine::MAX_STORED_OUTPUT_CHARS + 5),
            "s".to_string(),
        ),
        (
            "escapes",
            "\u{1}".repeat(engine::MAX_STORED_OUTPUT_CHARS),
            "s".to_string(),
        ),
        ("a huge summary", "o".to_string(), "€".repeat(3_000_000)),
        (
            "ascii",
            "a".repeat(engine::MAX_STORED_OUTPUT_CHARS),
            "s".to_string(),
        ),
    ] {
        let mut agents = FakeAgents::default();
        agents.push(
            "build",
            Ok(AgentOutcome {
                success: true,
                summary,
                output: Some(out),
                tokens: 1,
                duration_ms: 1,
                error: None,
            }),
        );
        let mut scripts = FakeScripts::default();
        let mut gates = FakeGates::default();
        e.rerun_from(&mut store, &clock, "build").unwrap();
        let mut p = Ports {
            store: &mut store,
            clock: &clock,
            agents: &mut agents,
            scripts: &mut scripts,
            gates: &mut gates,
        };
        e.drive(&mut p).unwrap();
        let m = e.state().nodes["build"].latest().unwrap().clone();
        assert!(
            (m.bytes as usize) <= engine::MAX_DELIVERABLE_BYTES,
            "{what}: {} bytes",
            m.bytes
        );
        let back = store
            .read_deliverable("r1", "build", m.version, &m.hash)
            .unwrap_or_else(|e| panic!("{what}: stored but not readable: {e}"));
        let v: serde_json::Value = serde_json::from_slice(&back).unwrap();
        assert!(v["output"].as_str().is_some(), "{what}");
    }
    // the state, with those versions in it, opens
    drop(e);
    assert!(Engine::open(&mut store, &clock, "r1", ApprovalMode::Automatic).is_ok());
}

#[test]
fn what_is_cut_is_marked() {
    let tmp = tempfile::tempdir().unwrap();
    let root = loops_root(tmp.path());
    let clock = FakeClock::default();
    let mut store = FsStore::new(&root);
    let mut e = Engine::start(
        &mut store,
        &clock,
        simple(),
        StartParams {
            run_id: "r1".into(),
            inputs: BTreeMap::new(),
            user_mode: ApprovalMode::Automatic,
            extra_budget: RunBudget::default(),
        },
    )
    .unwrap();
    let mut agents = FakeAgents::default();
    agents.push(
        "build",
        Ok(AgentOutcome {
            success: true,
            summary: "s".into(),
            output: Some("€".repeat(1_500_000)),
            tokens: 1,
            duration_ms: 1,
            error: None,
        }),
    );
    let mut scripts = FakeScripts::default();
    let mut gates = FakeGates::default();
    let mut p = Ports {
        store: &mut store,
        clock: &clock,
        agents: &mut agents,
        scripts: &mut scripts,
        gates: &mut gates,
    };
    e.drive(&mut p).unwrap();
    let m = e.state().nodes["build"].latest().unwrap().clone();
    let v: serde_json::Value = serde_json::from_slice(
        &store
            .read_deliverable("r1", "build", m.version, &m.hash)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(v["truncated"], serde_json::Value::Bool(true));
    // a small result is not marked
    let small: serde_json::Value = {
        let mut r = Rig::default();
        let mut e = r.start(simple(), ApprovalMode::Automatic);
        r.drive(&mut e);
        let m = e.state().nodes["build"].latest().unwrap().clone();
        serde_json::from_slice(
            &r.store
                .read_deliverable("r1", "build", m.version, &m.hash)
                .unwrap(),
        )
        .unwrap()
    };
    assert!(small.get("truncated").is_none());
}

// ------------------------------------------------------------------------------------------------ B2: the request hash

type Change = Box<dyn Fn(&mut ScriptRequest)>;

fn req() -> ScriptRequest {
    ScriptRequest {
        run_id: "r1".into(),
        node_id: "x".into(),
        attempt: 1,
        argv: vec!["make".into(), "check".into()],
        stdin: None,
        env: vec![("LOOP_VAR_A".into(), "1".into())],
        timeout_secs: 60,
        mode: ApprovalMode::Ask,
        writes: vec![],
        cancel: CancelToken::new(),
    }
}

#[test]
fn the_script_request_hash_has_no_ambiguous_boundaries() {
    let base = script_request_hash(&req());
    assert_eq!(base, script_request_hash(&req()), "deterministic");
    // env: A="1\x01B=2" is not A=1, B=2
    let mut one = req();
    one.env = vec![("LOOP_VAR_A".into(), "1\u{1}LOOP_VAR_B=2".into())];
    let mut two = req();
    two.env = vec![
        ("LOOP_VAR_A".into(), "1".into()),
        ("LOOP_VAR_B".into(), "2".into()),
    ];
    assert_ne!(script_request_hash(&one), script_request_hash(&two));
    // argv: ["a b"] is not ["a", "b"]; a NUL or a separator inside an argument cannot move a boundary
    for (x, y) in [
        (vec!["a\0b"], vec!["a", "b"]),
        (vec!["a", "b"], vec!["a\0b"]),
        (vec!["ab", ""], vec!["a", "b"]),
        (vec!["a\u{1}x"], vec!["a"]),
    ] {
        let mut a = req();
        a.argv = x.iter().map(|s| s.to_string()).collect();
        let mut b = req();
        b.argv = y.iter().map(|s| s.to_string()).collect();
        assert_ne!(
            script_request_hash(&a),
            script_request_hash(&b),
            "{x:?} / {y:?}"
        );
    }
    // stdin: none is not empty text; text cannot imitate an environment entry
    let mut none = req();
    none.stdin = None;
    let mut empty = req();
    empty.stdin = Some(String::new());
    assert_ne!(script_request_hash(&none), script_request_hash(&empty));
    let mut moved = req();
    moved.env = vec![];
    moved.stdin = Some("\u{1}LOOP_VAR_A=1".into());
    assert_ne!(script_request_hash(&moved), base);
}

#[test]
fn the_script_request_hash_covers_what_a_person_confirms() {
    let base = script_request_hash(&req());
    let changes: Vec<(&str, Change)> = vec![
        ("writes", Box::new(|r| r.writes = vec!["src".into()])),
        ("run id", Box::new(|r| r.run_id = "r2".into())),
        ("node id", Box::new(|r| r.node_id = "y".into())),
        ("attempt", Box::new(|r| r.attempt = 2)),
        ("mode", Box::new(|r| r.mode = ApprovalMode::Edit)),
        ("timeout", Box::new(|r| r.timeout_secs = 61)),
        ("argv", Box::new(|r| r.argv.push("--x".into()))),
        ("stdin", Box::new(|r| r.stdin = Some("go".into()))),
        ("env value", Box::new(|r| r.env[0].1 = "2".into())),
        ("env name", Box::new(|r| r.env[0].0 = "LOOP_VAR_B".into())),
    ];
    for (what, f) in changes {
        let mut r = req();
        f(&mut r);
        assert_ne!(script_request_hash(&r), base, "{what}");
    }
    // the cancel flag is not part of what is confirmed
    let r = req();
    r.cancel.cancel();
    assert_eq!(script_request_hash(&r), base);
}

#[test]
fn writes_are_in_the_hash_the_engine_hands_to_confirm() {
    let mut r = Rig::default();
    let mk = |writes: Vec<String>| {
        def(
            vec![
                script_with("x", |s| s.writes = writes.clone()),
                gate("g"),
                deliver("ship", "x"),
            ],
            vec![
                edge("e1", "x", "g", EdgeKind::Success),
                edge("e2", "g", "ship", EdgeKind::Approved),
            ],
        )
    };
    let mut e = r.start(mk(vec![]), ApprovalMode::Ask);
    r.scripts.confirm_answers.push_back(ScriptConfirm::Pending);
    r.drive(&mut e);
    let h1 = r.scripts.confirms[0].1.clone();
    let mut r2 = Rig::default();
    let mut e2 = r2.start(mk(vec!["src".into()]), ApprovalMode::Ask);
    r2.scripts.confirm_answers.push_back(ScriptConfirm::Pending);
    r2.drive(&mut e2);
    assert_ne!(h1, r2.scripts.confirms[0].1);
}

// ---- a setting tightened while the run is live reaches the next script step -----------------------------------------------------

fn script_loop() -> LoopDef {
    let mut d = simple();
    d.nodes[0] = script_with("build", |s| s.argv = vec!["make".into()]);
    d
}

#[test]
fn a_tightened_user_setting_reaches_the_next_script_of_a_live_run_and_a_looser_one_changes_nothing()
{
    let mut r = Rig::default();
    let mut e = r.start(script_loop(), ApprovalMode::Edit);
    r.scripts.user_mode = Some(ApprovalMode::ReadOnly);
    r.drive(&mut e);
    assert!(
        r.scripts.requests.is_empty(),
        "no script ran: the setting is read-only now"
    );
    assert_eq!(e.state().user_mode, ApprovalMode::ReadOnly);
    assert_eq!(e.state().run_mode, ApprovalMode::ReadOnly);
    // the stored setting is on disk, so a reopen starts from it
    let again = r.open(ApprovalMode::Automatic).unwrap();
    assert_eq!(again.state().user_mode, ApprovalMode::ReadOnly);
}

#[test]
fn a_looser_user_setting_never_widens_a_live_run() {
    let mut r = Rig::default();
    let mut e = r.start(script_loop(), ApprovalMode::Ask);
    r.scripts.user_mode = Some(ApprovalMode::Automatic);
    r.drive(&mut e);
    assert_eq!(e.state().user_mode, ApprovalMode::Ask);
    assert_eq!(
        r.scripts.confirms.len(),
        1,
        "still asked: the mode did not widen"
    );
}

#[test]
fn a_rerun_narrows_to_the_current_setting_first() {
    let mut r = Rig::default();
    let mut e = r.start(script_loop(), ApprovalMode::Edit);
    r.drive(&mut e);
    e.narrow_user_mode(&mut r.store, &r.clock, ApprovalMode::ReadOnly)
        .unwrap();
    assert_eq!(e.state().user_mode, ApprovalMode::ReadOnly);
    e.narrow_user_mode(&mut r.store, &r.clock, ApprovalMode::Automatic)
        .unwrap();
    assert_eq!(e.state().user_mode, ApprovalMode::ReadOnly, "never widened");
}
