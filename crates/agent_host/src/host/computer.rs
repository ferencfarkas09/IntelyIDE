//! The host's part of "Let this run use my Chrome / my Terminal" (docs/design-use-my-computer.md, `intely_agent_core::policy::computer`).
//!
//! * State: the person's per-run switches (memory only, `Run::computer`) and the live ones of the open session (`PolicyContext::computer`),
//!   with an **epoch** that moves on every revoke. A call or an answer of an older epoch is refused by the broker (`computer.stale`), so a
//!   turn-off, a Stop or a mode change is real on the host the moment it happens; the sidecar session is restarted without the Chrome flag
//!   and the terminal server at the next idle point so the tools are gone as well.
//! * The host remembers nothing (New run may fill in Chrome, which the person sees): a restarted app, a resume after Stop and the idle reaper all begin with both switches off.
//! * The terminal: the sidecar's `terminal/*` calls land here. The host judges again right before it types (epoch, one plain line, idle
//!   shell, the run is not being stopped) and only then asks the [`AgentTerminal`] port, which owns the visible tab.

use std::sync::Arc;
use std::time::Duration;

use intely_agent_core::events::types::{ComputerView, EventKind};
use intely_agent_core::policy::computer::{self, Surface};
use intely_agent_core::policy::decide::PolicyContext;
use intely_agent_core::providers::AuthMode;
use intely_agent_core::sidecar::ComputerSession;
use intely_core::EngineError;
use serde_json::{json, Value};

use super::{err, lock, unknown_agent, AgentHost, Inner, State};
use crate::config::ComputerSettings;
use crate::run::Run;
use crate::sidecar::Sidecar;

/// The longest the host keeps the output of one terminal call (the model sees a redacted copy of it).
const TERM_OUTPUT_MAX: usize = 40_000;

impl Inner {
    pub(super) fn computer_settings(&self) -> ComputerSettings {
        self.cfg.computer.as_ref().map(|f| f()).unwrap_or_default()
    }

    /// What Settings say NOW goes into the context of a decision (turning the extra off, or adding a host to the sensitive list, reaches a
    /// run that is already working), and "a card can be shown" is read again for the computer surfaces.
    pub(super) fn computer_refresh(&self, ctx: &mut PolicyContext) {
        let s = self.computer_settings();
        ctx.computer.enabled = s.enabled;
        ctx.computer.sensitive_extra = s.sensitive_extra;
        ctx.computer.ide_hosts = s.ide_hosts;
        ctx.stops_askable = self.cfg.ui_attached.as_ref().is_some_and(|f| f());
    }

    /// For a call of the Agent terminal the shell state comes from the host's own look at the pty, never from the sidecar's message.
    pub(super) fn computer_fix_body(&self, body: &mut Value) {
        if body["intent"]["server"].as_str() != Some(computer::TERMINAL_SERVER) {
            return;
        }
        let agent = body["agentId"].as_str().unwrap_or_default().to_string();
        let idle = self.cfg.terminal.as_ref().and_then(|t| t.idle(&agent));
        if let Some(c) = body["intent"].get_mut("computer").and_then(Value::as_object_mut) {
            match idle {
                Some(v) => c.insert("idle".into(), json!(v)),
                None => c.remove("idle"),
            };
        }
    }

    /// The view of the run's switches that the window shows.
    pub(super) fn computer_view_of(run: &Run) -> ComputerView {
        ComputerView { chrome: run.ctx.computer.chrome || run.computer.chrome, terminal: run.ctx.computer.terminal || run.computer.terminal, epoch: run.ctx.computer.epoch }
    }

    /// Tells the window where the switches stand (the run header chip).
    pub(super) fn computer_announce(&self, st: &mut State, agent_id: &str) {
        let Some(run) = st.agents.get(agent_id) else { return };
        let view = Self::computer_view_of(run);
        let accept_all = run.ctx.accept_all;
        self.synthesize(st, agent_id, vec![EventKind::PermissionGrants { accept_all, computer: Some(view) }]);
    }

    /// The session's computer facts at open: what the person switched on (kept only for a restart the host made itself), the epoch, and what
    /// this run may use at all. Called right after `reset_session_state`, under the state lock.
    pub(super) fn computer_open(&self, run: &mut Run) -> Option<ComputerSession> {
        let keep = std::mem::take(&mut run.computer.keep);
        run.computer.restart = false;
        if !keep {
            run.computer.chrome = false;
            run.computer.terminal = false;
        }
        let s = self.computer_settings();
        let local = run.meta.location.is_none() && !run.quiet && matches!(run.meta.provider.as_str(), "claude" | "mock");
        let possible = s.enabled && local;
        let c = &mut run.ctx.computer;
        c.enabled = s.enabled;
        c.local_lead = local;
        c.sensitive_extra = s.sensitive_extra;
        c.ide_hosts = s.ide_hosts;
        c.all_chrome = false;
        c.all_terminal = false;
        c.epoch = c.epoch.wrapping_add(1);
        // Chrome needs a claude.ai subscription sign-in (the CLI refuses a key or a token); the host always starts Claude that way
        c.chrome = run.computer.chrome && possible && matches!(AuthMode::Subscription, AuthMode::Subscription);
        c.terminal = run.computer.terminal && possible && self.cfg.terminal.is_some();
        run.computer.chrome = c.chrome;
        run.computer.terminal = c.terminal;
        (c.chrome || c.terminal).then_some(ComputerSession { chrome: c.chrome, terminal: c.terminal, epoch: c.epoch })
    }

    /// `terminal/run|read|interrupt` of the sidecar. The sidecar's own hook let the call through, but nothing here trusts that: the epoch, the
    /// switch, the text and the shell are checked again, on this thread, right before the port is asked.
    pub(super) fn on_terminal(&self, sc: &Arc<Sidecar>, id: u32, kind: &'static str, body: Value) {
        let me = self.me.upgrade();
        let sc = sc.clone();
        std::thread::spawn(move || {
            let Some(inner) = me else { return };
            let reply = match inner.terminal_call(&sc, kind, &body) {
                Ok(v) => v,
                Err(reason) => json!({"status": "refused", "reason": reason}),
            };
            sc.reply(id, reply);
        });
    }

    fn terminal_call(&self, sc: &Arc<Sidecar>, kind: &str, body: &Value) -> Result<Value, String> {
        let agent = body["agentId"].as_str().unwrap_or_default().to_string();
        let epoch = body["epoch"].as_u64().unwrap_or(u64::MAX);
        let port = self.cfg.terminal.clone().ok_or_else(|| "there is no Agent terminal in this build".to_string())?;
        let (cwd, title) = {
            let st = lock(&self.state);
            if !Self::owns(&st, Some(sc.generation), &agent) {
                return Err("unknown run".into());
            }
            let run = st.agents.get(&agent).ok_or("unknown run")?;
            // a Stop under way, a switch turned off, an older epoch: nothing is typed (the Stop-race of #162 for the terminal)
            if run.cancel.is_some() || !run.ctx.computer.local_lead || !run.ctx.computer.enabled || !run.ctx.computer.terminal || u64::from(run.ctx.computer.epoch) != epoch {
                return Err("the Agent terminal was switched off for this run, or this call belongs to an earlier switch-on".into());
            }
            (run.ctx.cwd.clone(), format!("Agent terminal ({})", Self::run_title(run)))
        };
        port.open(&agent, &title, &cwd)?;
        match kind {
            "terminal/run" => {
                let text = body["text"].as_str().unwrap_or_default();
                let idle = port.idle(&agent).unwrap_or(false);
                computer::terminal_may_type(text, idle).map_err(str::to_string)?;
                // the epoch once more, as late as possible: a revoke that came in while the tab opened wins
                self.computer_still(&agent, epoch)?;
                let line = text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).unwrap_or(text);
                let out = port.type_line(&agent, line)?;
                Ok(json!({"status": "typed", "output": out.output.chars().take(TERM_OUTPUT_MAX).collect::<String>(), "idle": out.idle}))
            }
            "terminal/read" => {
                let lines = body["lines"].as_u64().unwrap_or(60).clamp(1, 200) as usize;
                let text = port.read(&agent, lines)?;
                Ok(json!({"status": "ok", "output": text.chars().take(TERM_OUTPUT_MAX).collect::<String>(), "idle": port.idle(&agent).unwrap_or(false)}))
            }
            "terminal/interrupt" => {
                self.computer_still(&agent, epoch)?;
                port.interrupt(&agent)?;
                Ok(json!({"status": "interrupted"}))
            }
            _ => Err("unknown terminal call".into()),
        }
    }

    fn computer_still(&self, agent: &str, epoch: u64) -> Result<(), String> {
        let st = lock(&self.state);
        match st.agents.get(agent) {
            Some(r) if r.cancel.is_none() && r.ctx.computer.terminal && u64::from(r.ctx.computer.epoch) == epoch => Ok(()),
            _ => Err("the Agent terminal was switched off for this run".into()),
        }
    }

    /// After a revoke: the port stops accepting the agent's input at once, the window learns where the switches stand, and the session is
    /// restarted without the Chrome flag and the terminal server when the run is idle (otherwise at its next message: the epoch already
    /// refuses every call).
    pub(super) fn computer_after_revoke(&self, agent_id: &str, had: bool) {
        if !had {
            return;
        }
        if let Some(t) = &self.cfg.terminal {
            t.release(agent_id);
        }
        {
            let mut st = lock(&self.state);
            self.computer_announce(&mut st, agent_id);
        }
        self.computer_restart_if_idle(agent_id);
    }

    /// Closes the sidecar session of an idle run whose session still holds a surface that was switched off; the run resumes by itself with
    /// its next message, without them. A busy run is left alone (it is restarted at its next message).
    pub(super) fn computer_restart_if_idle(&self, agent_id: &str) {
        let sc = {
            let mut st = lock(&self.state);
            let Some(run) = st.agents.get_mut(agent_id) else { return };
            if !run.computer.restart || !run.is_idle() {
                return;
            }
            run.busy_until = Some(std::time::Instant::now() + Duration::from_secs(10));
            self.live_sidecar(&st, agent_id).ok()
        };
        if let Some(sc) = sc {
            let _ = sc.request("session/close", json!({"agentId": agent_id}), Duration::from_secs(5));
        }
        let mut st = lock(&self.state);
        self.end_session_of(&mut st, agent_id);
        if let Some(run) = st.agents.get_mut(agent_id) {
            run.computer.restart = false;
        }
    }
}

impl AgentHost {
    /// Where the run's switches stand.
    pub fn computer_view(&self, agent_id: &str) -> Result<ComputerView, EngineError> {
        let st = lock(&self.inner.state);
        st.agents.get(agent_id).map(Inner::computer_view_of).ok_or_else(|| unknown_agent(agent_id))
    }

    /// The person's switch "Let this run use: Chrome / Terminal" (a click on this computer, never a tool, a phone or a project). Turning one
    /// ON needs the extras toggle, a local attended Claude run and, for the terminal, a build that has the tab; it takes effect with the
    /// next session (the run restarts itself when idle). Turning one OFF is a revoke: the epoch moves first. The screen has no switch.
    pub fn set_computer(&self, agent_id: &str, surface: Surface, on: bool, on_computer: bool) -> Result<ComputerView, EngineError> {
        let inner = &self.inner;
        if !on_computer {
            return Err(err("answerOnComputer", "the browser and the terminal are switched on in the main window of the IDE on your computer"));
        }
        if surface == Surface::Screen {
            return Err(err("screenUnavailable", "controlling the whole screen is not available: computer use cannot be reached from the non-interactive path this IDE uses (see docs/design-use-my-computer.md)"));
        }
        if !on {
            let had = {
                let mut st = lock(&inner.state);
                let run = st.agents.get_mut(agent_id).ok_or_else(|| unknown_agent(agent_id))?;
                let (c, t) = (run.computer.chrome, run.computer.terminal);
                let live = (run.ctx.computer.chrome, run.ctx.computer.terminal);
                // one surface off keeps the other: its want survives the restart
                let was = run.computer_revoke();
                if surface == Surface::Chrome {
                    run.computer.terminal = t || live.1;
                } else {
                    run.computer.chrome = c || live.0;
                }
                if run.computer.chrome || run.computer.terminal {
                    run.computer.keep = true;
                    // (the other surface stays on in the new session: it needs a restart too, with the new epoch)
                    run.computer.restart = run.live.is_some();
                }
                was
            };
            // the rules moved: cards of the old state are withdrawn
            inner.rejudge_pending(agent_id);
            inner.computer_after_revoke(agent_id, had);
            return self.computer_view(agent_id);
        }
        let settings = inner.computer_settings();
        if !settings.enabled {
            return Err(err("computerOff", "Computer use is switched off: turn it on in Settings > Computer use first"));
        }
        {
            let mut st = lock(&inner.state);
            let run = st.agents.get_mut(agent_id).ok_or_else(|| unknown_agent(agent_id))?;
            if run.meta.location.is_some() || run.quiet || !matches!(run.meta.provider.as_str(), "claude" | "mock") {
                return Err(err("computerContext", "the browser and the terminal are only used by a local Claude run on this computer, not a server run, a sandbox or another provider"));
            }
            if surface == Surface::Terminal && inner.cfg.terminal.is_none() {
                return Err(err("terminalUnavailable", "there is no Agent terminal in this build"));
            }
            if run.cancel.is_some() {
                return Err(err("stopping", "the run is being stopped"));
            }
            match surface {
                Surface::Chrome => run.computer.chrome = true,
                _ => run.computer.terminal = true,
            }
            run.computer.keep = true;
            // the live session was opened without it: a restart (when idle) opens one with the flag and the terminal server, under a new epoch
            run.computer.restart = run.live.is_some();
        }
        inner.computer_restart_if_idle(agent_id);
        {
            let mut st = lock(&inner.state);
            inner.computer_announce(&mut st, agent_id);
        }
        self.computer_view(agent_id)
    }

    /// The chip's "Stop computer use": every surface off, host side first.
    pub fn revoke_computer(&self, agent_id: &str) -> Result<ComputerView, EngineError> {
        let had = {
            let mut st = lock(&self.inner.state);
            st.agents.get_mut(agent_id).ok_or_else(|| unknown_agent(agent_id))?.computer_revoke()
        };
        self.inner.rejudge_pending(agent_id);
        self.inner.computer_after_revoke(agent_id, had);
        self.computer_view(agent_id)
    }
}
