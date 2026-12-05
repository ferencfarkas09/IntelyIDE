//! The Needs-You side of Loops: human gates and script confirmations wait here until a person answers.
//!
//! The inbox lives in memory. What is persisted is the run (a gate that waits is `WaitingGate` in the run's state, with a
//! stable request id), so after a restart the engine asks again and the question is back. An answer is only accepted for a
//! question that is pending, so a stale or invented id does nothing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use intely_loops::{
    GateAnswer, GateRequest, GateWaiter, ScriptConfirm, ScriptRequest, StepSummary,
};
use serde::Serialize;

/// What the Needs-You list shows for Loops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InboxItem {
    #[serde(rename_all = "camelCase")]
    Gate {
        request_id: String,
        run_id: String,
        node_id: String,
        message: String,
        steps: Vec<StepSummary>,
    },
    /// A script in `ask` mode: the exact program, arguments, input and environment, and the hash of exactly that request.
    #[serde(rename_all = "camelCase")]
    Script {
        hash: String,
        run_id: String,
        node_id: String,
        argv: Vec<String>,
        stdin: Option<String>,
        /// Every variable the process gets from the loop, name and value, in order (the engine's `LOOP_*` ones included).
        env: Vec<(String, String)>,
        timeout_secs: u32,
        /// The approval mode this script runs under.
        mode: intely_loops::ApprovalMode,
        /// What the step declares it writes (a declaration; the IDE does not enforce it).
        writes: Vec<String>,
        attempt: u32,
    },
}

impl InboxItem {
    pub fn run_id(&self) -> &str {
        match self {
            InboxItem::Gate { run_id, .. } | InboxItem::Script { run_id, .. } => run_id,
        }
    }
    pub fn key(&self) -> &str {
        match self {
            InboxItem::Gate { request_id, .. } => request_id,
            InboxItem::Script { hash, .. } => hash,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    Gate { approve: bool, note: Option<String> },
    Script { allow: bool },
}

#[derive(Default)]
struct Inner {
    pending: Vec<InboxItem>,
    answers: HashMap<String, Answer>,
}

type Notify = Arc<dyn Fn() + Send + Sync>;

/// Shared by the drivers (which ask) and the commands (which answer).
#[derive(Clone)]
pub struct Inbox {
    inner: Arc<Mutex<Inner>>,
    changed: Notify,
}

impl Inbox {
    /// `changed` is called (without the lock held) whenever the list changes, so the app can tell the UI.
    pub fn new(changed: impl Fn() + Send + Sync + 'static) -> Self {
        Inbox {
            inner: Arc::default(),
            changed: Arc::new(changed),
        }
    }

    pub fn pending(&self) -> Vec<InboxItem> {
        self.inner.lock().expect("inbox").pending.clone()
    }

    /// Drops everything a run still waits for (the run ended or was cancelled).
    pub fn clear_run(&self, run_id: &str) {
        let removed = {
            let mut g = self.inner.lock().expect("inbox");
            let before = g.pending.len();
            let gone: Vec<String> = g
                .pending
                .iter()
                .filter(|i| i.run_id() == run_id)
                .map(|i| i.key().to_string())
                .collect();
            g.pending.retain(|i| i.run_id() != run_id);
            for k in gone {
                g.answers.remove(&k);
            }
            g.pending.len() != before
        };
        if removed {
            (self.changed)();
        }
    }

    /// The person's answer to a gate. `false` when nothing is waiting under that id.
    pub fn answer_gate(&self, request_id: &str, approve: bool, note: Option<String>) -> bool {
        self.answer(
            request_id,
            |i| matches!(i, InboxItem::Gate { .. }),
            Answer::Gate { approve, note },
        )
    }

    /// The person's answer to "run this script?" for the request with `hash`.
    pub fn answer_script(&self, hash: &str, allow: bool) -> bool {
        self.answer(
            hash,
            |i| matches!(i, InboxItem::Script { .. }),
            Answer::Script { allow },
        )
    }

    fn answer(&self, key: &str, kind: impl Fn(&InboxItem) -> bool, a: Answer) -> bool {
        let ok = {
            let mut g = self.inner.lock().expect("inbox");
            if g.pending.iter().any(|i| i.key() == key && kind(i)) {
                g.answers.insert(key.to_string(), a);
                true
            } else {
                false
            }
        };
        ok
    }

    fn add(&self, item: InboxItem) {
        let new = {
            let mut g = self.inner.lock().expect("inbox");
            if g.pending.iter().any(|i| i.key() == item.key()) {
                false
            } else {
                g.pending.push(item);
                true
            }
        };
        if new {
            (self.changed)();
        }
    }

    fn take(&self, key: &str) -> Option<Answer> {
        let (a, changed) = {
            let mut g = self.inner.lock().expect("inbox");
            match g.answers.remove(key) {
                Some(a) => {
                    g.pending.retain(|i| i.key() != key);
                    (Some(a), true)
                }
                None => (None, false),
            }
        };
        if changed {
            (self.changed)();
        }
        a
    }

    /// The `GateWaiter` of the engine.
    pub fn gates(&self) -> InboxGates {
        InboxGates(self.clone())
    }

    /// The question side of `ScriptRunner::confirm`.
    pub fn confirm_script(&self, req: &ScriptRequest, hash: &str) -> ScriptConfirm {
        if let Some(Answer::Script { allow }) = self.take(hash) {
            return if allow {
                ScriptConfirm::Allowed
            } else {
                ScriptConfirm::Denied
            };
        }
        self.add(InboxItem::Script {
            hash: hash.to_string(),
            run_id: req.run_id.clone(),
            node_id: req.node_id.clone(),
            argv: req.argv.clone(),
            stdin: req.stdin.clone(),
            env: req.env.clone(),
            timeout_secs: req.timeout_secs,
            mode: req.mode,
            writes: req.writes.clone(),
            attempt: req.attempt,
        });
        ScriptConfirm::Pending
    }
}

pub struct InboxGates(Inbox);

impl GateWaiter for InboxGates {
    fn poll(&mut self, req: &GateRequest) -> GateAnswer {
        if let Some(Answer::Gate { approve, note }) = self.0.take(&req.request_id) {
            return if approve {
                GateAnswer::Approved { note }
            } else {
                GateAnswer::Rejected { note }
            };
        }
        self.0.add(InboxItem::Gate {
            request_id: req.request_id.clone(),
            run_id: req.run_id.clone(),
            node_id: req.node_id.clone(),
            message: req.message.clone(),
            steps: req.steps.clone(),
        });
        GateAnswer::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn gate() -> GateRequest {
        GateRequest {
            request_id: "g1".into(),
            run_id: "r1".into(),
            node_id: "review".into(),
            message: "Look".into(),
            steps: vec![],
        }
    }

    #[test]
    fn a_gate_waits_until_answered_and_is_asked_once() {
        let n = Arc::new(AtomicU32::new(0));
        let n2 = n.clone();
        let inbox = Inbox::new(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        });
        let mut g = inbox.gates();
        assert_eq!(g.poll(&gate()), GateAnswer::Pending);
        assert_eq!(g.poll(&gate()), GateAnswer::Pending);
        assert_eq!(inbox.pending().len(), 1);
        assert_eq!(n.load(Ordering::SeqCst), 1, "told the UI once");
        assert!(inbox.answer_gate("g1", true, Some("fine".into())));
        assert_eq!(
            g.poll(&gate()),
            GateAnswer::Approved {
                note: Some("fine".into())
            }
        );
        assert!(inbox.pending().is_empty());
    }

    #[test]
    fn an_answer_to_nothing_pending_is_refused() {
        let inbox = Inbox::new(|| {});
        assert!(!inbox.answer_gate("nope", true, None));
        assert!(!inbox.answer_script("nope", true));
        // a gate id cannot answer a script question and the other way round
        let mut g = inbox.gates();
        g.poll(&gate());
        assert!(!inbox.answer_script("g1", true));
    }

    #[test]
    fn a_rejection_carries_the_note() {
        let inbox = Inbox::new(|| {});
        let mut g = inbox.gates();
        g.poll(&gate());
        inbox.answer_gate("g1", false, Some("no".into()));
        assert_eq!(
            g.poll(&gate()),
            GateAnswer::Rejected {
                note: Some("no".into())
            }
        );
    }

    #[test]
    fn clearing_a_run_drops_its_questions_and_answers() {
        let inbox = Inbox::new(|| {});
        let mut g = inbox.gates();
        g.poll(&gate());
        inbox.answer_gate("g1", true, None);
        inbox.clear_run("r1");
        assert!(inbox.pending().is_empty());
        assert_eq!(
            g.poll(&gate()),
            GateAnswer::Pending,
            "the stale answer is gone"
        );
    }

    #[test]
    fn a_script_confirmation_is_bound_to_the_request_hash() {
        let inbox = Inbox::new(|| {});
        let req = ScriptRequest {
            run_id: "r1".into(),
            node_id: "t".into(),
            attempt: 1,
            argv: vec!["make".into()],
            stdin: None,
            env: vec![],
            timeout_secs: 10,
            mode: intely_loops::ApprovalMode::Ask,
            writes: vec![],
            cancel: intely_loops::CancelToken::new(),
        };
        assert_eq!(inbox.confirm_script(&req, "h1"), ScriptConfirm::Pending);
        assert!(!inbox.answer_script("other", true));
        assert!(inbox.answer_script("h1", true));
        assert_eq!(inbox.confirm_script(&req, "h1"), ScriptConfirm::Allowed);
        // a different hash (the request changed) is a new question
        assert_eq!(inbox.confirm_script(&req, "h2"), ScriptConfirm::Pending);
        assert!(inbox.answer_script("h2", false));
        assert_eq!(inbox.confirm_script(&req, "h2"), ScriptConfirm::Denied);
    }

    #[test]
    fn the_question_carries_everything_the_hash_covers() {
        let inbox = Inbox::new(|| {});
        let req = ScriptRequest {
            run_id: "r1".into(),
            node_id: "t".into(),
            attempt: 2,
            argv: vec!["sh".into(), "-c".into(), "a b".into()],
            stdin: Some("in".into()),
            env: vec![("LOOP_VAR_X".into(), "value".into())],
            timeout_secs: 30,
            mode: intely_loops::ApprovalMode::Ask,
            writes: vec!["out/".into()],
            cancel: intely_loops::CancelToken::new(),
        };
        inbox.confirm_script(&req, "h1");
        let json = serde_json::to_value(inbox.pending()).unwrap();
        let item = &json[0];
        assert_eq!(item["kind"], "script");
        assert_eq!(item["argv"], serde_json::json!(["sh", "-c", "a b"]));
        assert_eq!(item["stdin"], "in");
        assert_eq!(item["env"], serde_json::json!([["LOOP_VAR_X", "value"]]));
        assert_eq!(item["mode"], "ask");
        assert_eq!(item["writes"], serde_json::json!(["out/"]));
        assert_eq!(
            (item["timeoutSecs"].clone(), item["attempt"].clone()),
            (30.into(), 2.into())
        );
        assert_eq!(item["hash"], "h1");
    }
}
