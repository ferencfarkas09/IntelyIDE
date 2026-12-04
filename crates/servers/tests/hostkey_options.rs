//! The host-key options of `Ssh::base_args`, read back by the real `ssh -G` (it only prints the resolved configuration: no connection).
//! Skipped when no `ssh` is installed.

#![cfg(unix)]

use intely_servers::{ServerCfg, Ssh};
use std::process::Command;

fn have_ssh() -> bool {
    Command::new("ssh").arg("-V").output().is_ok()
}

fn cfg() -> ServerCfg {
    serde_json::from_str(r#"{"id":"a","name":"A","destination":"user@host.example.com"}"#).unwrap()
}

fn resolved(ssh: &Ssh, config: &std::path::Path) -> String {
    let mut c = Command::new("ssh");
    c.arg("-G")
        .arg("-F")
        .arg(config)
        .args(ssh.base_args(&cfg()));
    String::from_utf8_lossy(&c.output().unwrap().stdout).to_lowercase()
}

#[test]
fn a_permissive_ssh_config_cannot_loosen_the_host_key_rules() {
    if !have_ssh() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let conf = dir.path().join("config");
    // what a careless `Host *` block of a user's own config may say
    std::fs::write(
        &conf,
        "Host *\n  StrictHostKeyChecking no\n  UpdateHostKeys yes\n  UserKnownHostsFile /dev/null\n  GlobalKnownHostsFile /dev/null\n  VerifyHostKeyDNS yes\n  CheckHostIP yes\n  ForwardAgent yes\n",
    )
    .unwrap();
    // a state folder with a space and ssh token characters: they must reach ssh as plain text
    let app = dir.path().join("data dir %d %x/servers_known_hosts");
    let out = resolved(&Ssh::from_bin(None, "").with_known_hosts(&app).unwrap(), &conf);
    assert!(out.contains("stricthostkeychecking true"), "{out}");
    assert!(out.contains("updatehostkeys false"), "{out}");
    assert!(out.contains("forwardagent no"), "{out}");
    assert!(out.contains("verifyhostkeydns false"), "{out}");
    assert!(out.contains("checkhostip no") || out.contains("checkhostip false"), "{out}");
    // the system-wide file is read from its usual place only; no config line moves it
    assert!(out.contains("globalknownhostsfile /etc/ssh/ssh_known_hosts\n"), "{out}");
    // both files, the app's first (a path with a space stays one file); the user's own file keeps existing servers working
    let line = out
        .lines()
        .find(|l| l.starts_with("userknownhostsfile"))
        .unwrap();
    let want = format!(
        "userknownhostsfile {} ",
        app.to_string_lossy().to_lowercase()
    );
    assert!(line.starts_with(&want), "{line}");
    assert!(line.ends_with("/.ssh/known_hosts"), "{line}");
    assert!(!line.contains("/dev/null"), "{line}");
}

#[test]
fn without_an_app_file_only_the_users_own_file_is_read() {
    if !have_ssh() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let conf = dir.path().join("config");
    std::fs::write(&conf, "").unwrap();
    let out = resolved(&Ssh::from_bin(None, ""), &conf);
    let line = out
        .lines()
        .find(|l| l.starts_with("userknownhostsfile"))
        .unwrap();
    assert!(
        line.ends_with("/.ssh/known_hosts") && line.matches(' ').count() == 1,
        "{line}"
    );
}
