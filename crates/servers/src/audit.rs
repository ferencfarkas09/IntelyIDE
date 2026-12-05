//! `servers-audit.jsonl`: a small append-only, hash-chained record of the changes the IDE makes to a server's own folders (update, rollback,
//! uninstall). It lives in the app's data folder on THIS machine, never on the server.
//!
//! Each line holds the time, the event, the server id, a detail slug, the outcome, the hash of the previous line and its own hash (sha256
//! over all fields, each length-prefixed). There is no field that can hold output, a path of the server or a name typed by a person, and
//! every text field is re-validated on write. A destructive step writes a `started` line BEFORE it runs, so an operation without a record does
//! not run (if the line cannot be written, the operation is refused); the end of the operation adds `ok`, `failed:<code>` or `cancelled`.
//!
//! The chain is tamper-EVIDENT, not tamper-proof: whoever can write the file can rewrite all of it. [`Audit::verify`] shows an edit in
//! the middle, a removed line in the middle or a swapped order. A damaged log is not continued silently: appends are refused until
//! [`Audit::quarantine`] keeps it aside and starts a new chain.

use crate::stream::clean_line;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const FILE: &str = "servers-audit.jsonl";
/// `prev` of the first entry.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

pub mod event {
    pub const UPDATE: &str = "update";
    pub const ROLLBACK: &str = "rollback";
    pub const UNINSTALL: &str = "uninstall";
    /// The first line of a chain that replaced a damaged one.
    pub const AUDIT_RESET: &str = "auditReset";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub seq: u64,
    pub ts: u64,
    pub event: String,
    pub server: String,
    pub detail: String,
    pub outcome: String,
    pub prev: String,
    pub hash: String,
}

/// Where a chain stops being valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    /// 1-based line.
    pub line: usize,
    pub why: &'static str,
}

#[derive(Debug)]
pub enum AuditError {
    Io(std::io::Error),
    /// The log is damaged; nothing is appended until it is quarantined.
    Damaged(Broken),
}

impl std::fmt::Display for AuditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "the audit log cannot be written: {e}"),
            Self::Damaged(b) => write!(
                f,
                "the record of changes to servers is damaged at line {} ({}), so updates, rollbacks and uninstalls are paused. In the Servers console, choose \u{201c}Set aside the damaged log\u{201d}: the old file is kept and a new record starts",
                b.line, b.why
            ),
        }
    }
}
impl std::error::Error for AuditError {}

/// The text itself when it is a plain slug, `invalid` otherwise: a hostile or accidental value is never written in part.
fn slug(s: &str, extra: &[char], max: usize) -> String {
    if !s.is_empty()
        && s.len() <= max
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
        && clean_line(s.as_bytes(), max) == s
    {
        s.to_owned()
    } else {
        "invalid".to_owned()
    }
}

fn chain_hash(e: &Entry) -> String {
    let mut h = Sha256::new();
    for part in [
        e.prev.as_str(),
        &e.seq.to_string(),
        &e.ts.to_string(),
        &e.event,
        &e.server,
        &e.detail,
        &e.outcome,
    ] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// One mutex per audit file for the whole process: however many [`Audit`] values name the same file (a command that makes its own, a test), they
/// queue on the same lock. Across processes (two IDE windows, an old and a new version) the file lock in [`Guard`] does the same.
fn process_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: Mutex<Option<HashMap<PathBuf, Arc<Mutex<()>>>>> = Mutex::new(None);
    let mut m = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    m.get_or_insert_with(HashMap::new)
        .entry(path.to_path_buf())
        .or_default()
        .clone()
}

/// The OS-level advisory lock on `<file>.lock`, held while the log is read, checked and appended to. Released when dropped (or when the
/// process ends). Where the OS has no `flock` (Windows) the process mutex is all there is.
struct Guard {
    _file: Option<fs::File>,
}

impl Guard {
    fn take(path: &Path) -> std::io::Result<Self> {
        let lock = path.with_file_name(format!("{FILE}.lock"));
        let file = intely_core::sys::open_mode(fs::OpenOptions::new().create(true).append(true), 0o600).open(&lock)?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            loop {
                // SAFETY: the descriptor is open and owned by `file` for the whole call
                if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
                    break;
                }
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
        Ok(Self { _file: Some(file) })
    }
}

pub struct Audit {
    path: PathBuf,
    write: Arc<Mutex<()>>,
}

impl Audit {
    /// `dir` is the app data folder. Nothing is created here.
    pub fn new(dir: &Path) -> Self {
        let path = dir.join(FILE);
        Self {
            write: process_lock(&path),
            path,
        }
    }

    /// Runs `f` with the log to itself: the process mutex, then the file lock.
    fn exclusive<R>(&self, f: impl FnOnce() -> Result<R, AuditError>) -> Result<R, AuditError> {
        let _g = self.write.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = self.path.parent() {
            let mut b = fs::DirBuilder::new();
            b.recursive(true);
            intely_core::sys::dir_mode(&mut b, 0o700);
            b.create(dir).map_err(AuditError::Io)?;
        }
        let _os = Guard::take(&self.path).map_err(AuditError::Io)?;
        f()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn read(&self) -> Vec<Entry> {
        fs::read_to_string(&self.path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    fn check(text: &str) -> Result<Vec<Entry>, Broken> {
        let (mut prev, mut out) = (GENESIS.to_owned(), Vec::new());
        for (i, l) in text.lines().enumerate() {
            let e: Entry = serde_json::from_str(l).map_err(|_| Broken {
                line: i + 1,
                why: "not an entry",
            })?;
            if e.seq != out.len() as u64 + 1 {
                return Err(Broken {
                    line: i + 1,
                    why: "sequence",
                });
            }
            if e.prev != prev {
                return Err(Broken {
                    line: i + 1,
                    why: "link",
                });
            }
            if e.hash != chain_hash(&e) {
                return Err(Broken {
                    line: i + 1,
                    why: "hash",
                });
            }
            prev = e.hash.clone();
            out.push(e);
        }
        Ok(out)
    }

    fn text(&self) -> Result<String, Broken> {
        match fs::read_to_string(&self.path) {
            Ok(t) => Ok(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(_) => Err(Broken {
                line: 0,
                why: "unreadable",
            }),
        }
    }

    /// `Ok(n)` entries when the whole file is a valid chain (a missing file is a valid empty one), else the first broken line.
    pub fn verify(&self) -> Result<usize, Broken> {
        Self::check(&self.text()?).map(|v| v.len())
    }

    /// Appends one entry. `outcome` is `started`, `ok`, `cancelled` or `failed:<code>`; `detail` is a slug (`items-intely-sdk`).
    pub fn append(
        &self,
        ts: u64,
        event: &str,
        server: &str,
        detail: &str,
        outcome: &str,
    ) -> Result<Entry, AuditError> {
        self.exclusive(|| self.append_locked(ts, event, server, detail, outcome))
    }

    fn append_locked(
        &self,
        ts: u64,
        event: &str,
        server: &str,
        detail: &str,
        outcome: &str,
    ) -> Result<Entry, AuditError> {
        let entries =
            Self::check(&self.text().map_err(AuditError::Damaged)?).map_err(AuditError::Damaged)?;
        let mut e = Entry {
            seq: entries.len() as u64 + 1,
            ts,
            event: slug(event, &[], 24),
            server: slug(server, &['-'], 32),
            detail: slug(detail, &['-', '_', '.', ','], 120),
            outcome: slug(outcome, &['-', '_', ':'], 40),
            prev: entries
                .last()
                .map_or_else(|| GENESIS.to_owned(), |l| l.hash.clone()),
            hash: String::new(),
        };
        e.hash = chain_hash(&e);
        let mut line =
            serde_json::to_string(&e).map_err(|x| AuditError::Io(std::io::Error::other(x)))?;
        line.push('\n');
        let mut f =
            intely_core::sys::open_mode(fs::OpenOptions::new().create(true).append(true), 0o600)
                .open(&self.path)
                .map_err(AuditError::Io)?;
        f.write_all(line.as_bytes()).map_err(AuditError::Io)?;
        f.sync_all().map_err(AuditError::Io)?;
        Ok(e)
    }

    /// Keeps a damaged log aside, untouched, and starts a new chain whose first line says so. Refused (`Ok(None)`) when the log is not damaged:
    /// a healthy record is never set aside.
    pub fn quarantine_if_damaged(&self, ts: u64) -> Result<Option<PathBuf>, AuditError> {
        self.exclusive(|| {
            // a log that cannot be read (not UTF-8, no permission) is a damaged one: it is the case this button is for
            if self.text().is_ok_and(|t| Self::check(&t).is_ok()) {
                return Ok(None);
            }
            self.set_aside(ts).map(Some)
        })
    }

    /// Keeps a log aside, untouched, and starts a new chain whose first line says so.
    pub fn quarantine(&self, ts: u64) -> Result<PathBuf, AuditError> {
        self.exclusive(|| self.set_aside(ts))
    }

    fn set_aside(&self, ts: u64) -> Result<PathBuf, AuditError> {
        let mut aside = self.path.with_file_name(format!("{FILE}.damaged-{ts}"));
        let mut n = 1;
        while aside.exists() {
            aside = self.path.with_file_name(format!("{FILE}.damaged-{ts}-{n}"));
            n += 1;
        }
        if self.path.exists() {
            fs::rename(&self.path, &aside).map_err(AuditError::Io)?;
        }
        self.append_locked(ts, event::AUDIT_RESET, "none", "new-chain", "ok")?;
        Ok(aside)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_chain_and_verify() {
        let d = tempfile::tempdir().unwrap();
        let a = Audit::new(d.path());
        assert_eq!(a.verify(), Ok(0));
        let e1 = a
            .append(1, event::UNINSTALL, "big", "items-intely", "started")
            .unwrap();
        let e2 = a
            .append(2, event::UNINSTALL, "big", "items-intely", "ok")
            .unwrap();
        assert_eq!((e1.seq, e2.seq), (1, 2));
        assert_eq!(e1.prev, GENESIS);
        assert_eq!(e2.prev, e1.hash);
        assert_eq!(a.verify(), Ok(2));
        assert_eq!(a.read().len(), 2);
    }

    #[test]
    fn an_edit_a_removed_middle_line_or_a_swap_is_seen_and_blocks_appends() {
        let d = tempfile::tempdir().unwrap();
        let a = Audit::new(d.path());
        for i in 0..4 {
            a.append(i, event::UPDATE, "big", "v1", "ok").unwrap();
        }
        let good = fs::read_to_string(a.path()).unwrap();
        let lines: Vec<&str> = good.lines().collect();
        let cases: Vec<(String, usize)> = vec![
            (good.replacen("\"ok\"", "\"cancelled\"", 1), 1),
            ([lines[0], lines[2], lines[3]].join("\n") + "\n", 2),
            (
                [lines[0], lines[2], lines[1], lines[3]].join("\n") + "\n",
                2,
            ),
        ];
        for (text, line) in cases {
            fs::write(a.path(), &text).unwrap();
            assert_eq!(a.verify().unwrap_err().line, line, "{text}");
            assert!(matches!(
                a.append(9, event::UPDATE, "big", "v1", "ok"),
                Err(AuditError::Damaged(_))
            ));
        }
        let aside = a.quarantine(10).unwrap();
        assert!(aside.exists());
        assert_eq!(a.verify(), Ok(1));
        assert_eq!(a.read()[0].event, event::AUDIT_RESET);
        a.append(11, event::UPDATE, "big", "v1", "ok").unwrap();
        assert_eq!(a.verify(), Ok(2));
    }

    #[test]
    fn hostile_text_is_never_written() {
        let d = tempfile::tempdir().unwrap();
        let a = Audit::new(d.path());
        let e = a
            .append(
                1,
                "uninstall\n{\"x\":1}",
                "../../etc",
                "a b",
                "ok; rm -rf /",
            )
            .unwrap();
        assert_eq!(
            (
                e.event.as_str(),
                e.server.as_str(),
                e.detail.as_str(),
                e.outcome.as_str()
            ),
            ("invalid", "invalid", "invalid", "invalid")
        );
        assert_eq!(fs::read_to_string(a.path()).unwrap().lines().count(), 1);
        assert_eq!(a.verify(), Ok(1));
    }
    #[test]
    fn many_threads_and_many_audit_values_on_one_file_keep_one_chain() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().to_path_buf();
        let hs: Vec<_> = (0..8)
            .map(|t| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    // each command makes its own `Audit`, like the Tauri commands did
                    for i in 0..10 {
                        let a = Audit::new(&dir);
                        a.append(i, event::UPDATE, &format!("s{t}"), "to-1", "started").unwrap();
                        a.append(i, event::UPDATE, &format!("s{t}"), "to-1", "ok").unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let a = Audit::new(&dir);
        assert_eq!(a.verify(), Ok(160));
        assert_eq!(a.read().len(), 160);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_lock_holds_back_another_writer_even_without_the_process_mutex() {
        use std::os::unix::io::AsRawFd;
        let d = tempfile::tempdir().unwrap();
        let a = Audit::new(d.path());
        a.append(1, event::UPDATE, "big", "v1", "ok").unwrap();
        // another process would hold the file lock like this
        let lock = fs::OpenOptions::new().create(true).append(true).open(d.path().join(format!("{FILE}.lock"))).unwrap();
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
        let dir = d.path().to_path_buf();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (d2, flag) = (dir.clone(), done.clone());
        let h = std::thread::spawn(move || {
            Audit::new(&d2).append(2, event::UPDATE, "big", "v1", "ok").unwrap();
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!done.load(std::sync::atomic::Ordering::SeqCst), "it wrote while another holder had the lock");
        assert_eq!(a.read().len(), 1);
        drop(lock);
        h.join().unwrap();
        assert_eq!(a.verify(), Ok(2));
    }

    #[test]
    fn a_damaged_log_says_what_to_do_and_is_only_set_aside_when_it_is_damaged() {
        let d = tempfile::tempdir().unwrap();
        let a = Audit::new(d.path());
        a.append(1, event::UPDATE, "big", "v1", "ok").unwrap();
        // a healthy log is not set aside
        assert!(a.quarantine_if_damaged(5).unwrap().is_none());
        assert_eq!(a.verify(), Ok(1));
        let good = fs::read_to_string(a.path()).unwrap();
        fs::write(a.path(), good.replacen("\"ok\"", "\"cancelled\"", 1)).unwrap();
        let msg = a.append(2, event::UPDATE, "big", "v1", "ok").unwrap_err().to_string();
        assert!(msg.contains("damaged") && msg.contains("Set aside the damaged log"), "{msg}");
        let aside = a.quarantine_if_damaged(6).unwrap().expect("damaged");
        assert!(aside.exists() && fs::read_to_string(&aside).unwrap().contains("cancelled"), "the old file is kept as it was");
        assert_eq!(a.verify(), Ok(1));
        a.append(7, event::UPDATE, "big", "v1", "ok").unwrap();
        assert_eq!(a.verify(), Ok(2));
        // a second set-aside in the same second does not overwrite the first
        fs::write(a.path(), "garbage\n").unwrap();
        let again = a.quarantine_if_damaged(6).unwrap().unwrap();
        assert_ne!(again, aside);
        assert!(aside.exists() && again.exists());
    }

    #[test]
    fn a_log_that_is_not_utf8_is_damaged_and_can_be_set_aside() {
        let d = tempfile::tempdir().unwrap();
        let a = Audit::new(d.path());
        a.append(1, event::UPDATE, "big", "v1", "ok").unwrap();
        let bytes = [b'{', 0xff, 0xfe, b'\n'];
        fs::write(a.path(), bytes).unwrap();
        assert!(a.append(2, event::UPDATE, "big", "v1", "ok").is_err());
        let aside = a
            .quarantine_if_damaged(9)
            .unwrap()
            .expect("an unreadable log is a damaged one");
        assert_eq!(
            fs::read(&aside).unwrap(),
            bytes,
            "the old file is kept as it was"
        );
        assert_eq!(a.verify(), Ok(1));
        a.append(10, event::UPDATE, "big", "v1", "ok").unwrap();
    }
}
