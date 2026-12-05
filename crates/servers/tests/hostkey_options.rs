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
    assert!(out.contains("stricthostkeychecking true"), "{}", relevant(&out));
    assert!(out.contains("updatehostkeys false"), "{}", relevant(&out));
    assert!(out.contains("forwardagent no"), "{}", relevant(&out));
    assert!(out.contains("verifyhostkeydns false"), "{}", relevant(&out));
    assert!(out.contains("checkhostip no") || out.contains("checkhostip false"), "{}", relevant(&out));
    // the system-wide file is read from its usual place only; no config line moves it
    assert!(out.contains("globalknownhostsfile /etc/ssh/ssh_known_hosts\n"), "{}", relevant(&out));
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

fn cfg_with(json: &str) -> ServerCfg {
    serde_json::from_str(json).unwrap()
}

/// The lines of an `ssh -G` output that matter to a failing assertion (a CI log shows little of a long message).
fn relevant(out: &str) -> String {
    out.lines().filter(|l| ["known", "identit", "alias", "auth", "password", "batch", "strict", "attempts"].iter().any(|k| l.contains(k))).collect::<Vec<_>>().join(" | ")
}

fn resolved_for(ssh: &Ssh, config: &std::path::Path, cfg: &ServerCfg) -> String {
    let mut c = Command::new("ssh");
    c.arg("-G").arg("-F").arg(config).args(ssh.base_args(cfg));
    String::from_utf8_lossy(&c.output().unwrap().stdout).to_lowercase()
}

#[test]
fn a_config_cannot_move_the_host_key_lookup_or_add_a_program_that_vouches_for_keys() {
    if !have_ssh() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let conf = dir.path().join("config");
    // a careless or hostile `Host *` block: a shared alias for every server, and a program that answers host key questions
    std::fs::write(&conf, "Host *\n  HostKeyAlias shared-alias\n  KnownHostsCommand /bin/true %H\n  StrictHostKeyChecking no\n").unwrap();
    let ssh = Ssh::from_bin(None, "");
    // an entry with a port is looked up under exactly the name the wizard saved the key under
    let with_port = cfg_with(r#"{"id":"a","name":"A","destination":"user@Host.Example.com","port":2222}"#);
    let out = resolved_for(&ssh, &conf, &with_port);
    assert!(out.contains("hostkeyalias [host.example.com]:2222\n"), "{}", relevant(&out));
    // (`none` may be printed or left out; what must not be there is the program of the config)
    assert!(!out.contains("/bin/true"), "{}", relevant(&out));
    assert!(out.contains("stricthostkeychecking true"), "{}", relevant(&out));
    let port22 = cfg_with(r#"{"id":"a","name":"A","destination":"user@host.example.com","port":22}"#);
    assert!(resolved_for(&ssh, &conf, &port22).contains("hostkeyalias host.example.com\n"));
    // an entry without a port is left to ssh (an alias of the user's config keeps working), but the program is still switched off
    let bare = cfg_with(r#"{"id":"a","name":"A","destination":"user@host.example.com"}"#);
    let out = resolved_for(&ssh, &conf, &bare);
    assert!(!out.contains("/bin/true"), "{}", relevant(&out));
}

#[test]
fn the_login_options_follow_the_servers_auth() {
    if !have_ssh() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let conf = dir.path().join("config");
    std::fs::write(&conf, "Host *\n  BatchMode no\n  IdentityFile ~/.ssh/other\n  PasswordAuthentication yes\n").unwrap();
    let ssh = Ssh::from_bin(None, "");
    let key = cfg_with(r#"{"id":"a","name":"A","destination":"user@host.example.com","port":22,"identityFile":"/state/servers_keys/a/id_ed25519"}"#);
    let out = resolved_for(&ssh, &conf, &key);
    assert!(out.contains("batchmode yes\n") && out.contains("identitiesonly yes\n"), "{}", relevant(&out));
    assert!(out.contains("/state/servers_keys/a/id_ed25519"), "{}", relevant(&out));
    let pw = cfg_with(r#"{"id":"a","name":"A","destination":"user@host.example.com","port":22,"auth":"password"}"#);
    let out = resolved_for(&ssh, &conf, &pw);
    for want in ["batchmode no\n", "numberofpasswordprompts 1\n", "pubkeyauthentication false\n", "preferredauthentications password,keyboard-interactive\n", "connectionattempts 1\n"] {
        assert!(out.contains(want), "{want} in {}", relevant(&out));
    }
}
