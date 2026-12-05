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

/// The config's `KnownHostsCommand /bin/true %H` must not survive. Depending on the OpenSSH version `ssh -G` prints `knownhostscommand none` for
/// `-o KnownHostsCommand=none` (older) or prints nothing for an unset command (9.6): both are "off"; the program of the config is not.
fn program_is_off(out: &str) -> bool {
    !out.contains("/bin/true") && !out.lines().any(|l| l.starts_with("knownhostscommand") && !l.trim_end().ends_with(" none"))
}

fn cfg_with(json: &str) -> ServerCfg {
    serde_json::from_str(json).unwrap()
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
    assert!(out.contains("hostkeyalias [host.example.com]:2222\n"), "{out}");
    assert!(program_is_off(&out), "{out}");
    assert!(out.contains("stricthostkeychecking true"), "{out}");
    let port22 = cfg_with(r#"{"id":"a","name":"A","destination":"user@host.example.com","port":22}"#);
    assert!(resolved_for(&ssh, &conf, &port22).contains("hostkeyalias host.example.com\n"));
    // an entry without a port is left to ssh (an alias of the user's config keeps working), but the program is still switched off
    let bare = cfg_with(r#"{"id":"a","name":"A","destination":"user@host.example.com"}"#);
    let out = resolved_for(&ssh, &conf, &bare);
    assert!(program_is_off(&out), "{out}");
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
    // (a real file: `ssh -G` leaves out an `-i` file that does not exist)
    let key_file = dir.path().join("id_ed25519");
    std::fs::write(&key_file, "not a real key\n").unwrap();
    let key_path = key_file.to_string_lossy().into_owned();
    let key = cfg_with(&format!(r#"{{"id":"a","name":"A","destination":"user@host.example.com","port":22,"identityFile":"{key_path}"}}"#));
    let out = resolved_for(&ssh, &conf, &key);
    assert!(out.contains("batchmode yes\n") && out.contains("identitiesonly yes\n"), "{out}");
    assert!(out.contains(&format!("identityfile {}\n", key_path.to_lowercase())), "{out}");
    let pw = cfg_with(r#"{"id":"a","name":"A","destination":"user@host.example.com","port":22,"auth":"password"}"#);
    let out = resolved_for(&ssh, &conf, &pw);
    for want in ["batchmode no\n", "numberofpasswordprompts 1\n", "pubkeyauthentication false\n", "preferredauthentications password,keyboard-interactive\n", "connectionattempts 1\n"] {
        assert!(out.contains(want), "{want} in {out}");
    }
}
