//! The three example loops: they are valid, they summarise sensibly, and each one runs end to end against fakes.

use std::collections::BTreeMap;

use intely_loops::testkit::*;
use intely_loops::ui_gate::mint_gesture_token;
use intely_loops::*;

/// Both phases of a delivery, the way the IDE does them: authorise with the person's gesture, act, record the result.
fn complete(
    e: &mut Engine,
    store: &mut dyn Store,
    clock: &dyn Clock,
    token: GestureToken,
    outcome: DeliverOutcome,
) -> Result<(), EngineError> {
    let permit = e.authorize_deliver(store, clock, token)?;
    e.complete_deliver(store, clock, permit, outcome)
}

const FIXTURES: [(&str, &str); 3] = [
    (
        "build-and-review",
        include_str!("fixtures/build-and-review.json"),
    ),
    (
        "bugfix-with-repro",
        include_str!("fixtures/bugfix-with-repro.json"),
    ),
    ("docs-update", include_str!("fixtures/docs-update.json")),
];

fn load(json: &str) -> LoopDef {
    serde_json::from_str(json).expect("fixture parses")
}

#[test]
fn every_example_is_valid_without_warnings_and_round_trips() {
    for (name, json) in FIXTURES {
        let d = load(json);
        assert_eq!(d.id, name);
        let r = validate(&d);
        assert_eq!(r, Report::default(), "{name}");
        let again: LoopDef = serde_json::from_str(&d.to_json()).unwrap();
        assert_eq!(again, d, "{name}");
        let review = review_import(json);
        assert!(review.can_save && review.parse_error.is_none(), "{name}");
        let s = review.summary.unwrap();
        assert!(
            s.delivers == 1 && s.gates >= 1 && s.max_returns >= 3,
            "{name}: {s:?}"
        );
        assert!(s.stages.len() >= 5, "{name}");
        assert!(s
            .flags
            .iter()
            .any(|f| matches!(f, ReviewFlag::RunsScripts { .. })));
        assert!(
            d.budget.max_tokens.is_some() && d.budget.max_seconds.is_some(),
            "{name} sets a budget"
        );
    }
}

#[test]
fn the_docs_example_runs_its_two_writers_in_parallel_stages() {
    let s = derive_stages(&load(FIXTURES[2].1)).unwrap();
    assert_eq!(s[1].nodes, vec!["write-docs", "write-changelog"]);
    assert_eq!(s[2].nodes, vec!["merge"]);
}

#[test]
fn layout_is_apart_from_meaning() {
    for (name, json) in FIXTURES {
        let mut d = load(json);
        let base = validate(&d);
        let stages = derive_stages(&d);
        for n in &mut d.nodes {
            n.layout = Layout { x: 7.5, y: -3.0 };
        }
        assert_eq!(validate(&d), base, "{name}");
        assert_eq!(derive_stages(&d), stages, "{name}");
        // and the meaning does not appear in the layout object
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        for n in v["nodes"].as_array().unwrap() {
            assert_eq!(n["layout"].as_object().unwrap().len(), 2);
        }
    }
}

fn inputs_for(d: &LoopDef) -> BTreeMap<String, String> {
    d.inputs
        .iter()
        .map(|i| (i.id.clone(), format!("a value for {}", i.id)))
        .collect()
}

#[test]
fn every_example_runs_to_a_delivery() {
    for (name, json) in FIXTURES {
        let d = load(json);
        let mut store = MemStore::default();
        let clock = FakeClock::default();
        let (mut agents, mut scripts, mut gates) = (
            FakeAgents::default(),
            FakeScripts::default(),
            FakeGates::default(),
        );
        // the bugfix repro must fail first; every other script passes
        if name == "bugfix-with-repro" {
            scripts.push("run-repro", FakeScripts::exit(101, "test repro ... FAILED"));
        }
        let gate_ids: Vec<String> = d
            .nodes
            .iter()
            .filter(|n| matches!(n.spec, NodeSpec::HumanGate(_)))
            .map(|n| n.id.clone())
            .collect();
        let mut e = Engine::start(
            &mut store,
            &clock,
            d.clone(),
            StartParams {
                run_id: "run".into(),
                inputs: inputs_for(&d),
                user_mode: ApprovalMode::Edit,
                extra_budget: RunBudget::default(),
            },
        )
        .unwrap();
        let mut asked = 0;
        let req = loop {
            let t = {
                let mut p = Ports {
                    store: &mut store,
                    clock: &clock,
                    agents: &mut agents,
                    scripts: &mut scripts,
                    gates: &mut gates,
                };
                e.drive(&mut p).unwrap()
            };
            match t {
                Tick::Waiting { node } => {
                    asked += 1;
                    assert!(asked < 10, "{name}: stuck at {node}");
                    gates.push(&node, GateAnswer::Approved { note: None });
                }
                Tick::AwaitingDeliver(r) => break r,
                other => panic!("{name}: {other:?}"),
            }
        };
        assert!(gate_ids.contains(&"signoff".to_string()));
        assert_eq!(req.node_id, "ship", "{name}");
        // no agent ever got a wider mode than the user's
        assert!(
            agents
                .requests
                .iter()
                .all(|r| r.mode.narrows(ApprovalMode::Edit)),
            "{name}"
        );
        let t = mint_gesture_token(&req, &clock);
        complete(
            &mut e,
            &mut store,
            &clock,
            t,
            DeliverOutcome::Delivered {
                reference: "ok".into(),
            },
        )
        .unwrap();
        assert_eq!(e.state().status, RunStatus::Done, "{name}");
    }
}

#[test]
fn build_and_review_loops_back_when_the_tests_fail() {
    let d = load(FIXTURES[0].1);
    let mut store = MemStore::default();
    let clock = FakeClock::default();
    let (mut agents, mut scripts, mut gates) = (
        FakeAgents::default(),
        FakeScripts::default(),
        FakeGates::default(),
    );
    scripts.push(
        "tests",
        FakeScripts::exit(101, "assertion failed: left == right"),
    );
    scripts.push("tests", FakeScripts::exit(0, "ok"));
    let mut e = Engine::start(
        &mut store,
        &clock,
        d.clone(),
        StartParams {
            run_id: "run".into(),
            inputs: inputs_for(&d),
            user_mode: ApprovalMode::Edit,
            extra_budget: RunBudget::default(),
        },
    )
    .unwrap();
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
            node: "signoff".into()
        }
    );
    assert_eq!(
        agents
            .requests
            .iter()
            .filter(|r| r.node_id == "build")
            .count(),
        2
    );
    assert!(agents.requests[1]
        .prompt
        .contains("assertion failed: left == right"));
    // the reviewer agent is read-only whatever the loop allows
    assert!(agents
        .requests
        .iter()
        .filter(|r| r.node_id == "review")
        .all(|r| r.mode == ApprovalMode::ReadOnly));
}

#[test]
fn unknown_fields_and_other_schemas_are_refused_on_import() {
    let mut v: serde_json::Value = serde_json::from_str(FIXTURES[0].1).unwrap();
    v["nodes"][0]["spec"]["surprise"] = true.into();
    let r = review_import(&v.to_string());
    assert!(r.parse_error.is_some() && !r.can_save && r.def.is_none());

    let mut v: serde_json::Value = serde_json::from_str(FIXTURES[0].1).unwrap();
    v["schema"] = 2.into();
    let r = review_import(&v.to_string());
    assert!(
        !r.can_save
            && r.report
                .errors
                .iter()
                .any(|i| matches!(i, Issue::UnsupportedSchema { found: 2 }))
    );
    assert!(
        r.summary.is_some(),
        "a loop with errors still shows what it holds"
    );

    let mut v: serde_json::Value = serde_json::from_str(FIXTURES[0].1).unwrap();
    v["nodes"][0]["spec"]["type"] = "shell".into();
    assert!(review_import(&v.to_string()).parse_error.is_some());
    assert!(review_import("not json").parse_error.is_some());
    assert!(review_import("{}").parse_error.is_some());
    assert!(review_import(&"x".repeat(MAX_IMPORT_BYTES_PLUS_ONE))
        .parse_error
        .unwrap()
        .contains("larger"));
}

const MAX_IMPORT_BYTES_PLUS_ONE: usize = 512 * 1024 + 1;

#[test]
fn the_review_flags_what_a_person_should_look_at() {
    let mut d = load(FIXTURES[0].1);
    d.approval = ApprovalMode::Automatic;
    d.nodes[0] = agent_with("build", |a| {
        a.place = Place::Server {
            id: "build-box".into(),
        }
    });
    d.nodes[1] = script_with("tests", |s| {
        s.argv = vec!["bash".into(), "-c".into(), "make".into()]
    });
    let review = review_import(&d.to_json());
    assert!(!review.can_save, "an inline shell cannot be saved");
    let s = review.summary.unwrap();
    assert!(s.flags.iter().any(|f| matches!(f, ReviewFlag::UsesServer { id, nodes } if id == "build-box" && nodes == &["build"])));
    assert!(s.flags.iter().any(|f| matches!(f, ReviewFlag::AutomaticApproval { nodes } if nodes.contains(&"build".to_string()) && !nodes.contains(&"review".to_string()))));
    assert!(s
        .flags
        .iter()
        .any(|f| matches!(f, ReviewFlag::ShellInline { .. })));
    assert_eq!(
        s.agents
            .iter()
            .find(|a| a.node == "review")
            .unwrap()
            .approval,
        ApprovalMode::ReadOnly
    );
}
