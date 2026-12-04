//! The jail as the app really reads it: `Jail::global()` from the process environment (`INTELY_READONLY`, `INTELY_E2E`, `INTELY_SSH_BIN`), not a
//! mode a test passes in. The global is read once per process, so this file has ONE test that sets the variables first and then walks every case.

#![cfg(unix)]

use intely_servers::{ServerCfg, Ssh, SshErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

fn cfg() -> ServerCfg {
    serde_json::from_str(r#"{"id":"a","name":"A","destination":"big.example.com"}"#).unwrap()
}

fn double(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn the_global_jail_from_the_environment_decides_what_may_start() {
    // (outside the jail's fixture root, which is the system temp folder: the build's own scratch folder)
    let outside = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let mark = outside.path().join("ran");
    let body = |marker: bool| format!("#!/bin/sh\n{}touch '{}'\necho 'ssh: connect to host x port 22: Connection refused' >&2\nexit 255\n", if marker { "# intely-ssh-test-double\n" } else { "" }, mark.display());
    let marked = double(outside.path(), "marked-ssh", &body(true));
    let plain = double(outside.path(), "plain-ssh", &body(false));
    // SAFETY-NOTE: this is the only test of this binary; nothing reads the environment concurrently.
    std::env::set_var("INTELY_E2E", "1");
    std::env::remove_var("INTELY_READONLY");

    let run = |bin: &std::path::Path| {
        let ssh = Ssh::from_bin(Some(bin.as_os_str().to_owned()), PathBuf::new());
        let e = ssh.exec(&cfg(), "true", Duration::from_secs(10)).unwrap_err();
        e.kind
    };
    // no INTELY_SSH_BIN: the plain `ssh` is a program name, not a double
    let none = Ssh::from_bin(None, PathBuf::new());
    assert_eq!(none.exec(&cfg(), "true", Duration::from_secs(5)).unwrap_err().kind, SshErrorKind::Jailed);
    // a file that is not under the fixture root and has no marker is refused, even though it is not named `ssh`
    assert_eq!(run(&plain), SshErrorKind::Jailed);
    assert!(!mark.exists());
    // an absolute path to the real thing, or a made-up name, is refused too
    assert_eq!(run(std::path::Path::new("/usr/bin/ssh")), SshErrorKind::Jailed);
    assert_eq!(run(std::path::Path::new("definitely-not-ssh")), SshErrorKind::Jailed);
    // a marked double runs
    assert_eq!(run(&marked), SshErrorKind::Refused);
    assert!(mark.exists(), "the marked double was not started");
    // a file under the fixture root (the temp folder of the jail) runs without a marker
    let inside = tempfile::tempdir_in(std::env::temp_dir()).unwrap();
    let under = double(inside.path(), "fixture-ssh", &body(false));
    let _ = std::fs::remove_file(&mark);
    let jail = intely_core::jail::Jail::global();
    if jail.in_fixture(&under) {
        assert_eq!(run(&under), SshErrorKind::Refused);
        assert!(mark.exists());
    }
}
