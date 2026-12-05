//! `AgentRunner` on top of the IDE's agent runs.
//!
//! The runner starts one run per agent step through [`AgentPort`] (the app maps it onto the supervisor, so the role, the
//! permission broker, the git guard and every hard stop apply as for any run) and watches it until it ends. What it adds:
//!
//! * **The mode only narrows.** The engine hands over the step's effective mode; the runner narrows it once more with the
//!   user's setting read AT THIS MOMENT ([`AgentPort::user_mode`]), so a setting tightened while a run waited or was resumed
//!   is honoured, and never asks for Bypass.
//! * **Place.** Only `local` runs now; a server or sandbox step fails with a clear "not yet supported" error.
//! * **Cancel really interrupts.** The request's cancel flag is polled; when it is set the run is interrupted.
//! * **Limits and accounting.** The step's time limit and token budget interrupt the run; the tokens and time reported are the
//!   run's real ones (never an estimate).

use std::sync::Arc;
use std::time::{Duration, Instant};

use intely_loops::{AgentOutcome, AgentRequest, AgentRunner, ApprovalMode, Place, RunnerError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStart {
    pub repo_id: String,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub prompt: String,
    /// Already narrowed by the user's current setting; never `Bypass`.
    pub mode: ApprovalMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    Running,
    /// The run waits for the person (a permission or a question card). Still counts as running.
    NeedsYou,
    Done,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSnapshot {
    pub state: AgentState,
    /// Tokens the run used so far (input and output), from the run's own usage record.
    pub tokens: u64,
    /// The agent's last message: the result of the step.
    pub last_text: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PortError {
    #[error("the IDE is not available")]
    Unavailable,
    #[error("{0}")]
    Failed(String),
}

/// What the app provides: the agent runs of the IDE.
pub trait AgentPort: Send + Sync {
    /// The user's approval setting right now (re-read on every start, so a resume sees the current one).
    fn user_mode(&self) -> ApprovalMode;
    /// Starts a run and returns its id.
    fn start(&self, s: &AgentStart) -> Result<String, PortError>;
    fn snapshot(&self, agent_id: &str) -> Result<AgentSnapshot, PortError>;
    /// Stops the run's current turn. Must not fail loudly: the run may already be over.
    fn interrupt(&self, agent_id: &str);
}

pub struct PortRunner {
    port: Arc<dyn AgentPort>,
    repo_id: String,
    poll: Duration,
}

/// The longest summary and output kept of one agent step (the engine cuts again where it needs to).
const MAX_OUTPUT_CHARS: usize = 200_000;

impl PortRunner {
    pub fn new(port: Arc<dyn AgentPort>, repo_id: impl Into<String>) -> Self {
        PortRunner {
            port,
            repo_id: repo_id.into(),
            poll: Duration::from_millis(400),
        }
    }

    pub fn with_poll(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }
}

fn map_err(e: PortError) -> RunnerError {
    match e {
        PortError::Unavailable => RunnerError::IdeUnavailable,
        PortError::Failed(m) => RunnerError::Failed(m),
    }
}

fn first_line(s: &str, max: usize) -> String {
    let t = s.trim();
    let line = t.lines().next().unwrap_or("");
    line.chars().take(max).collect()
}

impl AgentRunner for PortRunner {
    fn current_user_mode(&self) -> Option<ApprovalMode> {
        Some(self.port.user_mode())
    }

    fn run(&mut self, req: &AgentRequest) -> Result<AgentOutcome, RunnerError> {
        match &req.place {
            Place::Local => {}
            Place::Server { id } => {
                return Err(RunnerError::Failed(format!(
                    "a step that runs on the server `{id}` is not supported yet; set its place to local"
                )))
            }
            Place::Sandbox => {
                return Err(RunnerError::Failed(
                    "a step that runs in a sandbox is not supported yet; set its place to local".into(),
                ))
            }
        }
        if req.cancel.is_cancelled() {
            return Err(RunnerError::Failed("cancelled".into()));
        }
        // the user's setting NOW: a resumed run never runs wider than what the person allows today
        let mode = req.mode.min(self.port.user_mode());
        let mode = if mode == ApprovalMode::Bypass {
            ApprovalMode::Automatic
        } else {
            mode
        };
        let start = AgentStart {
            repo_id: self.repo_id.clone(),
            role: req.role.clone(),
            provider: req.provider.clone(),
            model: req.model.clone(),
            prompt: req.prompt.clone(),
            mode,
        };
        let began = Instant::now();
        let id = self.port.start(&start).map_err(map_err)?;
        let limit = Duration::from_secs(u64::from(req.timeout_secs));
        let mut last: AgentSnapshot;
        loop {
            if req.cancel.is_cancelled() {
                self.port.interrupt(&id);
                return Err(RunnerError::Failed("cancelled".into()));
            }
            match self.port.snapshot(&id) {
                Ok(s) => last = s,
                // the IDE went away while the run was going: the engine keeps the step ready and asks again later
                Err(PortError::Unavailable) => return Err(RunnerError::IdeUnavailable),
                Err(PortError::Failed(m)) => return Err(RunnerError::Failed(m)),
            }
            let elapsed = began.elapsed();
            let over_tokens = req.token_budget > 0 && last.tokens > u64::from(req.token_budget);
            match last.state {
                AgentState::Done | AgentState::Error => break,
                _ if over_tokens => {
                    self.port.interrupt(&id);
                    return Ok(self.outcome(
                        &last,
                        elapsed,
                        false,
                        Some("the step used more tokens than its budget".into()),
                    ));
                }
                _ if elapsed >= limit => {
                    self.port.interrupt(&id);
                    return Ok(self.outcome(
                        &last,
                        elapsed,
                        false,
                        Some(format!(
                            "the step did not finish within {} seconds",
                            req.timeout_secs
                        )),
                    ));
                }
                _ => std::thread::sleep(self.poll),
            }
        }
        let ok = last.state == AgentState::Done && last.error.is_none();
        let err = if ok {
            None
        } else {
            Some(
                last.error
                    .clone()
                    .unwrap_or_else(|| "the agent run ended with an error".into()),
            )
        };
        Ok(self.outcome(&last, began.elapsed(), ok, err))
    }
}

impl PortRunner {
    fn outcome(
        &self,
        s: &AgentSnapshot,
        elapsed: Duration,
        success: bool,
        error: Option<String>,
    ) -> AgentOutcome {
        let text: String = s
            .last_text
            .clone()
            .unwrap_or_default()
            .chars()
            .take(MAX_OUTPUT_CHARS)
            .collect();
        let summary = if text.trim().is_empty() {
            error
                .clone()
                .map(|e| first_line(&e, 200))
                .unwrap_or_default()
        } else {
            text.chars().take(4000).collect()
        };
        AgentOutcome {
            success,
            summary,
            output: (text.chars().count() > 4000).then_some(text),
            tokens: s.tokens,
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use intely_loops::CancelToken;
    use std::sync::Mutex;

    struct Fake {
        user: Mutex<ApprovalMode>,
        started: Mutex<Vec<AgentStart>>,
        interrupted: Mutex<Vec<String>>,
        script: Mutex<Vec<Result<AgentSnapshot, PortError>>>,
    }

    impl Fake {
        fn new(script: Vec<Result<AgentSnapshot, PortError>>) -> Arc<Self> {
            Arc::new(Fake {
                user: Mutex::new(ApprovalMode::Automatic),
                started: Mutex::default(),
                interrupted: Mutex::default(),
                script: Mutex::new(script),
            })
        }
    }

    impl AgentPort for Fake {
        fn user_mode(&self) -> ApprovalMode {
            *self.user.lock().unwrap()
        }
        fn start(&self, s: &AgentStart) -> Result<String, PortError> {
            self.started.lock().unwrap().push(s.clone());
            Ok("a1".into())
        }
        fn snapshot(&self, _: &str) -> Result<AgentSnapshot, PortError> {
            let mut s = self.script.lock().unwrap();
            if s.len() > 1 {
                s.remove(0)
            } else {
                s[0].clone()
            }
        }
        fn interrupt(&self, id: &str) {
            self.interrupted.lock().unwrap().push(id.into());
        }
    }

    fn snap(state: AgentState, tokens: u64, text: &str) -> Result<AgentSnapshot, PortError> {
        Ok(AgentSnapshot {
            state,
            tokens,
            last_text: Some(text.into()),
            error: None,
        })
    }

    fn req(mode: ApprovalMode) -> AgentRequest {
        AgentRequest {
            run_id: "r1".into(),
            node_id: "build".into(),
            attempt: 1,
            prompt: "do it".into(),
            role: "coder".into(),
            provider: "claude".into(),
            model: "m".into(),
            place: Place::Local,
            mode,
            timeout_secs: 5,
            token_budget: 1000,
            writes: vec![],
            cancel: CancelToken::new(),
        }
    }

    fn runner(f: &Arc<Fake>) -> PortRunner {
        PortRunner::new(f.clone(), "repo-1").with_poll(Duration::from_millis(1))
    }

    #[test]
    fn a_finished_run_reports_its_text_and_real_tokens() {
        let f = Fake::new(vec![
            snap(AgentState::Running, 10, ""),
            snap(AgentState::Done, 321, "done: ok"),
        ]);
        let o = runner(&f).run(&req(ApprovalMode::Edit)).unwrap();
        assert!(o.success);
        assert_eq!(o.tokens, 321);
        assert_eq!(o.summary, "done: ok");
        assert_eq!(f.started.lock().unwrap()[0].repo_id, "repo-1");
    }

    #[test]
    fn the_step_mode_is_narrowed_by_the_users_current_setting_and_never_bypass() {
        let f = Fake::new(vec![snap(AgentState::Done, 1, "x")]);
        *f.user.lock().unwrap() = ApprovalMode::Ask;
        runner(&f).run(&req(ApprovalMode::Automatic)).unwrap();
        assert_eq!(f.started.lock().unwrap()[0].mode, ApprovalMode::Ask);
        // a step asking for less than the user keeps its own, narrower mode
        runner(&f).run(&req(ApprovalMode::ReadOnly)).unwrap();
        assert_eq!(f.started.lock().unwrap()[1].mode, ApprovalMode::ReadOnly);
        // a Bypass request (the engine never makes one) is lowered
        *f.user.lock().unwrap() = ApprovalMode::Bypass;
        runner(&f).run(&req(ApprovalMode::Bypass)).unwrap();
        assert_eq!(f.started.lock().unwrap()[2].mode, ApprovalMode::Automatic);
    }

    #[test]
    fn server_and_sandbox_places_are_a_clear_error_and_start_nothing() {
        let f = Fake::new(vec![snap(AgentState::Done, 1, "x")]);
        for place in [Place::Server { id: "s1".into() }, Place::Sandbox] {
            let mut r = req(ApprovalMode::Edit);
            r.place = place;
            match runner(&f).run(&r) {
                Err(RunnerError::Failed(m)) => assert!(m.contains("not supported yet"), "{m}"),
                other => panic!("{other:?}"),
            }
        }
        assert!(f.started.lock().unwrap().is_empty());
    }

    #[test]
    fn cancelling_interrupts_the_run() {
        let f = Fake::new(vec![snap(AgentState::Running, 0, "")]);
        let r = req(ApprovalMode::Edit);
        let c = r.cancel.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            c.cancel();
        });
        let out = runner(&f).run(&r);
        t.join().unwrap();
        assert_eq!(out, Err(RunnerError::Failed("cancelled".into())));
        assert_eq!(f.interrupted.lock().unwrap().as_slice(), ["a1"]);
    }

    #[test]
    fn a_run_over_its_token_budget_is_interrupted_and_fails_with_its_real_tokens() {
        let f = Fake::new(vec![snap(AgentState::Running, 5000, "partial")]);
        let o = runner(&f).run(&req(ApprovalMode::Edit)).unwrap();
        assert!(!o.success);
        assert_eq!(o.tokens, 5000);
        assert_eq!(f.interrupted.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_run_past_its_time_limit_is_interrupted() {
        let f = Fake::new(vec![snap(AgentState::NeedsYou, 1, "")]);
        let mut r = req(ApprovalMode::Edit);
        r.timeout_secs = 0;
        let o = runner(&f).run(&r).unwrap();
        assert!(!o.success);
        assert!(o.error.unwrap().contains("did not finish"));
        assert_eq!(f.interrupted.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_ide_going_away_keeps_the_step_ready() {
        let f = Fake::new(vec![Err(PortError::Unavailable)]);
        assert_eq!(
            runner(&f).run(&req(ApprovalMode::Edit)),
            Err(RunnerError::IdeUnavailable)
        );
    }

    #[test]
    fn an_errored_run_fails_the_step_with_its_message() {
        let f = Fake::new(vec![Ok(AgentSnapshot {
            state: AgentState::Error,
            tokens: 7,
            last_text: None,
            error: Some("boom".into()),
        })]);
        let o = runner(&f).run(&req(ApprovalMode::Edit)).unwrap();
        assert!(!o.success);
        assert_eq!(o.error.as_deref(), Some("boom"));
        assert_eq!(o.tokens, 7);
    }
}
