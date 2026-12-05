//! Builders and fakes for tests (the crate's own and the IDE's). Not used by production code.

use std::collections::{BTreeMap, VecDeque};

use crate::approval::ApprovalMode;
use crate::engine::{
    AgentOutcome, AgentRequest, AgentRunner, Clock, GateAnswer, GateRequest, GateWaiter,
    RunnerError, ScriptConfirm, ScriptOutcome, ScriptRequest, ScriptRunner,
};
use crate::model::*;

pub fn agent(id: &str) -> Node {
    Node {
        id: id.into(),
        title: id.into(),
        layout: Layout::default(),
        spec: NodeSpec::Agent(AgentSpec {
            prompt: format!("do {id}"),
            role: "coder".into(),
            provider: "claude".into(),
            model: "claude-sonnet-5-5".into(),
            place: Place::Local,
            approval: None,
            timeout_secs: 600,
            token_budget: 100_000,
            writes: vec![],
        }),
    }
}

pub fn agent_with(id: &str, f: impl FnOnce(&mut AgentSpec)) -> Node {
    let mut n = agent(id);
    if let NodeSpec::Agent(a) = &mut n.spec {
        f(a);
    }
    n
}

pub fn script(id: &str) -> Node {
    Node {
        id: id.into(),
        title: id.into(),
        layout: Layout::default(),
        spec: NodeSpec::Script(ScriptSpec {
            argv: vec!["cargo".into(), "test".into()],
            stdin: None,
            env: vec![],
            timeout_secs: 600,
            writes: vec![],
        }),
    }
}

pub fn script_with(id: &str, f: impl FnOnce(&mut ScriptSpec)) -> Node {
    let mut n = script(id);
    if let NodeSpec::Script(s) = &mut n.spec {
        f(s);
    }
    n
}

pub fn gate(id: &str) -> Node {
    Node {
        id: id.into(),
        title: id.into(),
        layout: Layout::default(),
        spec: NodeSpec::HumanGate(GateSpec {
            message: "Look at the result".into(),
        }),
    }
}

pub fn join(id: &str, mode: JoinMode) -> Node {
    Node {
        id: id.into(),
        title: id.into(),
        layout: Layout::default(),
        spec: NodeSpec::Join(JoinSpec { mode }),
    }
}

pub fn deliver(id: &str, from: &str) -> Node {
    Node {
        id: id.into(),
        title: id.into(),
        layout: Layout::default(),
        spec: NodeSpec::Deliver(DeliverSpec {
            title: "Deliver".into(),
            from: from.into(),
        }),
    }
}

pub fn edge(id: &str, from: &str, to: &str, kind: EdgeKind) -> Edge {
    Edge {
        id: id.into(),
        from: from.into(),
        to: to.into(),
        kind,
        max_attempts: None,
    }
}

pub fn ret(id: &str, from: &str, to: &str, max: u8) -> Edge {
    Edge {
        id: id.into(),
        from: from.into(),
        to: to.into(),
        kind: EdgeKind::Return,
        max_attempts: Some(max),
    }
}

pub fn def(nodes: Vec<Node>, edges: Vec<Edge>) -> LoopDef {
    LoopDef {
        schema: SCHEMA,
        id: "test-loop".into(),
        name: "Test loop".into(),
        description: String::new(),
        inputs: vec![],
        approval: ApprovalMode::Automatic,
        budget: crate::model::default_loop_budget(),
        nodes,
        edges,
    }
}

/// build -> gate -> deliver
pub fn simple() -> LoopDef {
    def(
        vec![agent("build"), gate("review"), deliver("ship", "build")],
        vec![
            edge("e1", "build", "review", EdgeKind::Success),
            edge("e2", "review", "ship", EdgeKind::Approved),
        ],
    )
}

/// A clock the test moves by hand.
#[derive(Debug, Default)]
pub struct FakeClock(pub std::cell::Cell<u64>);

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

/// Answers agents from a queue per node (the last answer repeats), and records every request.
#[derive(Default)]
pub struct FakeAgents {
    pub answers: BTreeMap<String, VecDeque<Result<AgentOutcome, RunnerError>>>,
    pub requests: Vec<AgentRequest>,
}

impl FakeAgents {
    pub fn ok(summary: &str, tokens: u64) -> Result<AgentOutcome, RunnerError> {
        Ok(AgentOutcome {
            success: true,
            summary: summary.into(),
            output: None,
            tokens,
            duration_ms: 10,
            error: None,
        })
    }
    pub fn fail(why: &str, tokens: u64) -> Result<AgentOutcome, RunnerError> {
        Ok(AgentOutcome {
            success: false,
            summary: why.into(),
            output: None,
            tokens,
            duration_ms: 10,
            error: Some(why.into()),
        })
    }
    pub fn push(&mut self, node: &str, a: Result<AgentOutcome, RunnerError>) {
        self.answers.entry(node.into()).or_default().push_back(a);
    }
}

impl AgentRunner for FakeAgents {
    fn run(&mut self, req: &AgentRequest) -> Result<AgentOutcome, RunnerError> {
        self.requests.push(req.clone());
        let q = self.answers.entry(req.node_id.clone()).or_default();
        let a = if q.len() > 1 {
            q.pop_front()
        } else {
            q.front().cloned()
        };
        a.unwrap_or_else(|| FakeAgents::ok("done", 10))
    }
}

#[derive(Default)]
pub struct FakeScripts {
    pub answers: BTreeMap<String, VecDeque<Result<ScriptOutcome, RunnerError>>>,
    pub requests: Vec<ScriptRequest>,
    /// Answers to `confirm` (empty: allowed) and what was asked.
    pub confirm_answers: VecDeque<ScriptConfirm>,
    pub confirms: Vec<(String, String)>,
    /// What the host says the user's setting is NOW (`None`: the host cannot tell).
    pub user_mode: Option<ApprovalMode>,
}

impl FakeScripts {
    pub fn exit(code: i32, out: &str) -> Result<ScriptOutcome, RunnerError> {
        Ok(ScriptOutcome {
            exit_code: Some(code),
            timed_out: false,
            stdout: out.into(),
            stderr: String::new(),
            duration_ms: 5,
        })
    }
    pub fn push(&mut self, node: &str, a: Result<ScriptOutcome, RunnerError>) {
        self.answers.entry(node.into()).or_default().push_back(a);
    }
}

impl ScriptRunner for FakeScripts {
    fn current_user_mode(&self) -> Option<ApprovalMode> {
        self.user_mode
    }

    fn confirm(&mut self, req: &ScriptRequest, request_hash: &str) -> ScriptConfirm {
        self.confirms
            .push((req.node_id.clone(), request_hash.to_string()));
        self.confirm_answers
            .pop_front()
            .unwrap_or(ScriptConfirm::Allowed)
    }

    fn run(&mut self, req: &ScriptRequest) -> Result<ScriptOutcome, RunnerError> {
        self.requests.push(req.clone());
        let q = self.answers.entry(req.node_id.clone()).or_default();
        let a = if q.len() > 1 {
            q.pop_front()
        } else {
            q.front().cloned()
        };
        a.unwrap_or_else(|| FakeScripts::exit(0, "ok"))
    }
}

/// Answers gates from a queue per node; an empty queue means "not decided yet".
#[derive(Default)]
pub struct FakeGates {
    pub answers: BTreeMap<String, VecDeque<GateAnswer>>,
    pub opened: Vec<GateRequest>,
}

impl FakeGates {
    pub fn push(&mut self, node: &str, a: GateAnswer) {
        self.answers.entry(node.into()).or_default().push_back(a);
    }
}

impl GateWaiter for FakeGates {
    fn poll(&mut self, req: &GateRequest) -> GateAnswer {
        if !self.opened.iter().any(|r| r.request_id == req.request_id) {
            self.opened.push(req.clone());
        }
        self.answers
            .get_mut(&req.node_id)
            .and_then(|q| q.pop_front())
            .unwrap_or(GateAnswer::Pending)
    }
}
