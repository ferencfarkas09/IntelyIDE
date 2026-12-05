//! A jail allows no connection to a server, whoever asks: the check sits in `Ssh` itself, so the commands of the app, the agent host
//! (probe, sidecar start, git guard upload) and every helper of this crate are covered at once. A fake `ssh` that leaves a mark when it
//! is started proves that nothing was started.

#![cfg(unix)]

use intely_core::jail::Mode;
use intely_servers::{clone_repo_at, find_repos, probe, repo_states_at, server_changes, ServerCfg, Ssh, SshErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

struct Marked {
    _dir: tempfile::TempDir,
    mark: PathBuf,
    bin: PathBuf,
}

/// An `ssh` that only records that it ran (and fails like a refused connection).
fn marked() -> Marked {
    let dir = tempfile::tempdir().unwrap();
    let mark = dir.path().join("ran");
    let bin = dir.path().join("fake-ssh");
    std::fs::write(&bin, format!("#!/bin/sh\n# intely-ssh-test-double\ntouch '{}'\necho 'ssh: connect to host big.example.com port 22: Connection refused' >&2\nexit 255\n", mark.display())).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    Marked { _dir: dir, mark, bin }
}

fn cfg() -> ServerCfg {
    serde_json::from_str(r#"{"id":"a","name":"A","destination":"big.example.com"}"#).unwrap()
}

/// Every way this crate starts `ssh`; each must answer `Jailed` and start nothing.
fn every_entry_point_refuses(ssh: &Ssh, mark: Option<&Path>) {
    let c = cfg();
    let jailed = |what: &str, k: SshErrorKind| assert_eq!(k, SshErrorKind::Jailed, "{what} was not refused by the jail");
    jailed("command", ssh.command(&c, "true").err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    jailed("exec", ssh.exec(&c, "true", Duration::from_secs(5)).err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    jailed("exec_with", ssh.exec_with(&c, "true", b"", Duration::from_secs(5), 1024).err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f"), "x").unwrap();
    jailed("push_tar", ssh.push_tar(&c, dir.path(), &["f"], "~/x", Duration::from_secs(5)).err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    let pw = intely_servers::Password::new(format!("unused-{}", std::process::id())).unwrap();
    jailed("bootstrap_command", ssh.bootstrap_command(&c, "true", &pw).err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    jailed("bootstrap_exec", ssh.bootstrap_exec(&c, "true", &pw, Duration::from_secs(5)).err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    jailed("find_repos", find_repos(ssh, &c).err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    jailed("repo_states_at", repo_states_at(ssh, &c, &[intely_servers::RepoSpec { name: "x".into(), path: "~/work/x".into(), mapped: false }]).err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    jailed("clone_repo_at", clone_repo_at(ssh, &c, "x", "~/work/x", "https://example.com/a/b.git").err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    jailed("server_changes", server_changes(ssh, &c, "~/work/x").err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    jailed("upload_shim", intely_servers::upload_shim(ssh, &c, "/home/u", "agent1", dir.path()).err().map(|e| e.kind).unwrap_or(SshErrorKind::Other));
    // the probe turns every failure into a status; the jail must be the stated reason
    let st = probe(ssh, &c, "1.0.0");
    assert!(!st.reachable);
    assert_eq!(st.error.as_ref().map(|e| e.code.as_str()), Some("jailed"), "{:?}", st.error);
    if let Some(m) = mark {
        assert!(!m.exists(), "ssh was started under a jail");
    }
}

#[test]
fn read_only_refuses_everything_even_with_a_test_double() {
    let m = marked();
    let ssh = Ssh::from_bin(Some(m.bin.clone().into_os_string()), PathBuf::new()).with_jail_mode(Mode::ReadOnly);
    every_entry_point_refuses(&ssh, Some(&m.mark));
}

#[test]
fn the_test_jail_refuses_the_plain_ssh_and_only_a_named_test_double_may_run() {
    // `INTELY_E2E` without `INTELY_SSH_BIN`: the program is the plain `ssh`; nothing may connect to a server
    let plain = Ssh::from_bin(None, PathBuf::new()).with_jail_mode(Mode::E2e);
    every_entry_point_refuses(&plain, None);
    // with a test double named, the double runs (that is how the e2e and the agent host tests work)
    let m = marked();
    let double = Ssh::from_bin(Some(m.bin.clone().into_os_string()), PathBuf::new()).with_jail_mode(Mode::E2e);
    let _ = double.exec(&cfg(), "true", Duration::from_secs(10));
    assert!(m.mark.exists(), "the named test double was not started");
}

#[test]
fn without_a_jail_nothing_changes() {
    let m = marked();
    let ssh = Ssh::from_bin(Some(m.bin.clone().into_os_string()), PathBuf::new()).with_jail_mode(Mode::Off);
    let e = ssh.exec(&cfg(), "true", Duration::from_secs(10)).unwrap_err();
    assert_eq!(e.kind, SshErrorKind::Refused);
    assert!(m.mark.exists());
}
