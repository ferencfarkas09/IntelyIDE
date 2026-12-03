use super::*;
use crate::testkit::*;

fn errs(d: &LoopDef) -> Vec<Issue> {
    validate(d).errors
}

fn has(d: &LoopDef, f: impl Fn(&Issue) -> bool) -> bool {
    errs(d).iter().any(f)
}

fn fork() -> LoopDef {
    // plan -> (a, b) -> merge(join all) -> review -> ship
    def(
        vec![
            agent("plan"),
            agent("a"),
            agent("b"),
            join("merge", JoinMode::All),
            gate("review"),
            deliver("ship", "plan"),
        ],
        vec![
            edge("e1", "plan", "a", EdgeKind::Success),
            edge("e2", "plan", "b", EdgeKind::Success),
            edge("e3", "a", "merge", EdgeKind::Success),
            edge("e4", "b", "merge", EdgeKind::Success),
            edge("e5", "merge", "review", EdgeKind::Success),
            edge("e6", "review", "ship", EdgeKind::Approved),
        ],
    )
}

#[test]
fn the_simple_and_the_forked_loop_are_valid() {
    assert_eq!(validate(&simple()), Report::default());
    assert_eq!(validate(&fork()), Report::default());
}

#[test]
fn schema_and_ids() {
    let mut d = simple();
    d.schema = 2;
    assert!(has(&d, |i| matches!(
        i,
        Issue::UnsupportedSchema { found: 2 }
    )));
    for bad in [
        "",
        "Upper",
        "has space",
        "under_score",
        &"a".repeat(33),
        "é",
    ] {
        let mut d = simple();
        d.id = bad.into();
        assert!(
            has(&d, |i| matches!(
                i,
                Issue::BadId {
                    kind: IdKind::Loop,
                    ..
                }
            )),
            "{bad:?}"
        );
        let mut d = simple();
        d.nodes[0].id = bad.into();
        assert!(
            has(&d, |i| matches!(
                i,
                Issue::BadId {
                    kind: IdKind::Node,
                    ..
                }
            )),
            "{bad:?}"
        );
        let mut d = simple();
        d.edges[0].id = bad.into();
        assert!(
            has(&d, |i| matches!(
                i,
                Issue::BadId {
                    kind: IdKind::Edge,
                    ..
                }
            )),
            "{bad:?}"
        );
    }
    for ok in ["a", "a-b", "0", &"a".repeat(32)] {
        assert!(valid_id(ok));
    }
}

#[test]
fn duplicate_ids() {
    let mut d = simple();
    d.nodes[1].id = "build".into();
    assert!(has(
        &d,
        |i| matches!(i, Issue::DuplicateId { kind: IdKind::Node, id } if id == "build")
    ));
    let mut d = simple();
    d.edges[1].id = "e1".into();
    assert!(has(&d, |i| matches!(
        i,
        Issue::DuplicateId {
            kind: IdKind::Edge,
            ..
        }
    )));
    let mut d = simple();
    d.inputs = vec![input("x"), input("x")];
    assert!(has(&d, |i| matches!(
        i,
        Issue::DuplicateId {
            kind: IdKind::Input,
            ..
        }
    )));
}

fn input(id: &str) -> InputDef {
    InputDef {
        id: id.into(),
        label: id.into(),
        required: true,
        default: None,
        max_chars: 100,
    }
}

#[test]
fn limits() {
    let mut d = simple();
    d.nodes = (0..65).map(|i| agent(&format!("n{i}"))).collect();
    assert!(has(
        &d,
        |i| matches!(i, Issue::TooMany { what, .. } if what == "steps")
    ));
    let mut d = simple();
    d.edges = (0..257)
        .map(|i| edge(&format!("x{i}"), "build", "review", EdgeKind::Always))
        .collect();
    assert!(has(
        &d,
        |i| matches!(i, Issue::TooMany { what, .. } if what == "edges")
    ));
    let mut d = simple();
    d.inputs = (0..17).map(|i| input(&format!("i{i}"))).collect();
    assert!(has(
        &d,
        |i| matches!(i, Issue::TooMany { what, .. } if what == "inputs")
    ));
}

#[test]
fn names_budgets_and_inputs() {
    let mut d = simple();
    d.name = "  ".into();
    assert!(has(
        &d,
        |i| matches!(i, Issue::Field { field, .. } if field == "name")
    ));
    let mut d = simple();
    d.budget.max_tokens = Some(0);
    d.budget.max_seconds = Some(0);
    assert_eq!(
        errs(&d)
            .iter()
            .filter(|i| matches!(i, Issue::Field { field, .. } if field.starts_with("budget")))
            .count(),
        2
    );
    let mut d = simple();
    let mut i = input("x");
    i.max_chars = 0;
    d.inputs = vec![i];
    assert!(has(
        &d,
        |i| matches!(i, Issue::Field { field, .. } if field == "inputs.x.maxChars")
    ));
    let mut d = simple();
    let mut i = input("x");
    i.default = Some("too long for the limit".repeat(10));
    d.inputs = vec![i];
    assert!(has(
        &d,
        |i| matches!(i, Issue::Field { field, .. } if field == "inputs.x.default")
    ));
}

#[test]
fn an_empty_loop_has_no_start() {
    assert!(has(&def(vec![], vec![]), |i| matches!(i, Issue::NoStart)));
}

#[test]
fn exactly_one_start() {
    let mut d = simple();
    d.nodes.push(agent("other"));
    d.edges
        .push(edge("e9", "other", "review", EdgeKind::Success));
    assert!(has(
        &d,
        |i| matches!(i, Issue::MultipleStarts { nodes } if nodes == &["build".to_string(), "other".to_string()])
    ));
    // every node has an incoming edge: no start
    let d = def(
        vec![agent("a"), agent("b")],
        vec![
            edge("e1", "a", "b", EdgeKind::Success),
            edge("e2", "b", "a", EdgeKind::Success),
        ],
    );
    assert!(has(&d, |i| matches!(i, Issue::NoStart)));
    assert!(has(&d, |i| matches!(i, Issue::CycleWithoutReturn { .. })));
}

#[test]
fn edges_need_real_endpoints_and_no_self_loops() {
    let mut d = simple();
    d.edges
        .push(edge("e9", "build", "ghost", EdgeKind::Failure));
    assert!(has(
        &d,
        |i| matches!(i, Issue::UnknownEndpoint { edge, node } if edge == "e9" && node == "ghost")
    ));
    let mut d = simple();
    d.edges
        .push(edge("e9", "ghost", "build", EdgeKind::Failure));
    assert!(has(&d, |i| matches!(i, Issue::UnknownEndpoint { .. })));
    let mut d = simple();
    d.edges
        .push(edge("e9", "build", "build", EdgeKind::Failure));
    assert!(has(
        &d,
        |i| matches!(i, Issue::SelfLoop { edge } if edge == "e9")
    ));
}

#[test]
fn which_edge_kinds_may_leave_which_step() {
    use EdgeKind::*;
    let kinds = [Success, Failure, Always, Approved, Rejected];
    let cases: [(&str, Vec<EdgeKind>); 3] = [
        ("build", vec![Success, Failure, Always]),
        ("review", vec![Approved, Rejected]),
        ("ship", vec![]),
    ];
    for (from, allowed) in cases {
        for k in kinds {
            let mut d = simple();
            d.edges.push(edge("x1", from, "review", k));
            let flagged = has(
                &d,
                |i| matches!(i, Issue::EdgeNotAllowed { edge, .. } if edge == "x1"),
            );
            assert_eq!(flagged, !allowed.contains(&k), "{from} {k:?}");
        }
    }
}

#[test]
fn an_outcome_that_fails_approves_or_rejects_has_one_edge() {
    let mut d = simple();
    d.nodes.push(agent("fix"));
    d.edges.push(edge("e8", "build", "fix", EdgeKind::Failure));
    d.edges
        .push(edge("e9", "build", "review", EdgeKind::Failure));
    assert!(has(
        &d,
        |i| matches!(i, Issue::DuplicateOutcomeEdge { node, kind: EdgeKind::Failure, edges } if node == "build" && edges.len() == 2)
    ));
    let mut d = simple();
    d.edges
        .push(edge("e9", "review", "ship", EdgeKind::Approved));
    assert!(has(&d, |i| matches!(
        i,
        Issue::DuplicateOutcomeEdge {
            kind: EdgeKind::Approved,
            ..
        }
    )));
}

#[test]
fn unreachable_nodes() {
    // the lone cycle has no start of its own and is not reached from the real start
    let mut d = simple();
    d.nodes.extend([agent("x"), agent("y")]);
    d.edges.push(edge("e8", "x", "y", EdgeKind::Success));
    d.edges.push(edge("e9", "y", "x", EdgeKind::Success));
    let e = errs(&d);
    assert!(e
        .iter()
        .any(|i| matches!(i, Issue::Unreachable { node } if node == "x")));
    assert!(e
        .iter()
        .any(|i| matches!(i, Issue::Unreachable { node } if node == "y")));
    assert!(e.iter().any(
        |i| matches!(i, Issue::CycleWithoutReturn { nodes } if nodes.contains(&"x".to_string()))
    ));
}

#[test]
fn every_cycle_needs_a_bounded_return_edge() {
    // forward cycle: a -> b -> a
    let d = def(
        vec![agent("s"), agent("a"), agent("b"), gate("g")],
        vec![
            edge("e0", "s", "a", EdgeKind::Success),
            edge("e1", "a", "b", EdgeKind::Success),
            edge("e2", "b", "a", EdgeKind::Failure),
            edge("e3", "b", "g", EdgeKind::Success),
        ],
    );
    assert!(has(
        &d,
        |i| matches!(i, Issue::CycleWithoutReturn { nodes } if nodes == &["a".to_string(), "b".to_string()])
    ));
    // the same loop with a return edge instead is fine
    let d = def(
        vec![agent("s"), agent("a"), agent("b"), gate("g")],
        vec![
            edge("e0", "s", "a", EdgeKind::Success),
            edge("e1", "a", "b", EdgeKind::Success),
            ret("e2", "b", "a", 3),
            edge("e3", "b", "g", EdgeKind::Success),
        ],
    );
    assert!(validate(&d).ok(), "{:?}", validate(&d));
}

#[test]
fn return_edges_are_bounded_from_one_to_five() {
    for (max, ok) in [(0u8, false), (1, true), (5, true), (6, false), (255, false)] {
        let d = review_loop(max);
        assert_eq!(validate(&d).ok(), ok, "{max}");
        assert_eq!(
            has(&d, |i| matches!(i, Issue::ReturnAttempts { .. })),
            !ok,
            "{max}"
        );
    }
    let mut d = review_loop(2);
    d.edges.last_mut().unwrap().max_attempts = None;
    assert!(has(&d, |i| matches!(
        i,
        Issue::ReturnAttempts { found: None, .. }
    )));
    let mut d = simple();
    d.edges[0].max_attempts = Some(2);
    assert!(has(&d, |i| matches!(i, Issue::AttemptsOnNonReturn { .. })));
}

/// build -> check(script) -> review(gate) -> ship; check returns to build, review returns to build
fn review_loop(max: u8) -> LoopDef {
    def(
        vec![
            agent("build"),
            script("check"),
            gate("review"),
            deliver("ship", "build"),
        ],
        vec![
            edge("e1", "build", "check", EdgeKind::Success),
            edge("e2", "check", "review", EdgeKind::Success),
            edge("e3", "review", "ship", EdgeKind::Approved),
            ret("e4", "check", "build", max),
        ],
    )
}

#[test]
fn a_return_edge_goes_back_to_an_earlier_step_or_itself() {
    let mut d = review_loop(2);
    d.edges.push(ret("e5", "review", "build", 2));
    d.edges.push(ret("e6", "build", "build", 2));
    assert!(validate(&d).ok(), "{:?}", validate(&d));
    // forward-pointing return is not a back-edge
    let mut d = review_loop(2);
    d.edges.push(ret("e5", "build", "review", 2));
    assert!(has(
        &d,
        |i| matches!(i, Issue::ReturnNotBackEdge { edge } if edge == "e5")
    ));
    // a sideways return to a step that does not lead to the source
    let mut d = fork();
    d.edges.push(ret("e7", "a", "b", 2));
    assert!(has(
        &d,
        |i| matches!(i, Issue::ReturnNotBackEdge { edge } if edge == "e7")
    ));
}

#[test]
fn at_most_one_return_edge_per_step() {
    let mut d = review_loop(2);
    d.edges.push(ret("e5", "check", "build", 1));
    assert!(has(&d, |i| matches!(
        i,
        Issue::DuplicateOutcomeEdge {
            kind: EdgeKind::Return,
            ..
        }
    )));
}

#[test]
fn a_return_edge_may_not_cross_a_parallel_branch_boundary() {
    // from inside branch a back to plan (outside the fan-out)
    let mut d = fork();
    d.edges.push(ret("r1", "a", "plan", 2));
    assert!(has(
        &d,
        |i| matches!(i, Issue::ReturnCrossesParallel { edge } if edge == "r1")
    ));
    // from after the join back to inside a branch
    let mut d = fork();
    d.edges.push(ret("r2", "review", "a", 2));
    assert!(has(
        &d,
        |i| matches!(i, Issue::ReturnCrossesParallel { edge } if edge == "r2")
    ));
    // from after the join back to before the fan-out is fine
    let mut d = fork();
    d.edges.push(ret("r3", "review", "plan", 2));
    assert!(validate(&d).ok(), "{:?}", validate(&d));
    // inside one branch, between two steps of that branch, is fine
    let mut d = fork();
    d.nodes.push(agent("a2"));
    d.edges.retain(|e| e.id != "e3");
    d.edges.push(edge("e3a", "a", "a2", EdgeKind::Success));
    d.edges.push(edge("e3b", "a2", "merge", EdgeKind::Success));
    d.edges.push(ret("r4", "a2", "a", 2));
    assert!(validate(&d).ok(), "{:?}", validate(&d));
}

#[test]
fn every_path_ends_at_a_gate_or_a_delivery() {
    let mut d = simple();
    d.nodes.push(agent("tail"));
    d.edges.push(edge("e9", "build", "tail", EdgeKind::Failure));
    assert!(has(
        &d,
        |i| matches!(i, Issue::DeadEnd { node } if node == "tail")
    ));
    // a gate is a valid end, and so is a delivery
    let d = def(
        vec![agent("a"), gate("g")],
        vec![edge("e1", "a", "g", EdgeKind::Success)],
    );
    assert!(validate(&d).ok());
    // an agent whose only edge is a return still has no way on
    let d = def(
        vec![agent("a"), agent("b")],
        vec![
            edge("e1", "a", "b", EdgeKind::Success),
            ret("e2", "b", "a", 1),
        ],
    );
    assert!(has(
        &d,
        |i| matches!(i, Issue::DeadEnd { node } if node == "b")
    ));
    // a single agent is a dead end
    assert!(has(&def(vec![agent("a")], vec![]), |i| matches!(
        i,
        Issue::DeadEnd { .. }
    )));
}

#[test]
fn a_human_gate_always_comes_before_a_delivery() {
    let d = def(
        vec![agent("a"), deliver("ship", "a")],
        vec![edge("e1", "a", "ship", EdgeKind::Success)],
    );
    assert!(has(
        &d,
        |i| matches!(i, Issue::DeliverNotAfterGate { node } if node == "ship")
    ));
    // one path through the gate and one around it
    let mut d = simple();
    d.edges.push(edge("e9", "build", "ship", EdgeKind::Failure));
    assert!(has(&d, |i| matches!(i, Issue::DeliverNotAfterGate { .. })));
    // a rejection must not lead to a delivery either
    let mut d = simple();
    d.edges
        .push(edge("e9", "review", "ship", EdgeKind::Rejected));
    assert!(has(&d, |i| matches!(i, Issue::DeliverNotAfterGate { .. })));
    // a delivery as the start
    let d = def(vec![deliver("ship", "ship")], vec![]);
    assert!(has(&d, |i| matches!(i, Issue::DeliverNotAfterGate { .. })));
    // a delivery after a gate that is itself behind another step is fine
    assert!(validate(&simple()).ok());
}

#[test]
fn a_delivery_has_no_outgoing_edges() {
    let mut d = simple();
    d.edges.push(edge("e9", "ship", "build", EdgeKind::Success));
    assert!(has(
        &d,
        |i| matches!(i, Issue::EdgeNotAllowed { from_type, .. } if from_type == "deliver")
    ));
}

#[test]
fn a_fan_out_must_come_together_in_a_join() {
    // branches end separately at gates: no join
    let d = def(
        vec![agent("p"), agent("a"), agent("b"), gate("ga"), gate("gb")],
        vec![
            edge("e1", "p", "a", EdgeKind::Success),
            edge("e2", "p", "b", EdgeKind::Success),
            edge("e3", "a", "ga", EdgeKind::Success),
            edge("e4", "b", "gb", EdgeKind::Success),
        ],
    );
    assert!(has(
        &d,
        |i| matches!(i, Issue::FanOutNotJoined { node } if node == "p")
    ));
    // branches meet in a plain step
    let d = def(
        vec![agent("p"), agent("a"), agent("b"), agent("m"), gate("g")],
        vec![
            edge("e1", "p", "a", EdgeKind::Success),
            edge("e2", "p", "b", EdgeKind::Success),
            edge("e3", "a", "m", EdgeKind::Success),
            edge("e4", "b", "m", EdgeKind::Success),
            edge("e5", "m", "g", EdgeKind::Success),
        ],
    );
    assert!(has(&d, |i| matches!(i, Issue::FanOutNotJoined { .. })));
    // success and always from one step also fan out
    let mut d = fork();
    d.edges[1].kind = EdgeKind::Always;
    assert!(validate(&d).ok());
    // a failure edge that escapes the region breaks the join
    let mut d = fork();
    d.nodes.push(gate("escape"));
    d.edges.push(edge("e9", "a", "escape", EdgeKind::Failure));
    assert!(has(&d, |i| matches!(i, Issue::FanOutNotJoined { .. })));
    // two success edges to the same step are not a fan-out
    let d = def(
        vec![agent("a"), gate("g")],
        vec![
            edge("e1", "a", "g", EdgeKind::Success),
            edge("e2", "a", "g", EdgeKind::Always),
        ],
    );
    assert!(validate(&d).ok());
}

#[test]
fn only_a_join_may_collect_parallel_branches() {
    // the branch steps both lead into a shared step before the join
    let d = def(
        vec![
            agent("p"),
            agent("a"),
            agent("b"),
            agent("shared"),
            join("m", JoinMode::All),
            gate("g"),
        ],
        vec![
            edge("e1", "p", "a", EdgeKind::Success),
            edge("e2", "p", "b", EdgeKind::Success),
            edge("e3", "a", "shared", EdgeKind::Success),
            edge("e4", "b", "shared", EdgeKind::Success),
            edge("e5", "shared", "m", EdgeKind::Success),
            edge("e6", "p", "m", EdgeKind::Always),
            edge("e7", "m", "g", EdgeKind::Success),
        ],
    );
    let e = errs(&d);
    assert!(
        e.iter()
            .any(|i| matches!(i, Issue::ImplicitJoin { node } if node == "shared")),
        "{e:?}"
    );
}

#[test]
fn joins_need_inputs_and_a_fan_out() {
    let d = def(
        vec![agent("a"), join("j", JoinMode::Any), gate("g")],
        vec![
            edge("e1", "a", "j", EdgeKind::Success),
            edge("e2", "j", "g", EdgeKind::Success),
        ],
    );
    let e = errs(&d);
    assert!(e
        .iter()
        .any(|i| matches!(i, Issue::JoinTooFewInputs { node } if node == "j")));
    assert!(e
        .iter()
        .any(|i| matches!(i, Issue::OrphanJoin { node } if node == "j")));
    // join any is as valid as join all
    let mut d = fork();
    d.nodes[3] = join("merge", JoinMode::Any);
    assert!(validate(&d).ok());
}

#[test]
fn nested_fan_outs_close_in_order() {
    // p -> (a, b); a -> (a1, a2) -> ja -> jb; b -> jb
    let d = def(
        vec![
            agent("p"),
            agent("a"),
            agent("b"),
            agent("a1"),
            agent("a2"),
            join("ja", JoinMode::All),
            join("jb", JoinMode::All),
            gate("g"),
        ],
        vec![
            edge("e1", "p", "a", EdgeKind::Success),
            edge("e2", "p", "b", EdgeKind::Success),
            edge("e3", "a", "a1", EdgeKind::Success),
            edge("e4", "a", "a2", EdgeKind::Success),
            edge("e5", "a1", "ja", EdgeKind::Success),
            edge("e6", "a2", "ja", EdgeKind::Success),
            edge("e7", "ja", "jb", EdgeKind::Success),
            edge("e8", "b", "jb", EdgeKind::Success),
            edge("e9", "jb", "g", EdgeKind::Success),
        ],
    );
    assert!(validate(&d).ok(), "{:?}", validate(&d));
}

#[test]
fn parallel_branches_that_write_the_same_paths_warn() {
    let mut d = fork();
    for (id, p) in [("a", "src/lib"), ("b", "src/lib/mod.rs")] {
        if let NodeSpec::Agent(a) = &mut d.nodes.iter_mut().find(|n| n.id == id).unwrap().spec {
            a.writes = vec![p.into()];
        }
    }
    let r = validate(&d);
    assert!(r.ok());
    assert!(
        r.warnings
            .iter()
            .any(|i| matches!(i, Issue::ParallelWriteOverlap { a, b, .. } if a == "a" && b == "b")),
        "{:?}",
        r.warnings
    );
    // disjoint paths: no warning
    if let NodeSpec::Agent(a) = &mut d.nodes.iter_mut().find(|n| n.id == "b").unwrap().spec {
        a.writes = vec!["docs".into()];
    }
    assert!(validate(&d).warnings.is_empty());
    // the same path in a sequence (not parallel) does not warn
    let mut d = review_loop(2);
    if let NodeSpec::Agent(a) = &mut d.nodes[0].spec {
        a.writes = vec!["src".into()];
    }
    assert!(validate(&d).warnings.is_empty());
}

#[test]
fn path_overlap_rules() {
    assert!(paths_overlap("src", "src/a.rs"));
    assert!(paths_overlap("src/a.rs", "src"));
    assert!(paths_overlap("./src/", "src"));
    assert!(paths_overlap(".", "anything"));
    assert!(!paths_overlap("src", "srcs"));
    assert!(!paths_overlap("a/b", "a/c"));
    for bad in ["", "/etc", "../x", "a/../b", "a\\b", "~/x", "C:/x", "a\0b"] {
        assert!(!valid_rel_path(bad), "{bad:?}");
    }
    assert!(valid_rel_path("src/a.rs") && valid_rel_path("."));
    let mut d = fork();
    if let NodeSpec::Agent(a) = &mut d.nodes[1].spec {
        a.writes = vec!["../outside".into()];
    }
    assert!(has(&d, |i| matches!(i, Issue::BadPath { .. })));
}

#[test]
fn variables_are_only_inputs_and_upstream_steps() {
    let set_prompt = |d: &mut LoopDef, node: &str, p: &str| {
        if let NodeSpec::Agent(a) = &mut d.nodes.iter_mut().find(|n| n.id == node).unwrap().spec {
            a.prompt = p.into();
        }
    };
    let mut d = simple();
    d.inputs = vec![input("ticket")];
    set_prompt(&mut d, "build", "Fix {{inputs.ticket}}");
    let r = validate(&d);
    assert!(r.ok() && r.warnings.is_empty(), "{r:?}");
    set_prompt(&mut d, "build", "Fix {{inputs.nope}}");
    assert!(has(
        &d,
        |i| matches!(i, Issue::UnknownInput { name, .. } if name == "nope")
    ));
    assert!(validate(&d)
        .warnings
        .iter()
        .any(|i| matches!(i, Issue::UnusedInput { input } if input == "ticket")));
    set_prompt(&mut d, "build", "Fix {{ 1 + 1 }}");
    assert!(has(&d, |i| matches!(i, Issue::BadPlaceholder { .. })));
    set_prompt(&mut d, "build", "Fix {{steps.build.summary}}");
    assert!(
        has(&d, |i| matches!(i, Issue::StepNotUpstream { .. })),
        "a step may not read its own summary"
    );
    set_prompt(&mut d, "build", "Fix {{steps.ghost.summary}}");
    assert!(has(&d, |i| matches!(i, Issue::UnknownStep { .. })));
    set_prompt(&mut d, "build", "Fix {{steps.review.summary}}");
    assert!(
        has(&d, |i| matches!(i, Issue::UnknownStep { .. })),
        "a gate has no summary"
    );
    // an upstream step is fine
    let mut d = review_loop(2);
    d.nodes.insert(1, agent("later"));
    d.edges = vec![
        edge("e1", "build", "later", EdgeKind::Success),
        edge("e1b", "later", "check", EdgeKind::Success),
        edge("e2", "check", "review", EdgeKind::Success),
        edge("e3", "review", "ship", EdgeKind::Approved),
        ret("e4", "check", "build", 2),
    ];
    set_prompt(&mut d, "later", "Use {{steps.build.summary}}");
    assert!(validate(&d).ok(), "{:?}", validate(&d));
    set_prompt(&mut d, "build", "Use {{steps.later.summary}}");
    assert!(has(
        &d,
        |i| matches!(i, Issue::StepNotUpstream { step, .. } if step == "later")
    ));
}

#[test]
fn a_delivery_names_an_upstream_step() {
    let mut d = simple();
    if let NodeSpec::Deliver(x) = &mut d.nodes[2].spec {
        x.from = "ghost".into();
    }
    assert!(has(&d, |i| matches!(i, Issue::UnknownStep { .. })));
    if let NodeSpec::Deliver(x) = &mut d.nodes[2].spec {
        x.from = "review".into();
    }
    assert!(has(&d, |i| matches!(i, Issue::UnknownStep { .. })));
}

#[test]
fn scripts_get_variables_only_through_the_environment() {
    let mut d = simple();
    d.inputs = vec![input("x")];
    d.nodes[0] = script_with("build", |s| {
        s.env = vec![EnvBinding {
            name: "TICKET".into(),
            value: "id={{inputs.x}}".into(),
        }]
    });
    assert!(validate(&d).ok(), "{:?}", validate(&d));
    for field in ["argv", "stdin"] {
        let mut d = simple();
        d.nodes[0] = script_with("build", |s| {
            if field == "argv" {
                s.argv.push("{{inputs.x}}".into());
            } else {
                s.stdin = Some("{{inputs.x}}".into());
            }
        });
        assert!(
            has(
                &d,
                |i| matches!(i, Issue::PlaceholderNotAllowed { field: f, .. } if f == field)
            ),
            "{field}"
        );
    }
    let mut d = simple();
    d.nodes[1] = gate_with_message("see {{inputs.x}}");
    assert!(has(
        &d,
        |i| matches!(i, Issue::PlaceholderNotAllowed { field, .. } if field == "message")
    ));
}

fn gate_with_message(m: &str) -> Node {
    let mut g = gate("review");
    if let NodeSpec::HumanGate(x) = &mut g.spec {
        x.message = m.into();
    }
    g
}

#[test]
fn environment_names() {
    for bad in [
        "path",
        "PATH",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "GIT_DIR",
        "NODE_OPTIONS",
        "LOOP_RETURN_FEEDBACK",
        "BASH_ENV",
        "1A",
        "",
        "A-B",
        "HOME",
        "PYTHONPATH",
        "SSH_AUTH_SOCK",
        &"A".repeat(65),
    ] {
        assert!(!valid_env_name(bad), "{bad}");
    }
    for ok in ["TICKET", "A", "MY_VAR_2", "TARGET_BRANCH"] {
        assert!(valid_env_name(ok), "{ok}");
    }
    let mut d = simple();
    d.nodes[0] = script_with("build", |s| {
        s.env = vec![
            EnvBinding {
                name: "A".into(),
                value: "1".into(),
            },
            EnvBinding {
                name: "A".into(),
                value: "2".into(),
            },
        ]
    });
    assert!(
        has(&d, |i| matches!(i, Issue::BadEnvName { .. })),
        "duplicates"
    );
}

#[test]
fn scripts_never_run_git_or_publishers() {
    for prog in [
        "git",
        "/usr/bin/git",
        "GIT",
        "gh",
        "hub",
        "git-lfs",
        "C:\\tools\\git",
    ] {
        let mut d = simple();
        d.nodes[0] = script_with("build", |s| s.argv = vec![prog.into(), "push".into()]);
        assert!(
            has(&d, |i| matches!(i, Issue::ScriptProgramForbidden { .. })),
            "{prog}"
        );
    }
    let mut d = simple();
    d.nodes[0] = script_with("build", |s| s.argv = vec!["cargo".into(), "git".into()]);
    assert!(
        validate(&d).ok(),
        "an argument named git is not the program"
    );
}

#[test]
fn shell_with_inline_program_warns_and_empty_argv_is_refused() {
    let mut d = simple();
    d.nodes[0] = script_with("build", |s| {
        s.argv = vec!["bash".into(), "-c".into(), "make".into()]
    });
    let r = validate(&d);
    assert!(
        r.ok()
            && r.warnings
                .iter()
                .any(|i| matches!(i, Issue::ShellInline { .. }))
    );
    let mut d = simple();
    d.nodes[0] = script_with("build", |s| s.argv = vec![]);
    assert!(has(
        &d,
        |i| matches!(i, Issue::Field { field, .. } if field == "argv")
    ));
    let mut d = simple();
    d.nodes[0] = script_with("build", |s| s.timeout_secs = 0);
    assert!(has(
        &d,
        |i| matches!(i, Issue::Field { field, .. } if field == "timeoutSecs")
    ));
}

#[test]
fn agent_fields() {
    type Change = Box<dyn Fn(&mut AgentSpec)>;
    let bad: [(&str, Change); 9] = [
        ("prompt", Box::new(|a| a.prompt = " ".into())),
        ("prompt", Box::new(|a| a.prompt = "x".repeat(20_001))),
        ("role", Box::new(|a| a.role = "bad/role".into())),
        ("provider", Box::new(|a| a.provider = "Claude".into())),
        ("model", Box::new(|a| a.model = "-rm -rf".into())),
        (
            "place.id",
            Box::new(|a| a.place = Place::Server { id: "../x".into() }),
        ),
        ("timeoutSecs", Box::new(|a| a.timeout_secs = 0)),
        ("tokenBudget", Box::new(|a| a.token_budget = 0)),
        ("timeoutSecs", Box::new(|a| a.timeout_secs = 86_401)),
    ];
    for (f, change) in bad {
        let mut d = simple();
        d.nodes[0] = agent_with("build", change);
        assert!(
            has(
                &d,
                |i| matches!(i, Issue::Field { field, node: Some(n), .. } if field == f && n == "build")
            ),
            "{f}"
        );
    }
    let mut d = simple();
    d.nodes[0] = agent_with("build", |a| {
        a.place = Place::Server {
            id: "build-box".into(),
        }
    });
    assert!(validate(&d).ok());
    d.nodes[0] = agent_with("build", |a| a.place = Place::Sandbox);
    assert!(validate(&d).ok());
}

#[test]
fn a_node_may_only_narrow_the_loop_and_bypass_is_never_allowed() {
    let modes = [
        ApprovalMode::ReadOnly,
        ApprovalMode::Ask,
        ApprovalMode::Edit,
        ApprovalMode::Automatic,
    ];
    for l in modes {
        for n in modes {
            let mut d = simple();
            d.approval = l;
            d.nodes[0] = agent_with("build", |a| a.approval = Some(n));
            assert_eq!(
                has(&d, |i| matches!(i, Issue::ApprovalWidens { .. })),
                !n.narrows(l),
                "{l:?} {n:?}"
            );
        }
    }
    let mut d = simple();
    d.approval = ApprovalMode::Bypass;
    assert!(has(&d, |i| matches!(
        i,
        Issue::BypassNotAllowed { node: None }
    )));
    let mut d = simple();
    d.nodes[0] = agent_with("build", |a| a.approval = Some(ApprovalMode::Bypass));
    assert!(has(
        &d,
        |i| matches!(i, Issue::BypassNotAllowed { node: Some(n) } if n == "build")
    ));
}

#[test]
fn gate_and_deliver_texts() {
    let mut d = simple();
    d.nodes[1] = gate_with_message(" ");
    assert!(has(
        &d,
        |i| matches!(i, Issue::Field { field, .. } if field == "message")
    ));
    let mut d = simple();
    if let NodeSpec::Deliver(x) = &mut d.nodes[2].spec {
        x.title = "".into();
    }
    assert!(has(
        &d,
        |i| matches!(i, Issue::Field { field, .. } if field == "title")
    ));
}

#[test]
fn issues_point_at_nodes_and_edges() {
    let mut d = simple();
    d.edges
        .push(edge("e9", "build", "ghost", EdgeKind::Failure));
    let i = errs(&d)
        .into_iter()
        .find(|i| matches!(i, Issue::UnknownEndpoint { .. }))
        .unwrap();
    assert_eq!(i.edge_ids(), vec!["e9".to_string()]);
    assert_eq!(i.node_ids(), vec!["ghost".to_string()]);
    assert_eq!(i.severity(), Severity::Error);
    assert!(i.to_string().contains("ghost"));
    let json = serde_json::to_value(&i).unwrap();
    assert_eq!(json["code"], "unknownEndpoint");
    assert_eq!(
        Issue::ShellInline { node: "x".into() }.severity(),
        Severity::Warning
    );
}

#[test]
fn layout_never_matters_to_validation() {
    let mut d = fork();
    let base = validate(&d);
    for (i, n) in d.nodes.iter_mut().enumerate() {
        n.layout = Layout {
            x: -1e9 * i as f64,
            y: 12345.5,
        };
    }
    assert_eq!(validate(&d), base);
}

#[test]
fn validation_is_deterministic_and_total_on_garbage() {
    // none of these may panic
    let mut d = fork();
    d.edges.push(edge("zz", "nope", "nope2", EdgeKind::Return));
    d.edges.push(edge("zy", "a", "a", EdgeKind::Always));
    d.nodes.push(join("lonely", JoinMode::All));
    let a = validate(&d);
    let b = validate(&d);
    assert_eq!(a, b);
    assert!(!a.ok());
}
