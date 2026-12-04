//! The folder-backed store and the library.

use std::collections::BTreeMap;

use intely_loops::testkit::*;
use intely_loops::*;

fn start(store: &mut FsStore, clock: &FakeClock, def: LoopDef, id: &str) -> Engine {
    Engine::start(
        store,
        clock,
        def,
        StartParams {
            run_id: id.into(),
            inputs: BTreeMap::new(),
            user_mode: ApprovalMode::Ask,
            extra_budget: RunBudget::default(),
        },
    )
    .unwrap()
}

#[test]
fn a_run_lives_under_the_loops_folder_and_resumes_from_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let root = loops_root(tmp.path());
    assert_eq!(root, tmp.path().join("loops"));
    let mut store = FsStore::new(&root);
    let clock = FakeClock::default();
    let (mut agents, mut scripts, mut gates) = (
        FakeAgents::default(),
        FakeScripts::default(),
        FakeGates::default(),
    );
    agents.push("build", FakeAgents::ok("hello", 5));
    let mut e = start(&mut store, &clock, simple(), "run-1");
    {
        let mut p = Ports {
            store: &mut store,
            clock: &clock,
            agents: &mut agents,
            scripts: &mut scripts,
            gates: &mut gates,
        };
        assert_eq!(
            e.drive(&mut p).unwrap(),
            Tick::Waiting {
                node: "review".into()
            }
        );
    }
    let run = root.join("runs/run-1");
    assert!(run.join("def.json").is_file() && run.join("state.json").is_file());
    let v1 = run.join("build/v1");
    assert!(v1.is_file());
    let meta = e.state().nodes["build"].versions[0].clone();
    let bytes = std::fs::read(&v1).unwrap();
    assert_eq!(store::sha256_hex(&bytes), meta.hash);
    assert!(
        std::fs::metadata(&v1).unwrap().permissions().readonly(),
        "a deliverable is written read-only"
    );
    assert!(String::from_utf8(bytes).unwrap().contains("hello"));
    // a new process: open from disk only
    drop(e);
    let mut store2 = FsStore::new(&root);
    let e2 = Engine::open(&mut store2, &clock, "run-1", ApprovalMode::Automatic).unwrap();
    assert_eq!(e2.state().nodes["review"].status, NodeStatus::WaitingGate);
    assert_eq!(store2.list_runs(), vec!["run-1".to_string()]);
    // nothing is written outside the loops folder
    let outside: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    assert_eq!(outside, vec!["loops".to_string()]);
}

#[test]
fn a_deliverable_version_is_never_overwritten_and_a_changed_file_is_noticed() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = FsStore::new(tmp.path().join("loops"));
    let clock = FakeClock::default();
    start(&mut store, &clock, simple(), "run-1");
    store.put_deliverable("run-1", "build", 1, b"one").unwrap();
    assert!(matches!(
        store.put_deliverable("run-1", "build", 1, b"two"),
        Err(StoreError::Exists(_))
    ));
    assert_eq!(
        store
            .read_deliverable("run-1", "build", 1, &store::sha256_hex(b"one"))
            .unwrap(),
        b"one"
    );
    assert!(matches!(
        store.read_deliverable("run-1", "build", 1, &store::sha256_hex(b"other")),
        Err(StoreError::Corrupt(_))
    ));
    assert!(matches!(
        store.put_deliverable("run-1", "build", 0, b"x"),
        Err(StoreError::BadId(_))
    ));
}

#[test]
fn ids_cannot_escape_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = FsStore::new(tmp.path().join("loops"));
    for bad in ["../x", "a/b", "", "A", "a.b", "..", "a\\b"] {
        assert!(
            matches!(store.load_state(bad), Err(StoreError::BadId(_))),
            "{bad}"
        );
        assert!(
            matches!(
                store.put_deliverable("run-1", bad, 1, b"x"),
                Err(StoreError::BadId(_))
            ),
            "{bad}"
        );
    }
    let lib = Library::new(tmp.path().join("loops"));
    assert!(lib.load("../x").is_err() && lib.delete("../x").is_err());
    assert!(!lib.exists("../x"));
}

#[test]
fn a_damaged_state_file_is_reported_not_guessed() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = FsStore::new(tmp.path().join("loops"));
    let clock = FakeClock::default();
    start(&mut store, &clock, simple(), "run-1");
    std::fs::write(tmp.path().join("loops/runs/run-1/state.json"), "{ broken").unwrap();
    assert!(matches!(
        store.load_state("run-1"),
        Err(StoreError::Corrupt(_))
    ));
    assert!(matches!(
        store.load_state("missing"),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn the_library_validates_before_it_saves_and_after_it_loads() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::new(loops_root(tmp.path()));
    let d = simple();
    lib.save(&d, false).unwrap();
    assert!(lib.exists("test-loop"));
    assert_eq!(lib.load("test-loop").unwrap(), d);
    assert!(matches!(lib.save(&d, false), Err(LibraryError::Exists)));
    let mut d2 = d.clone();
    d2.name = "Renamed".into();
    lib.save(&d2, true).unwrap();
    assert_eq!(lib.load("test-loop").unwrap().name, "Renamed");

    let mut bad = d.clone();
    bad.id = "bad-one".into();
    bad.edges.clear();
    assert!(matches!(lib.save(&bad, false), Err(LibraryError::Invalid(i)) if !i.is_empty()));
    assert!(!lib.exists("bad-one"));

    // a file edited by hand into something invalid is refused on load and listed apart
    let path = tmp.path().join("loops/defs/hand-edited.json");
    let mut hand = d.clone();
    hand.id = "hand-edited".into();
    hand.edges.clear();
    std::fs::write(&path, hand.to_json()).unwrap();
    std::fs::write(tmp.path().join("loops/defs/liar.json"), d.to_json()).unwrap();
    assert!(matches!(
        lib.load("hand-edited"),
        Err(LibraryError::Invalid(_))
    ));
    assert!(
        lib.load("liar").is_err(),
        "a file whose loop id differs from its name"
    );
    let (ok, broken) = lib.list();
    assert_eq!(
        ok.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["test-loop"]
    );
    assert_eq!(broken, vec!["hand-edited".to_string(), "liar".to_string()]);
    lib.delete("test-loop").unwrap();
    assert!(!lib.exists("test-loop"));
}

#[test]
fn an_imported_example_can_be_saved_after_the_review() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::new(loops_root(tmp.path()));
    let review = review_import(include_str!("fixtures/docs-update.json"));
    assert!(review.can_save);
    lib.save(review.def.as_ref().unwrap(), false).unwrap();
    assert_eq!(lib.list().0.len(), 1);
}
