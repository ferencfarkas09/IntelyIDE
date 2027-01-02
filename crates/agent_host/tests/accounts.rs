//! A run of another Claude account: which runs may have one, that it is recorded and kept, and that a run never goes on under another login
//! when its account is gone. The store itself is tested next to its code.

mod common;

use common::*;
use intely_agent_core::api::AgentStartRequest;
use intely_agent_host::roles;
use intely_agent_host::accounts::OWN;
use intely_agent_host::{Project, RepoRef, StartOptions};

fn req(repo: &RepoRef, account: Option<&str>) -> AgentStartRequest {
    AgentStartRequest { role: "mock-plain-reply".into(), repo_ids: vec![repo.id.clone()], prompt: "go".into(), account: account.map(str::to_owned), ..Default::default() }
}

#[test]
fn the_account_is_recorded_shown_and_kept_by_a_restart_and_a_resume() {
    let dir = tempfile::tempdir().unwrap();
    let repo = fixture_repo(dir.path());
    let cfg = config(&dir.path().join("data"), sidecar_js());
    let (host, sink) = host_with(cfg.clone());
    let work = host.accounts().create("Work", None).unwrap();
    let s = host.start(req(&repo, Some(&work.id)), std::slice::from_ref(&repo)).expect("start");
    assert_eq!(s.account.as_deref(), Some(work.id.as_str()));
    sink.wait_turn_end(&s.agent_id);
    let plain = host.start(req(&repo, None), std::slice::from_ref(&repo)).expect("start");
    assert_eq!(plain.account, None, "a run that names none has the login of this computer");
    sink.wait_turn_end(&plain.agent_id);
    host.shutdown();

    let (host, sink) = host_with(cfg);
    let listed = host.list().into_iter().find(|r| r.agent_id == s.agent_id).expect("listed after the restart");
    assert_eq!(listed.account.as_deref(), Some(work.id.as_str()));
    let last = sink.of(&s.agent_id).last().map_or(0, |e| e.seq);
    host.send(&s.agent_id, "again").expect("resume");
    sink.wait(&s.agent_id, "the resumed turn", 20, |e| e.seq > last && e.kind.name() == "turn.end");
    host.shutdown();

    // the list lost the account: the run is refused, not continued with the login of this computer
    let data = dir.path().join("data");
    std::fs::write(data.join("accounts/accounts.json"), r#"{"accounts":[]}"#).unwrap();
    let (host, _sink) = host_with(config(&data, sidecar_js()));
    assert_eq!(host.send(&s.agent_id, "and again").unwrap_err().code, "accountUnknown");
    assert_eq!(host.start(req(&repo, Some(&work.id)), std::slice::from_ref(&repo)).unwrap_err().code, "accountUnknown");
    host.shutdown();
}

#[test]
fn a_run_that_names_no_account_works_with_the_one_of_its_project() {
    let dir = tempfile::tempdir().unwrap();
    let repo = fixture_repo(dir.path());
    let other = RepoRef { id: "other".into(), path: dir.path().join("other") };
    let mut cfg = config(&dir.path().join("data"), sidecar_js());
    cfg.workspace = Some(std::sync::Arc::new(|| Some("w1".into())));
    let (host, sink) = host_with(cfg);
    let (work, client) = (host.accounts().create("Work", None).unwrap().id, host.accounts().create("Client", None).unwrap().id);
    host.accounts().assign(Project::Workspace("w1"), Some(&work)).unwrap();
    host.accounts().assign(Project::Repo(&other.path), Some(&client)).unwrap();

    let s = host.start(req(&repo, None), std::slice::from_ref(&repo)).expect("start");
    assert_eq!(s.account.as_ref(), Some(&work), "no dialog was involved: the start itself looks it up");
    sink.wait_turn_end(&s.agent_id);
    let s = host.start(req(&repo, Some(OWN)), std::slice::from_ref(&repo)).expect("start");
    assert_eq!(s.account, None, "the person chose the login of this computer");
    sink.wait_turn_end(&s.agent_id);

    let both = [repo.clone(), other.clone()];
    let of = |asked: Option<&str>, provider: &str, on_server: bool| host.account_for(asked, provider, on_server, &both).map_err(|e| e.code);
    assert_eq!(host.account_for(None, "claude", false, &both[1..]).unwrap().as_ref(), Some(&client));
    assert_eq!(of(None, "claude", false), Err("accountConflict".into()));
    assert_eq!(of(Some(&client), "claude", false), Ok(Some(client.clone())), "a choice settles it");
    assert_eq!((of(None, "codex", false), of(None, "claude", true)), (Ok(None), Ok(None)), "these have a login of their own");
    host.shutdown();
}

#[test]
fn only_a_claude_run_on_this_computer_has_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let repo = fixture_repo(dir.path());
    let (host, _sink) = host_with(config(&dir.path().join("data"), sidecar_js()));
    let work = host.accounts().create("Work", None).unwrap();
    let def = host.find_role("mock-plain-reply", std::slice::from_ref(&repo)).unwrap();
    let on_server = StartOptions { location: Some("srv".into()), ..Default::default() };
    let e = host.start_role_with(&def, req(&repo, Some(&work.id)), std::slice::from_ref(&repo), on_server).unwrap_err();
    assert_eq!(e.code, "accountRemote");
    let mut codex: roles::RoleDef = def.clone();
    codex.provider = "codex".into();
    let e = host.start_role_with(&codex, req(&repo, Some(&work.id)), std::slice::from_ref(&repo), StartOptions::default()).unwrap_err();
    assert!(["accountProvider", "providerDisabled", "providerNotEnabled"].contains(&e.code.as_str()), "{}", e.code);
    assert!(host.list().is_empty(), "nothing was started");
    host.shutdown();
}

#[cfg(unix)]
#[test]
fn removing_an_account_signs_it_out_first_and_keeps_it_when_that_fails() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let repo = fixture_repo(dir.path());
    let claude = dir.path().join("claude");
    let script = |logout: &str| {
        std::fs::write(&claude, format!("#!/bin/sh\n[ \"$2\" = logout ] && {{ {logout}; exit 0; }}\n[ -f \"$CLAUDE_CONFIG_DIR/login\" ] && echo '{{\"loggedIn\":true}}' || echo '{{\"loggedIn\":false}}'\n")).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    script(":");
    let mut cfg = config(&dir.path().join("data"), sidecar_js());
    cfg.claude_bin = Some(claude.clone());
    let (host, sink) = host_with(cfg);
    let work = host.accounts().create("Work", None).unwrap();
    let s = host.start(req(&repo, Some(&work.id)), std::slice::from_ref(&repo)).expect("start");
    sink.wait_turn_end(&s.agent_id);
    let folder = host.accounts().dir(&work.id).unwrap();
    std::fs::write(folder.join("login"), "").unwrap();
    assert!(host.account_status(Some(&work.id)).unwrap().logged_in);
    assert_eq!(host.account_login(&work.id).unwrap(), (claude.clone(), vec!["auth".to_string(), "login".into()], folder.clone()));

    assert_eq!(host.account_remove(&work.id).unwrap_err().code, "accountLogout");
    assert!(folder.is_dir() && host.accounts().list().unwrap().len() == 1, "still there, with its login");

    script("rm -f \"$CLAUDE_CONFIG_DIR/login\"");
    host.account_remove(&work.id).unwrap();
    assert!(!folder.exists() && host.accounts().list().unwrap().is_empty());
    assert!(host.list().iter().any(|r| r.agent_id == s.agent_id), "its runs stay in the list");
    assert_eq!(host.send(&s.agent_id, "again").unwrap_err().code, "accountUnknown");
    host.shutdown();
}
