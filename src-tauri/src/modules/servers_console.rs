//! State and helpers of the Servers console (machine health, update, uninstall). The commands themselves are in `servers.rs`, where the jail guard
//! reads them; this file holds what they share and nothing that is a Tauri command.
//!
//! The health poller is decided here, on the Rust side, not by a timer of the UI: the UI says "this card is visible" and asks to poll, and
//! `intely_servers::manage::Poller` answers whether a read happens now. A hidden card, a server that needs sign-in, a changed host key or an
//! unreachable server is never asked, whatever the UI does.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use intely_servers::manage::{
    Audit, Decision, HealthFailure, HealthRing, HostInfo, Pending, Poller, Reading, Sample, StopReason,
};
use intely_servers::ServerStatus;
use serde::Serialize;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrView {
    pub code: String,
    pub message: String,
    pub hint: Option<String>,
}

fn err_view(f: &HealthFailure) -> ErrView {
    match f {
        HealthFailure::Ssh(e) => ErrView {
            code: e.kind.code().into(),
            message: e.kind.message().into(),
            hint: e.hint.clone(),
        },
        HealthFailure::Script { .. } => ErrView {
            code: "script".into(),
            message: f.to_string(),
            hint: None,
        },
        HealthFailure::NoMetrics => ErrView {
            code: "no_metrics".into(),
            message: f.to_string(),
            hint: None,
        },
    }
}

/// What the console shows for one server.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthView {
    pub id: String,
    pub samples: Vec<Sample>,
    pub info: Option<HostInfo>,
    /// Why polling stopped (needs a click on Retry), if it did.
    pub stopped: Option<&'static str>,
    pub error: Option<ErrView>,
    /// A card of this server is visible.
    pub visible: bool,
    /// ms until the next read when polling; `None` when it is not scheduled (hidden or stopped).
    pub next_in_ms: Option<u64>,
}

struct Entry {
    /// The address the samples were read from (`destination` and port): another address is another machine.
    key: String,
    poller: Poller,
    ring: HealthRing,
    info: Option<HostInfo>,
    error: Option<ErrView>,
    /// How many visible cards of this server there are.
    views: u32,
    reading: bool,
}

#[derive(Default)]
pub struct ConsoleState {
    health: Mutex<HashMap<String, Entry>>,
    /// The nonces of uninstall plans.
    pub pending: Arc<Pending>,
    /// The one record of changes to servers (`servers-audit.jsonl`) of this app: every command appends through it.
    audit: std::sync::OnceLock<Arc<Audit>>,
}

/// What the screen knows of the record of changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditView {
    pub entries: usize,
    /// `Some(line, why)` when the record is damaged: updates, rollbacks and uninstalls are paused until it is set aside.
    pub damaged: Option<(usize, String)>,
}

pub fn audit_view(a: &Audit) -> AuditView {
    match a.verify() {
        Ok(n) => AuditView { entries: n, damaged: None },
        Err(b) => AuditView { entries: 0, damaged: Some((b.line, b.why.to_string())) },
    }
}

/// What `begin_poll` decided.
pub enum Step {
    /// Read now; call `finish_poll` with the result.
    Read,
    /// Do not read; this is the view.
    Skip(Box<HealthView>),
}

fn seed(id: &str) -> u64 {
    // a different phase per server and per run, so many servers do not tick together
    id.bytes().fold(now_ms() ^ 0x9E37_79B9_7F4A_7C15, |h, b| {
        h.wrapping_mul(1_099_511_628_211) ^ u64::from(b)
    })
}

fn view(id: &str, e: &mut Entry, now: u64) -> HealthView {
    let decision = e.poller.decide(now);
    HealthView {
        id: id.to_string(),
        samples: e.ring.to_vec(),
        info: e.info.clone(),
        stopped: match decision {
            Decision::Stopped(why) => Some(why.code()),
            _ => None,
        },
        error: e.error.clone(),
        visible: e.poller.visible(),
        next_in_ms: match decision {
            Decision::Poll => Some(0),
            Decision::Wait(ms) => Some(ms),
            _ => None,
        },
    }
}

impl ConsoleState {
    /// The shared record of changes; the folder is the app's data folder (the first call decides).
    pub fn audit(&self, data_dir: &std::path::Path) -> Arc<Audit> {
        self.audit.get_or_init(|| Arc::new(Audit::new(data_dir))).clone()
    }

    /// What the console kept for a server that was removed from the list.
    pub fn forget_server(&self, id: &str) {
        lock(&self.health).remove(id);
        self.pending.forget_server(id);
    }

    fn with<R>(&self, id: &str, key: &str, f: impl FnOnce(&mut Entry) -> R) -> R {
        let mut m = lock(&self.health);
        let fresh = |views: u32| {
            let mut poller = Poller::new(seed(id));
            poller.set_visible(views > 0, now_ms());
            Entry {
                key: key.to_string(),
                poller,
                ring: HealthRing::default(),
                info: None,
                error: None,
                views,
                reading: false,
            }
        };
        let e = m.entry(id.to_string()).or_insert_with(|| fresh(0));
        if e.key != key {
            // the server's entry now names another machine: what was measured, and any stop, belonged to the old one
            *e = fresh(e.views);
        }
        f(e)
    }

    /// A card of the server was shown (`true`) or hidden. Several cards (the machine card and the overview) count as one visible server.
    pub fn set_visible(&self, id: &str, key: &str, visible: bool) -> HealthView {
        let now = now_ms();
        self.with(id, key, |e| {
            e.views = if visible {
                e.views.saturating_add(1)
            } else {
                e.views.saturating_sub(1)
            };
            e.poller.set_visible(e.views > 0, now);
            view(id, e, now)
        })
    }

    /// Decides whether to read. `force` is the person's Retry: it clears a stop. `status` is the last probe: a server it shows as needing a
    /// person is not asked at all.
    pub fn begin_poll(
        &self,
        id: &str,
        key: &str,
        force: bool,
        status: Option<&ServerStatus>,
    ) -> Step {
        let now = now_ms();
        self.with(id, key, |e| {
            if force {
                e.poller.resume(now);
                e.error = None;
            } else if let Some(why) = status.and_then(StopReason::from_status) {
                e.poller.block(why);
            }
            // a person who presses Retry on a hidden card still gets one read
            let decision = if force && !e.poller.visible() {
                Decision::Poll
            } else {
                e.poller.decide(now)
            };
            if e.reading || !matches!(decision, Decision::Poll) {
                return Step::Skip(Box::new(view(id, e, now)));
            }
            e.reading = true;
            Step::Read
        })
    }

    pub fn finish_poll(
        &self,
        id: &str,
        key: &str,
        result: Result<Reading, HealthFailure>,
    ) -> HealthView {
        let now = now_ms();
        self.with(id, key, |e| {
            e.reading = false;
            match result {
                Ok(r) => {
                    e.poller.record_ok(now);
                    e.ring.push(r.sample);
                    e.info = Some(r.info);
                    e.error = None;
                }
                Err(f) => {
                    e.poller.record_err(f.kind(), now);
                    e.error = Some(err_view(&f));
                }
            }
            view(id, e, now)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use intely_servers::manage::{HealthFailure, Reading};
    use intely_servers::{SshError, SshErrorKind};

    fn reading(ts: u64) -> Reading {
        Reading {
            info: HostInfo::default(),
            sample: Sample {
                ts_ms: ts,
                cpu_pct: Some(10.0),
                ..Sample::default()
            },
        }
    }

    fn ssh_err(kind: SshErrorKind) -> HealthFailure {
        HealthFailure::Ssh(SshError {
            kind,
            detail: String::new(),
            hint: None,
        })
    }

    #[test]
    fn a_hidden_server_is_not_polled_and_a_visible_one_is() {
        let c = ConsoleState::default();
        assert!(matches!(c.begin_poll("a", "k", false, None), Step::Skip(_)));
        c.set_visible("a", "k", true);
        assert!(matches!(c.begin_poll("a", "k", false, None), Step::Read));
        // a read in flight: a second caller does not start another
        assert!(matches!(c.begin_poll("a", "k", false, None), Step::Skip(_)));
        let v = c.finish_poll("a", "k", Ok(reading(1)));
        assert_eq!(v.samples.len(), 1);
        assert!(v.next_in_ms.unwrap() >= 24_000);
        assert!(
            matches!(c.begin_poll("a", "k", false, None), Step::Skip(_)),
            "not before the pause is over"
        );
        c.set_visible("a", "k", false);
        assert!(
            !c.set_visible("a", "k", false).visible,
            "hiding twice does not underflow"
        );
    }

    #[test]
    fn what_the_console_kept_for_a_removed_server_is_gone() {
        let c = ConsoleState::default();
        c.set_visible("a", "k", true);
        c.finish_poll("a", "k", Ok(reading(1)));
        c.pending.issue("a", "d", 0);
        c.pending.issue("b", "d", 0);
        c.set_visible("b", "k", true);
        c.forget_server("a");
        assert!(c.health.lock().unwrap().get("a").is_none() && c.health.lock().unwrap().get("b").is_some());
        assert_eq!((c.pending.open_plans("a"), c.pending.open_plans("b")), (0, 1), "the open uninstall plan of the removed server is gone");
        // a server added later under the same id starts from nothing
        assert!(c.set_visible("a", "k", false).samples.is_empty());
    }

    #[test]
    fn the_audit_is_one_shared_value_and_says_when_it_is_damaged() {
        let d = tempfile::tempdir().unwrap();
        let c = ConsoleState::default();
        let (a, b) = (c.audit(d.path()), c.audit(d.path()));
        assert!(Arc::ptr_eq(&a, &b));
        a.append(1, "update", "big", "to-1", "ok").unwrap();
        assert_eq!(audit_view(&a), AuditView { entries: 1, damaged: None });
        std::fs::write(a.path(), "garbage\n").unwrap();
        assert_eq!(audit_view(&a).damaged.map(|d| d.0), Some(1));
        assert!(a.quarantine_if_damaged(2).unwrap().is_some());
        assert_eq!(audit_view(&a).damaged, None);
    }

    #[test]
    fn two_cards_of_one_server_are_one_visible_server() {
        let c = ConsoleState::default();
        c.set_visible("a", "k", true);
        c.set_visible("a", "k", true);
        assert!(c.set_visible("a", "k", false).visible);
        assert!(!c.set_visible("a", "k", false).visible);
    }

    #[test]
    fn a_login_or_host_key_failure_stops_polling_until_retry() {
        for (kind, code) in [
            (SshErrorKind::Auth, "needs_sign_in"),
            (SshErrorKind::HostKeyChanged, "host_key_changed"),
        ] {
            let c = ConsoleState::default();
            c.set_visible("a", "k", true);
            assert!(matches!(c.begin_poll("a", "k", false, None), Step::Read));
            let v = c.finish_poll("a", "k", Err(ssh_err(kind)));
            assert_eq!(v.stopped, Some(code));
            assert_eq!(v.next_in_ms, None);
            // showing the card again, or asking again, never reads
            c.set_visible("a", "k", true);
            assert!(matches!(c.begin_poll("a", "k", false, None), Step::Skip(_)));
            // Retry does, once
            assert!(matches!(c.begin_poll("a", "k", true, None), Step::Read));
            assert_eq!(c.finish_poll("a", "k", Ok(reading(2))).stopped, None);
        }
    }

    #[test]
    fn a_probe_that_says_the_server_needs_a_person_blocks_the_first_read() {
        let c = ConsoleState::default();
        c.set_visible("a", "k", true);
        let st = ServerStatus {
            error: Some(intely_servers::StatusError {
                code: "auth".into(),
                message: "x".into(),
                hint: None,
            }),
            ..ServerStatus::default()
        };
        assert!(
            matches!(c.begin_poll("a", "k", false, Some(&st)), Step::Skip(v) if v.stopped == Some("needs_sign_in"))
        );
    }

    #[test]
    fn a_retry_on_a_hidden_card_reads_once_and_another_address_drops_the_samples() {
        let c = ConsoleState::default();
        assert!(matches!(c.begin_poll("a", "k", true, None), Step::Read));
        c.finish_poll("a", "k", Ok(reading(1)));
        // the same id at another address is another machine: its samples are gone
        c.set_visible("a", "k2", true);
        assert!(matches!(c.begin_poll("a", "k2", false, None), Step::Read));
        assert_eq!(c.finish_poll("a", "k2", Ok(reading(2))).samples.len(), 1);
    }
}
