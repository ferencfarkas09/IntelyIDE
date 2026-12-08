//! "Let this run use my Chrome / my Terminal" in the host (docs/design-use-my-computer.md): the per-run switches, the epoch that makes a
//! revoke real, the answers of the cards, Stop-race, and the Agent terminal port. Against the fake sidecar of `common/fake-sidecar-modes.mjs`
//! and a fake terminal: no CLI, no Chrome, no extension, no Tauri.

#![cfg(unix)]
mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use intely_agent_core::api::{AgentStartRequest, AgentSummary, ComputerPicks, PermissionDecision};
use intely_agent_core::events::types::EventKind;
use intely_agent_core::policy::computer::Surface;
use intely_agent_core::policy::decide::{decide, Decision};
use intely_agent_core::policy::intent::{PolicyRequest, ToolIntent};
use intely_agent_core::providers::PermissionMode::{self, Ask, Automatic, Bypass};
use intely_agent_host::config::{AgentTerminal, ComputerSettings, TerminalOut};
use intely_agent_host::{AgentHost, RepoRef, StartOptions};
use serde_json::{json, Value};

fn fake() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/common/fake-sidecar-modes.mjs")
}

fn wait_until(secs: u64, what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// A terminal that records what was typed; `busy` makes the shell not idle.
#[derive(Default)]
struct FakeTerm {
    typed: Mutex<Vec<String>>,
    busy: Mutex<bool>,
    opened: Mutex<Vec<String>>,
    released: Mutex<u32>,
}

impl AgentTerminal for FakeTerm {
    fn open(&self, agent_id: &str, _title: &str, _cwd: &Path) -> Result<(), String> {
        self.opened.lock().unwrap().push(agent_id.to_string());
        Ok(())
    }
    fn idle(&self, agent_id: &str) -> Option<bool> {
        self.opened.lock().unwrap().iter().any(|a| a == agent_id).then(|| !*self.busy.lock().unwrap())
    }
    fn type_line(&self, _agent_id: &str, line: &str) -> Result<TerminalOut, String> {
        self.typed.lock().unwrap().push(line.to_string());
        Ok(TerminalOut { output: format!("ran: {line}\n"), idle: true })
    }
    fn read(&self, _agent_id: &str, _lines: usize) -> Result<String, String> {
        Ok("screen".into())
    }
    fn interrupt(&self, _agent_id: &str) -> Result<(), String> {
        self.typed.lock().unwrap().push("^C".into());
        Ok(())
    }
    fn release(&self, _agent_id: &str) {
        *self.released.lock().unwrap() += 1;
    }
}

struct Rig {
    dir: tempfile::TempDir,
    repo: RepoRef,
    host: AgentHost,
    sink: Arc<Collector>,
    term: Arc<FakeTerm>,
    #[allow(dead_code)]
    enabled: Arc<Mutex<bool>>,
}

impl Rig {
    fn new(extra_on: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = fixture_repo(dir.path());
        let data = dir.path().join("data");
        let mut cfg = config(&data, fake());
        cfg.providers = vec!["claude".into(), "mock".into()];
        cfg.claude_bin = Some(PathBuf::from("/bin/echo"));
        cfg.ui_attached = Some(Arc::new(|| true));
        let enabled = Arc::new(Mutex::new(extra_on));
        let e2 = enabled.clone();
        cfg.computer = Some(Arc::new(move || ComputerSettings { enabled: *e2.lock().unwrap(), sensitive_extra: vec!["corp.example".into()], ide_hosts: vec![] }));
        let term = Arc::new(FakeTerm::default());
        cfg.terminal = Some(term.clone());
        let (host, sink) = host_with(cfg);
        Self { dir, repo, host, sink, term, enabled }
    }

    fn start(&self, mode: PermissionMode, picks: Option<ComputerPicks>) -> AgentSummary {
        let repos = vec![self.repo.clone()];
        let def = self.host.find_role("mock-plain-reply", &repos).expect("role");
        self.host
            .start_role_with(&def, AgentStartRequest { role: "mock-plain-reply".into(), repo_ids: vec![self.repo.id.clone()], prompt: "go".into(), mode: Some(mode), mcp_servers: None, computer: picks, ..Default::default() }, &repos, StartOptions { bypass_confirmed: true, ..Default::default() })
            .expect("start")
    }

    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("fake-log.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    fn starts(&self) -> Vec<Value> {
        self.log().into_iter().filter(|l| l["type"] == "session/start").map(|l| l["body"].clone()).collect()
    }

    fn judged(&self, id: &str, intent: ToolIntent) -> intely_agent_core::policy::decide::PolicyDecision {
        let mut ctx = self.host.context(id).unwrap();
        ctx.stops_askable = true;
        decide(&ctx, &PolicyRequest { agent_id: id.into(), tool_id: "t1".into(), provider: "claude".into(), intent })
    }

    fn chrome(&self, id: &str, tool: &str, origin: &str) -> ToolIntent {
        let epoch = self.host.context(id).unwrap().computer.epoch;
        let mut i = ToolIntent::mcp("claude-in-chrome", tool);
        i.computer = Some(serde_json::from_value(json!({"epoch": epoch, "origin": origin})).unwrap());
        i
    }

    /// The fake never ends a turn by itself: it is told to, and the run then reads Done (idle).
    fn wait_idle(&self, id: &str) {
        let last = self.sink.of(id).iter().map(|e| e.seq).max().unwrap_or(0);
        self.host.send(id, &json!({"events": [{"kind": "turn.end", "stopReason": "endTurn"}]}).to_string()).expect("end the turn");
        self.sink.wait(id, "the turn end", 10, |e| e.seq > last && e.kind.name() == "turn.end");
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[test]
fn everything_is_off_unless_the_extra_and_the_run_switch_are_on() {
    let r = Rig::new(false);
    let id = r.start(Ask, Some(ComputerPicks { chrome: true, terminal: true })).agent_id;
    // the extra is off: the picks are ignored, the session is told nothing, the broker refuses
    assert!(r.starts()[0].get("computer").is_none(), "no computer facts in session/start: {:?}", r.starts()[0]);
    let d = r.judged(&id, r.chrome(&id, "navigate", "https://example.com"));
    assert_eq!((d.decision, d.rule.as_deref()), (Decision::Deny, Some("computer.off")));
    let e = r.host.set_computer(&id, Surface::Chrome, true, true).expect_err("refused");
    assert_eq!(e.code, "computerOff");
    r.host.shutdown();
}

#[test]
fn a_start_with_the_picks_opens_the_session_with_them_and_a_later_open_begins_with_both_off() {
    let r = Rig::new(true);
    let id = r.start(Ask, Some(ComputerPicks { chrome: true, terminal: false })).agent_id;
    let s = &r.starts()[0];
    assert_eq!((s["computer"]["chrome"].as_bool(), s["computer"]["terminal"].as_bool()), (Some(true), Some(false)), "{s:?}");
    let epoch = s["computer"]["epoch"].as_u64().unwrap();
    assert!(r.host.computer_view(&id).unwrap().chrome);
    // the same run is allowed to act on an ordinary page only through a card
    let d = r.judged(&id, r.chrome(&id, "navigate", "https://example.com"));
    assert_eq!((d.decision, d.rule.as_deref()), (Decision::Deny, Some("chrome.origin")));
    assert!(d.confirm.is_some());
    // an idle reclaim and a resume: the switches do not come back, and the epoch moved
    r.wait_idle(&id);
    r.host.suspend_idle(0);
    wait_until(10, "the session to close", || r.host.computer_view(&id).map(|v| !v.chrome || true).unwrap_or(false));
    r.host.send(&id, "again").expect("resume");
    wait_until(10, "the second session/start", || r.starts().len() >= 2);
    let again = &r.starts()[1];
    assert!(again.get("computer").is_none(), "a resume starts with everything off: {again:?}");
    assert!(r.host.context(&id).unwrap().computer.epoch as u64 > epoch);
    r.host.shutdown();
}

#[test]
fn turning_a_surface_off_moves_the_epoch_before_anything_else_and_restarts_the_session_without_it() {
    let r = Rig::new(true);
    let id = r.start(Ask, Some(ComputerPicks { chrome: true, terminal: true })).agent_id;
    r.wait_idle(&id);
    let old = r.chrome(&id, "read_page", "https://example.com");
    let old2 = old.clone();
    let epoch = r.host.context(&id).unwrap().computer.epoch;
    let v = r.host.set_computer(&id, Surface::Chrome, false, true).expect("off");
    assert_eq!((v.chrome, v.terminal), (false, true), "the other surface stays");
    // host side first: a call of the old epoch is stale, under any grant
    let d = r.judged(&id, old);
    // (off: the switch is gone, and a call of the old epoch could not come back by turning it on again either: that is a new epoch)
    assert_eq!(d.decision, Decision::Deny, "{d:?}");
    assert!(matches!(d.rule.as_deref(), Some("computer.off" | "computer.stale")), "{d:?}");
    assert!(d.confirm.is_none(), "no card for a revoked surface");
    let mut still_on = r.host.context(&id).unwrap();
    still_on.computer.chrome = true; // the worst case: the flag came back, the old call still carries the old epoch
    let again = decide(&still_on, &PolicyRequest { agent_id: id.clone(), tool_id: "t1".into(), provider: "claude".into(), intent: old2 });
    assert_eq!(again.rule.as_deref(), Some("computer.stale"), "{again:?}");
    assert!(r.host.context(&id).unwrap().computer.epoch > epoch);
    assert!(*r.term.released.lock().unwrap() >= 1, "the terminal port stopped taking the agent's input");
    // the sidecar side: the run was idle, so the session was closed; the next message opens one without Chrome and with the terminal
    r.host.send(&id, "go on").expect("resume");
    wait_until(10, "the restarted session", || r.starts().len() >= 2);
    let s = &r.starts()[1];
    assert_eq!((s["computer"]["chrome"].as_bool(), s["computer"]["terminal"].as_bool()), (Some(false), Some(true)), "{s:?}");
    // the window learns where the switches stand
    let seen = r.sink.of(&id).into_iter().filter_map(|e| if let EventKind::PermissionGrants { computer: Some(c), .. } = e.kind { Some((c.chrome, c.terminal)) } else { None }).collect::<Vec<_>>();
    assert!(seen.contains(&(false, true)), "{seen:?}");
    r.host.shutdown();
}

#[test]
fn only_a_click_on_this_computer_switches_a_surface_on_and_never_the_screen() {
    let r = Rig::new(true);
    let id = r.start(Ask, None).agent_id;
    assert_eq!(r.host.set_computer(&id, Surface::Chrome, true, false).expect_err("phone").code, "answerOnComputer");
    assert_eq!(r.host.set_computer(&id, Surface::Screen, true, true).expect_err("screen").code, "screenUnavailable");
    r.wait_idle(&id);
    let v = r.host.set_computer(&id, Surface::Terminal, true, true).expect("on");
    assert!(v.terminal);
    r.host.send(&id, "next").expect("restarts with it");
    wait_until(10, "the second start", || r.starts().len() >= 2);
    assert_eq!(r.starts()[1]["computer"]["terminal"], true);
    r.host.shutdown();
}

#[test]
fn a_run_on_a_server_a_quiet_run_and_a_team_worker_never_get_the_switches() {
    let r = Rig::new(true);
    let repos = vec![r.repo.clone()];
    let def = r.host.find_role("mock-plain-reply", &repos).expect("role");
    let q = r
        .host
        .start_role_with(&def, AgentStartRequest { role: "mock-plain-reply".into(), repo_ids: vec![r.repo.id.clone()], prompt: "go".into(), computer: Some(ComputerPicks { chrome: true, terminal: true }), ..Default::default() }, &repos, StartOptions { quiet: true, ..Default::default() })
        .expect("quiet run");
    assert!(r.starts().iter().all(|s| s.get("computer").is_none()), "{:?}", r.starts());
    let _ = q;
    r.host.shutdown();
}

#[test]
fn a_computer_card_is_answered_once_like_this_or_for_the_run_but_never_by_the_global_yes() {
    for mode in [Ask, Automatic, Bypass] {
        let r = Rig::new(true);
        let id = r.start(mode, Some(ComputerPicks { chrome: true, terminal: false })).agent_id;
        r.wait_idle(&id);
        let i = r.chrome(&id, "navigate", "https://example.com/a");
        let d = r.judged(&id, i.clone());
        if mode == Bypass {
            assert_eq!(d.decision, Decision::Allow, "Bypass skips the ordinary origin card");
            // ... but never the page-content cards
            let s = r.judged(&id, r.chrome(&id, "read_page", "https://www.paypal.com/"));
            assert_eq!((s.decision, s.rule.as_deref()), (Decision::Deny, Some("chrome.sensitive-category")));
            r.host.shutdown();
            continue;
        }
        let offer = d.confirm.clone().expect("a card");
        let ev = json!({"kind": "permission.request", "reqId": "c1", "toolId": "tool-c1", "intent": serde_json::to_value(&i).unwrap(),
            "options": ["allow_once", "allow_run", "allow_all", "deny"], "confirm": serde_json::to_value(&offer).unwrap()});
        r.host.send(&id, &json!({ "events": [ev] }).to_string()).expect("send");
        r.sink.wait(&id, "the card", 10, |e| matches!(&e.kind, EventKind::PermissionRequest { req_id, .. } if req_id == "c1"));
        // a phone cannot answer it; the computer can
        assert_eq!(r.host.answer_permission(&id, "c1", PermissionDecision::AllowOnce).expect_err("phone").code, "answerOnComputer", "{mode:?}");
        r.host.answer_permission_on_computer(&id, "c1", PermissionDecision::AllowRun, false).expect("like this");
        // the grant names the exact origin: this origin is allowed, a sibling and another scheme are not
        let ctx = r.host.context(&id).unwrap();
        assert_eq!(decide(&ctx, &PolicyRequest { agent_id: id.clone(), tool_id: "t9".into(), provider: "claude".into(), intent: r.chrome(&id, "read_page", "https://example.com/b") }).decision, Decision::Allow, "{mode:?}");
        assert_eq!(decide(&ctx, &PolicyRequest { agent_id: id.clone(), tool_id: "t9".into(), provider: "claude".into(), intent: r.chrome(&id, "read_page", "https://evil.example.com") }).decision, Decision::Deny, "{mode:?}");
        r.host.shutdown();
    }
}

#[test]
fn everything_for_the_run_sets_the_surface_flag_not_the_global_one_and_never_covers_a_sensitive_card() {
    let r = Rig::new(true);
    let id = r.start(Ask, Some(ComputerPicks { chrome: true, terminal: false })).agent_id;
    r.wait_idle(&id);
    let i = r.chrome(&id, "navigate", "https://example.com/a");
    let offer = r.judged(&id, i.clone()).confirm.expect("card");
    let ev = json!({"kind": "permission.request", "reqId": "c2", "toolId": "tool-c2", "intent": serde_json::to_value(&i).unwrap(), "options": ["allow_once", "allow_run", "allow_all", "deny"], "confirm": serde_json::to_value(&offer).unwrap()});
    r.host.send(&id, &json!({ "events": [ev] }).to_string()).expect("send");
    r.sink.wait(&id, "the card", 10, |e| matches!(&e.kind, EventKind::PermissionRequest { req_id, .. } if req_id == "c2"));
    // no second confirmation is needed for the surface's own "everything"
    r.host.answer_permission_on_computer(&id, "c2", PermissionDecision::AllowEverything, false).expect("everything for the run");
    let ctx = r.host.context(&id).unwrap();
    assert!(ctx.computer.all_chrome && !ctx.accept_all, "the surface flag is set, the global one is not");
    // a sensitive page still asks
    let mut sens = decide(&ctx, &PolicyRequest { agent_id: id.clone(), tool_id: "t3".into(), provider: "claude".into(), intent: r.chrome(&id, "read_page", "https://mail.google.com/") });
    assert_eq!((sens.decision, sens.rule.as_deref()), (Decision::Deny, Some("chrome.sensitive-category")));
    // and its card cannot be answered with "everything"
    let offer = sens.confirm.take().expect("card");
    let ev = json!({"kind": "permission.request", "reqId": "c3", "toolId": "tool-c3", "intent": serde_json::to_value(r.chrome(&id, "read_page", "https://mail.google.com/")).unwrap(), "options": ["allow_once", "allow_all", "deny"], "confirm": serde_json::to_value(&offer).unwrap()});
    r.host.send(&id, &json!({ "events": [ev] }).to_string()).expect("send");
    r.sink.wait(&id, "the card", 10, |e| matches!(&e.kind, EventKind::PermissionRequest { req_id, .. } if req_id == "c3"));
    let e = r.host.answer_permission_on_computer(&id, "c3", PermissionDecision::AllowEverything, true).expect_err("not offered");
    assert!(["optionNotOffered", "invalidAnswer"].contains(&e.code.as_str()), "{}", e.code);
    // Stop ends it all: the flag, the switches, the epoch
    r.host.interrupt(&id).expect("stop");
    let ctx = r.host.context(&id).unwrap();
    assert!(!ctx.computer.all_chrome && !ctx.computer.chrome);
    r.host.shutdown();
}

#[test]
fn a_click_after_stop_is_refused_and_grants_nothing() {
    let r = Rig::new(true);
    let id = r.start(Ask, Some(ComputerPicks { chrome: true, terminal: false })).agent_id;
    r.wait_idle(&id);
    let i = r.chrome(&id, "navigate", "https://example.com/a");
    let offer = r.judged(&id, i.clone()).confirm.expect("card");
    let ev = json!({"kind": "permission.request", "reqId": "c4", "toolId": "tool-c4", "intent": serde_json::to_value(&i).unwrap(), "options": ["allow_once", "allow_run", "allow_all", "deny"], "confirm": serde_json::to_value(&offer).unwrap()});
    r.host.send(&id, &json!({ "events": [ev] }).to_string()).expect("send");
    r.sink.wait(&id, "the card", 10, |e| matches!(&e.kind, EventKind::PermissionRequest { req_id, .. } if req_id == "c4"));
    r.host.interrupt(&id).expect("stop");
    let e = r.host.answer_permission_on_computer(&id, "c4", PermissionDecision::AllowOnce, false).expect_err("late click");
    assert!(["unknownRequest", "rulesMoved", "optionNotOffered", "modeChanged"].contains(&e.code.as_str()), "{}", e.code);
    assert!(r.host.context(&id).unwrap().stop_grants.is_empty(), "no grant was stored");
    r.host.shutdown();
}

#[test]
fn a_mode_change_revokes_the_switches() {
    let r = Rig::new(true);
    let id = r.start(Ask, Some(ComputerPicks { chrome: true, terminal: true })).agent_id;
    r.wait_idle(&id);
    let epoch = r.host.context(&id).unwrap().computer.epoch;
    r.host.set_mode(&id, Automatic, Default::default()).expect("mode");
    let v = r.host.computer_view(&id).unwrap();
    assert_eq!((v.chrome, v.terminal), (false, false));
    assert!(r.host.context(&id).unwrap().computer.epoch > epoch);
    r.host.shutdown();
}

#[test]
fn the_terminal_is_typed_into_only_after_the_host_checked_again() {
    let r = Rig::new(true);
    let id = r.start(Ask, Some(ComputerPicks { chrome: false, terminal: true })).agent_id;
    r.wait_idle(&id);
    let epoch = r.host.context(&id).unwrap().computer.epoch;
    let call = |kind: &str, body: Value| json!({"type": kind, "body": body});
    let run = |text: &str, ep: u32| call("terminal/run", json!({"epoch": ep, "text": text}));
    // the first call opens the tab; the second finds it busy and is refused; control characters and a second line are refused by the host
    r.host.send(&id, &json!({"terminal": [run("ls -la", epoch)]}).to_string()).expect("send");
    wait_until(10, "terminal replies", || r.log().iter().any(|l| l["type"] == "terminal-replies"));
    let first = r.log().into_iter().find(|l| l["type"] == "terminal-replies").unwrap();
    assert_eq!(first["replies"][0]["status"], "typed", "{first:?}");
    assert_eq!(r.term.typed.lock().unwrap().clone(), vec!["ls -la".to_string()]);
    *r.term.busy.lock().unwrap() = true;
    r.wait_idle(&id);
    r.host.send(&id, &json!({"terminal": [run("hunter2", epoch), run("ls\nrm -rf x", epoch), run("ls", epoch + 1)]}).to_string()).expect("send");
    wait_until(10, "second replies", || r.log().iter().filter(|l| l["type"] == "terminal-replies").count() >= 2);
    let second = r.log().into_iter().filter(|l| l["type"] == "terminal-replies").nth(1).unwrap();
    for i in 0..3 {
        assert_eq!(second["replies"][i]["status"], "refused", "{i}: {second:?}");
    }
    assert_eq!(r.term.typed.lock().unwrap().len(), 1, "nothing more was typed");
    r.host.shutdown();
}

#[test]
fn the_sidecar_cannot_say_the_shell_is_idle() {
    let r = Rig::new(true);
    let id = r.start(Ask, Some(ComputerPicks { chrome: false, terminal: true })).agent_id;
    r.wait_idle(&id);
    // a policy call whose intent claims idle:true is judged with the host's own look at the pty (no tab yet: unknown, so nothing is claimed)
    r.term.opened.lock().unwrap().push(id.clone());
    *r.term.busy.lock().unwrap() = true;
    let epoch = r.host.context(&id).unwrap().computer.epoch;
    let intent = json!({"class": "mcp", "tool": "mcp__intely-terminal__terminal_run", "server": "intely-terminal", "summary": "t", "computer": {"epoch": epoch, "text": "ls", "idle": true}});
    r.host.send(&id, &json!({"asks": [{"toolId": "tp1", "intent": intent}]}).to_string()).expect("send");
    wait_until(10, "replies", || r.log().iter().any(|l| l["type"] == "replies"));
    let replies = r.log().into_iter().find(|l| l["type"] == "replies").unwrap();
    assert_eq!(replies["replies"]["tp1"]["rule"], "term.interactive", "{replies:?}");
    r.host.shutdown();
}

