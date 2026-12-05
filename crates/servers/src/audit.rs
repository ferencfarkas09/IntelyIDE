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
use std::path::{Path, PathBuf};
use std::sync::Mutex;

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
            Self::Damaged(b) => {
                write!(f, "the audit log is damaged at line {} ({})", b.line, b.why)
            }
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

pub struct Audit {
    path: PathBuf,
    write: Mutex<()>,
}

impl Audit {
    /// `dir` is the app data folder. Nothing is created here.
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(FILE),
            write: Mutex::new(()),
        }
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
        let _g = self.write.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = self.path.parent() {
            let mut b = fs::DirBuilder::new();
            b.recursive(true);
            intely_core::sys::dir_mode(&mut b, 0o700);
            b.create(dir).map_err(AuditError::Io)?;
        }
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

    /// Keeps a damaged log aside, untouched, and starts a new chain whose first line says so.
    pub fn quarantine(&self, ts: u64) -> Result<PathBuf, AuditError> {
        let _g = self.write.lock().unwrap_or_else(|e| e.into_inner());
        let aside = self.path.with_file_name(format!("{FILE}.damaged-{ts}"));
        if self.path.exists() {
            fs::rename(&self.path, &aside).map_err(AuditError::Io)?;
        }
        drop(_g);
        self.append(ts, event::AUDIT_RESET, "none", "new-chain", "ok")?;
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
}
