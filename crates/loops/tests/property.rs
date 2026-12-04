//! Randomised loops: whatever validates must also terminate under any sequence of answers, and the engine must keep its
//! promises (bounded returns, narrowing modes, saved state equal to held state) on every step.

use std::collections::BTreeMap;

use intely_loops::testkit::*;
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

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn random_loop(r: &mut Rng) -> LoopDef {
    let n = 3 + r.below(6) as usize;
    let mut nodes = Vec::new();
    for i in 0..n {
        let id = format!("s{i}");
        nodes.push(match r.below(5) {
            0 | 1 => agent(&id),
            2 => script(&id),
            3 => join(
                &id,
                if r.below(2) == 0 {
                    JoinMode::All
                } else {
                    JoinMode::Any
                },
            ),
            _ => gate(&id),
        });
    }
    nodes.push(gate("final-gate"));
    nodes.push(deliver("ship", "s0"));
    let mut edges = Vec::new();
    let mut k = 0;
    let mut add = |from: &str, to: &str, kind: EdgeKind, edges: &mut Vec<Edge>| {
        k += 1;
        let mut e = edge(&format!("e{k}"), from, to, kind);
        if kind == EdgeKind::Return {
            e.max_attempts = Some(1 + (k % 5) as u8);
        }
        edges.push(e);
    };
    #[allow(clippy::needless_range_loop)]
    for i in 0..n {
        let from = format!("s{i}");
        let is_gate = matches!(nodes[i].spec, NodeSpec::HumanGate(_));
        let next = if i + 1 < n {
            format!("s{}", i + 1)
        } else {
            "final-gate".to_string()
        };
        let (ok_kind, bad_kind) = if is_gate {
            (EdgeKind::Approved, EdgeKind::Rejected)
        } else {
            (EdgeKind::Success, EdgeKind::Failure)
        };
        add(&from, &next, ok_kind, &mut edges);
        if r.below(3) == 0 && i + 2 < n {
            add(&from, &format!("s{}", i + 2), ok_kind, &mut edges); // maybe a fan-out
        }
        if r.below(3) == 0 {
            let to = format!("s{}", r.below((i + 1) as u64));
            add(&from, &to, EdgeKind::Return, &mut edges);
        } else if r.below(4) == 0 {
            add(&from, "final-gate", bad_kind, &mut edges);
        }
    }
    add("final-gate", "ship", EdgeKind::Approved, &mut edges);
    def(nodes, edges)
}

#[test]
fn whatever_validates_terminates_and_keeps_the_engines_promises() {
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let (mut valid, mut finished_done, mut failed, mut delivered) = (0, 0, 0, 0);
    for round in 0..6000 {
        let d = random_loop(&mut rng);
        let rep = validate(&d);
        assert_eq!(rep, validate(&d), "validation is deterministic");
        if !rep.ok() {
            continue;
        }
        valid += 1;
        let mut store = MemStore::default();
        let clock = FakeClock::default();
        let (mut agents, mut scripts, mut gates) = (
            FakeAgents::default(),
            FakeScripts::default(),
            FakeGates::default(),
        );
        let mut e = Engine::start(
            &mut store,
            &clock,
            d.clone(),
            StartParams {
                run_id: "r".into(),
                inputs: BTreeMap::new(),
                user_mode: ApprovalMode::Ask,
                extra_budget: RunBudget::default(),
            },
        )
        .unwrap();
        let mut ticks = 0;
        loop {
            ticks += 1;
            assert!(
                ticks < 5000,
                "round {round}: no end in sight for {}",
                d.to_json()
            );
            // random answers for whatever is asked next
            for n in &d.nodes {
                match n.spec {
                    NodeSpec::Agent(_) if rng.below(3) == 0 => {
                        agents.push(&n.id, FakeAgents::fail("bad", 1))
                    }
                    NodeSpec::Agent(_) => agents.push(&n.id, FakeAgents::ok("good", 1)),
                    NodeSpec::Script(_) => scripts.push(
                        &n.id,
                        FakeScripts::exit(if rng.below(3) == 0 { 1 } else { 0 }, "out"),
                    ),
                    NodeSpec::HumanGate(_) => gates.push(
                        &n.id,
                        if rng.below(3) == 0 {
                            GateAnswer::Rejected {
                                note: Some("no".into()),
                            }
                        } else {
                            GateAnswer::Approved { note: None }
                        },
                    ),
                    _ => {}
                }
            }
            let t = {
                let mut p = Ports {
                    store: &mut store,
                    clock: &clock,
                    agents: &mut agents,
                    scripts: &mut scripts,
                    gates: &mut gates,
                };
                e.tick(&mut p).unwrap()
            };
            // the saved state is the held state
            assert_eq!(store.load_state("r").unwrap(), *e.state());
            // returns never exceed their bound
            for ed in d.edges.iter().filter(|x| x.kind == EdgeKind::Return) {
                assert!(
                    e.state().returns.get(&ed.id).copied().unwrap_or(0) <= ed.max_attempts.unwrap()
                );
            }
            match t {
                Tick::AwaitingDeliver(req) => {
                    delivered += 1;
                    let token = ui_gate::mint_gesture_token(&req, &clock);
                    complete(
                        &mut e,
                        &mut store,
                        &clock,
                        token,
                        DeliverOutcome::Delivered {
                            reference: "x".into(),
                        },
                    )
                    .unwrap();
                }
                Tick::Finished(RunStatus::Done) => {
                    finished_done += 1;
                    break;
                }
                Tick::Finished(_) => {
                    failed += 1;
                    break;
                }
                Tick::Idle => panic!("a running loop is idle"),
                _ => {}
            }
        }
        // no agent was ever asked to work in a wider mode than the user's
        assert!(agents
            .requests
            .iter()
            .all(|q| q.mode.narrows(ApprovalMode::Ask)));
        // a delivery only ever followed an approval
        if e.state().nodes["ship"].status == NodeStatus::Succeeded {
            assert_eq!(
                e.state().nodes["final-gate"].last_outcome,
                Some(Outcome::Approved)
            );
        }
    }
    assert!(
        valid > 200,
        "the generator should produce valid loops (got {valid})"
    );
    assert!(
        finished_done > 20 && failed > 20 && delivered > 20,
        "done {finished_done}, failed {failed}, delivered {delivered}"
    );
}

#[test]
fn validation_never_panics_on_scrambled_loops() {
    let mut rng = Rng(42);
    for _ in 0..3000 {
        let mut d = random_loop(&mut rng);
        // scramble: wrong endpoints, duplicate ids, odd kinds
        for _ in 0..rng.below(4) {
            let i = rng.below(d.edges.len() as u64) as usize;
            match rng.below(4) {
                0 => d.edges[i].to = format!("s{}", rng.below(12)),
                1 => d.edges[i].from = format!("s{}", rng.below(12)),
                2 => d.edges[i].id = "dup".into(),
                _ => {
                    d.edges[i].kind = [
                        EdgeKind::Success,
                        EdgeKind::Failure,
                        EdgeKind::Always,
                        EdgeKind::Approved,
                        EdgeKind::Rejected,
                        EdgeKind::Return,
                    ][rng.below(6) as usize]
                }
            }
        }
        if rng.below(5) == 0 {
            let n = d.nodes.len();
            d.nodes[rng.below(n as u64) as usize].id = "s0".into();
        }
        let r = validate(&d);
        let _ = stages_or_none(&d);
        let _ = review_import(&d.to_json());
        for i in r.errors.iter().chain(&r.warnings) {
            let _ = (i.to_string(), i.node_ids(), i.edge_ids());
        }
    }
}

fn stages_or_none(d: &LoopDef) -> Option<Vec<Stage>> {
    derive_stages(d)
}
