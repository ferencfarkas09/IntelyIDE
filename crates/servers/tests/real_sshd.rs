//! The password login against a REAL `sshd` and the system `ssh` (no fake): what the server really sees. Skipped (with a printed reason) unless
//! `INTELY_TEST_SSHD` names a folder that holds the throw-away setup below; nothing here runs in the usual test runs.
//!
//! Setup (a sandbox, as root): a user `INTELY_TEST_SSHD_USER` with the password `INTELY_TEST_SSHD_PASSWORD`; in the folder `hostkey.pub`, and two
//! `sshd` (`UsePAM yes`, `LogLevel VERBOSE`) logging with `-E`: `sshd.log` on port 2299 (password and keyboard-interactive) and `sshd_kbd.log` on
//! port 2298 (keyboard-interactive only: `PasswordAuthentication no`, the way a PAM or challenge-response server looks).

#![cfg(unix)]

use intely_servers::{AuthMode, Credentials, Password, ServerCfg, Ssh};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug)]
struct Creds {
    password: Mutex<Option<String>>,
    flagged: Mutex<bool>,
}

impl Credentials for Creds {
    fn password(&self, _: &str) -> Result<Option<Password>, String> {
        self.password.lock().unwrap().clone().map(|p| Password::new(p).map_err(|e| e.to_string())).transpose()
    }
    fn needs_sign_in(&self, _: &str) -> bool {
        *self.flagged.lock().unwrap()
    }
    fn set_needs_sign_in(&self, _: &str, needed: bool) {
        *self.flagged.lock().unwrap() = needed;
    }
}

struct Setup {
    dir: PathBuf,
    user: String,
    password: String,
}

fn setup() -> Option<Setup> {
    let Some(dir) = std::env::var_os("INTELY_TEST_SSHD") else {
        eprintln!("skipped: INTELY_TEST_SSHD is not set (see the header of this file)");
        return None;
    };
    Some(Setup {
        dir: PathBuf::from(dir),
        user: std::env::var("INTELY_TEST_SSHD_USER").unwrap_or_else(|_| "tuser".into()),
        password: std::env::var("INTELY_TEST_SSHD_PASSWORD").expect("INTELY_TEST_SSHD_PASSWORD"),
    })
}

fn log_lines(dir: &Path, name: &str) -> usize {
    std::fs::read_to_string(dir.join(name)).map(|t| t.lines().count()).unwrap_or(0)
}

/// What the server logged since line `from`: the failed authentication lines.
fn failures_since(dir: &Path, name: &str, from: usize) -> Vec<String> {
    std::fs::read_to_string(dir.join(name))
        .unwrap_or_default()
        .lines()
        .skip(from)
        .filter(|l| l.contains("Failed ") || l.contains("authentication failure"))
        .map(str::to_string)
        .collect()
}

struct Rig {
    ssh: Ssh,
    creds: Arc<Creds>,
    cfg: ServerCfg,
    _tmp: tempfile::TempDir,
}

fn rig(s: &Setup, port: u16, password: &str) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let key = std::fs::read_to_string(s.dir.join("hostkey.pub")).unwrap();
    let mut parts = key.split_whitespace();
    let (ty, b64) = (parts.next().unwrap(), parts.next().unwrap());
    let known = tmp.path().join("known_hosts");
    std::fs::write(&known, format!("[127.0.0.1]:{port} {ty} {b64}\n")).unwrap();
    let creds = Arc::new(Creds { password: Mutex::new(Some(password.to_string())), flagged: Mutex::new(false) });
    let control = intely_servers::private_control_dir(&[PathBuf::from(format!("/tmp/intely-test-ctl-{}", std::process::id()))]).expect("a private control folder");
    let askpass = intely_servers::auth::private_root(&tmp.path().join("ap")).unwrap();
    let ssh = Ssh::from_bin(None, &control).with_known_hosts(&known).unwrap().with_credentials(creds.clone(), askpass);
    let cfg: ServerCfg = serde_json::from_value(serde_json::json!({
        "id": "real", "name": "real", "destination": format!("{}@127.0.0.1", s.user), "port": port, "auth": "password"
    }))
    .unwrap();
    assert_eq!(cfg.auth, AuthMode::Password);
    Rig { ssh, creds, cfg, _tmp: tmp }
}

#[test]
fn the_right_password_signs_in_with_password_and_keyboard_interactive_servers() {
    let Some(s) = setup() else { return };
    for (port, log) in [(2299u16, "sshd.log"), (2298, "sshd_kbd.log")] {
        let before = log_lines(&s.dir, log);
        let r = rig(&s, port, &s.password);
        let out = r.ssh.exec(&r.cfg, "echo hello-from-sshd\n", Duration::from_secs(30)).unwrap_or_else(|e| panic!("port {port}: {e:?}"));
        assert!(out.stdout_text().contains("hello-from-sshd"), "port {port}");
        assert!(!r.creds.needs_sign_in("real"), "port {port}");
        assert!(failures_since(&s.dir, log, before).is_empty(), "no failed attempt on port {port}: {:?}", failures_since(&s.dir, log, before));
    }
}

#[test]
fn a_wrong_password_is_one_attempt_and_sets_needs_sign_in() {
    let Some(s) = setup() else { return };
    for (port, log) in [(2299u16, "sshd.log"), (2298, "sshd_kbd.log")] {
        let before = log_lines(&s.dir, log);
        let r = rig(&s, port, "definitely not the password");
        let e = r.ssh.exec(&r.cfg, "true\n", Duration::from_secs(30)).unwrap_err();
        assert_eq!(e.kind, intely_servers::SshErrorKind::Auth, "port {port}: {e:?}");
        assert!(r.creds.needs_sign_in("real"));
        // nothing connects again
        let again = r.ssh.exec(&r.cfg, "true\n", Duration::from_secs(30)).unwrap_err();
        assert_eq!(again.kind, intely_servers::SshErrorKind::NeedsSignIn);
        std::thread::sleep(Duration::from_millis(500));
        let failed = failures_since(&s.dir, log, before);
        eprintln!("port {port}: the server logged {} failed authentication line(s): {failed:#?}", failed.len());
        // one wrong password costs the server ONE failed login: the method the server offers, tried once
        assert_eq!(failed.len(), 1, "port {port}: {failed:?}");
    }
}
