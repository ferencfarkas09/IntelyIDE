//! The password path and the management steps against the fake `ssh` and the fake OpenSSH tools (see `testkit`). The properties that matter:
//! one attempt, never retried, "Needs sign-in" stops every ssh, and the literal password is in no argument, environment, log, output or error.

use crate::auth::{password_key, AskpassSession, Credentials, Password, PasswordVault, SignInFlags, VaultCredentials};
use crate::cfg::{AuthMode, ServerCfg};
use crate::signin::{self, Ctx, ServerState, SystemRunner};
use crate::ssh::{SshErrorKind, TEST_DOUBLE_MARKER};
use crate::testkit::*;
use intely_core::jail::{Jail, Mode};
use intely_ssh_trust::Tools;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Test passwords are made at run time: a literal that reaches a password is a hard-coded credential to a code scanner, and a fixed one is a
/// worse test (a leak of a constant could be a coincidence). The shape has a space and a symbol on purpose (askpass, masking, percent-encoding).
fn secret(tag: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(7);
    format!("{tag} &{:x}{:x}!", t, N.fetch_add(1, Ordering::Relaxed) + u64::from(std::process::id()))
}

/// The password of the test run (the same value on every call of one run).
fn the_pw() -> &'static str {
    static P: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    P.get_or_init(|| secret("Tr0ub4dor"))
}

#[derive(Default)]
struct MemVault(Mutex<HashMap<String, String>>);

impl PasswordVault for MemVault {
    fn get(&self, key: &str) -> Result<Option<Password>, String> {
        self.0.lock().unwrap().get(key).map(|v| Password::new(v.clone()).map_err(|e| e.to_string())).transpose()
    }
    fn set(&self, key: &str, v: &Password) -> Result<(), String> {
        self.0.lock().unwrap().insert(key.into(), v.expose().into());
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
    fn has(&self, key: &str) -> Result<bool, String> {
        Ok(self.0.lock().unwrap().contains_key(key))
    }
}

struct Rig {
    f: Fake,
    creds: Arc<VaultCredentials>,
    vault: Arc<MemVault>,
    flags_file: PathBuf,
    askpass_root: PathBuf,
    cfg: ServerCfg,
}

fn rig(stored: Option<&str>) -> Rig {
    let mut f = Fake::new();
    let vault = Arc::new(MemVault::default());
    if let Some(p) = stored {
        vault.set(&password_key("big"), &Password::new(p).unwrap()).unwrap();
    }
    let flags_file = f.root.join("signin.txt");
    let creds = Arc::new(VaultCredentials::new(vault.clone(), Arc::new(SignInFlags::persisted(&flags_file))));
    let askpass_root = crate::auth::private_root(&f.root.join("askpass")).unwrap();
    f.ssh = f.ssh.clone().with_credentials(creds.clone(), &askpass_root);
    let cfg = ServerCfg { auth: AuthMode::Password, destination: "dev@big.example.com".into(), port: Some(22), ..test_cfg() };
    f.require_password(the_pw());
    Rig { f, creds, vault, flags_file, askpass_root, cfg }
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// No file below the fake's folder (log included) holds the password, and no askpass folder is left behind once the writer has ended.
fn nothing_keeps_the_password(r: &Rig) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::fs::read_dir(&r.askpass_root).map(|d| d.count()).unwrap_or(0) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(std::fs::read_dir(&r.askpass_root).unwrap().count(), 0, "the askpass folder was not cleaned up");
    let mut files = Vec::new();
    files_under(&r.f.root, &mut files);
    for p in files {
        let bytes = std::fs::read(&p).unwrap_or_default();
        assert!(!String::from_utf8_lossy(&bytes).contains(the_pw()), "{} holds the password", p.display());
    }
}

#[test]
fn a_password_server_logs_in_with_one_attempt_and_the_password_is_in_no_argument_environment_or_log() {
    let r = rig(Some(the_pw()));
    let out = r.f.ssh.exec(&r.cfg, "echo hello\n", Duration::from_secs(20)).unwrap();
    assert_eq!(out.stdout_text().trim(), "hello");
    let log = r.f.log();
    assert!(log.contains("[BatchMode=no]") && log.contains("[NumberOfPasswordPrompts=1]") && log.contains("[PubkeyAuthentication=no]") && log.contains("[ConnectionAttempts=1]"), "{log}");
    // the server offers `password`: that is the one method tried, so one wrong password could cost it one failed login, not two
    assert!(log.contains("[PreferredAuthentications=password]") && !log.contains("[PreferredAuthentications=password,keyboard-interactive]"), "{log}");
    assert_eq!(log.matches("[PreferredAuthentications=none]").count(), 1, "the offer was asked once, without a credential: {log}");
    // the alias pinned for an entry with a port is what ssh prints in its prompt
    assert!(log.contains("[HostKeyAlias=big.example.com]"), "{log}");
    assert!(log.contains("ASKPASS try=1 rc=0") && !log.contains("try=2"), "{log}");
    assert!(log.contains("ENV: SSH_ASKPASS_REQUIRE=force") && log.contains("ENV: INTELY_ASKPASS_PROMPT=dev@big.example.com's password: "), "{log}");
    assert_eq!(r.f.starts(), 1);
    assert!(!r.creds.needs_sign_in("big"));
    nothing_keeps_the_password(&r);
}

#[test]
fn the_prompt_follows_the_pinned_alias_for_another_port() {
    let r = rig(Some(the_pw()));
    let mut cfg = r.cfg.clone();
    cfg.port = Some(2222);
    r.f.ssh.exec(&cfg, "true\n", Duration::from_secs(20)).unwrap();
    assert!(r.f.log().contains("[HostKeyAlias=[big.example.com]:2222]"), "{}", r.f.log());
    assert!(r.f.log().contains("ENV: INTELY_ASKPASS_PROMPT=dev@[big.example.com]:2222's password: "));
}

#[test]
fn a_wrong_password_is_one_attempt_then_needs_sign_in_stops_every_ssh_even_after_a_restart() {
    let r = rig(Some(&secret("not-it")));
    let e = r.f.ssh.exec(&r.cfg, "true\n", Duration::from_secs(20)).unwrap_err();
    assert_eq!(e.kind, SshErrorKind::Auth);
    let log = r.f.log();
    assert_eq!(log.matches("ASKPASS try=").count(), 1, "one prompt only: {log}");
    assert_eq!(r.f.starts(), 1);
    assert!(r.creds.needs_sign_in("big"));
    // nothing retries: polling, a probe, an upload, the sidecar start are all refused before a process starts
    for _ in 0..3 {
        assert_eq!(r.f.ssh.exec(&r.cfg, "true\n", Duration::from_secs(5)).unwrap_err().kind, SshErrorKind::NeedsSignIn);
    }
    assert_eq!(r.f.ssh.exec_with(&r.cfg, "true", b"", Duration::from_secs(5), 100).unwrap_err().kind, SshErrorKind::NeedsSignIn);
    assert_eq!(r.f.ssh.command(&r.cfg, "true").unwrap_err().kind, SshErrorKind::NeedsSignIn);
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("f"), "x").unwrap();
    assert_eq!(r.f.ssh.push_tar(&r.cfg, d.path(), &["f"], "~/x", Duration::from_secs(5)).unwrap_err().kind, SshErrorKind::NeedsSignIn);
    let st = crate::probe::probe(&r.f.ssh, &r.cfg, "1.0.0");
    assert_eq!(st.error.as_ref().map(|e| e.code.as_str()), Some("needs_sign_in"), "{:?}", st.error);
    assert_eq!(signin::state_of(r.creds.needs_sign_in("big"), Some(&st)), ServerState::NeedsSignIn);
    assert_eq!(r.f.starts(), 1, "ssh was started again");
    // a restart: the flag is read from its file
    let again = SignInFlags::persisted(&r.flags_file);
    assert!(again.is_set("big"));
    // only the person's sign-in clears it, and then it works again
    r.vault.set(&password_key("big"), &Password::new(the_pw()).unwrap()).unwrap();
    r.creds.set_needs_sign_in("big", false);
    assert!(!SignInFlags::persisted(&r.flags_file).is_set("big"));
    assert!(r.f.ssh.exec(&r.cfg, "true\n", Duration::from_secs(20)).unwrap().success());
    nothing_keeps_the_password(&r);
}

#[test]
fn no_saved_password_or_no_vault_or_no_shared_connection_folder_means_no_ssh() {
    let r = rig(None);
    assert_eq!(r.f.ssh.exec(&r.cfg, "true\n", Duration::from_secs(5)).unwrap_err().kind, SshErrorKind::NeedsSignIn);
    let bare = Fake::new();
    bare.require_password(the_pw());
    assert_eq!(bare.ssh.exec(&r.cfg, "true\n", Duration::from_secs(5)).unwrap_err().kind, SshErrorKind::NeedsSignIn);
    let r2 = rig(Some(the_pw()));
    let mut ssh = r2.f.ssh.clone();
    ssh.control_dir = PathBuf::new();
    let e = ssh.exec(&r2.cfg, "true\n", Duration::from_secs(5)).unwrap_err();
    assert!(e.detail.contains("shared connection"), "{e}");
    assert_eq!(r.f.starts() + bare.starts() + r2.f.starts(), 0);
}

#[test]
fn a_server_that_echoes_the_password_cannot_get_it_into_any_output_or_error() {
    let r = rig(Some(the_pw()));
    r.f.echo_password();
    let out = r.f.ssh.exec(&r.cfg, "echo ok\n", Duration::from_secs(20)).unwrap();
    for text in [out.stdout_text(), out.stderr.clone()] {
        assert!(!text.contains(the_pw()) && !text.contains("Tr0ub4dor"), "{text:?}");
    }
    assert!(out.stdout_text().contains("***") && out.stderr.contains("***"), "{out:?}");
    // the same through exec_with and the error of a failing remote command
    let out = r.f.ssh.exec_with(&r.cfg, "echo ok >&2; exit 3", b"", Duration::from_secs(20), 4096).unwrap();
    assert_eq!(out.code, 3);
    assert!(!out.stdout_text().contains(the_pw()) && !out.stderr.contains(the_pw()));
    // and the one-time password of the bootstrap
    let pw = Password::new(the_pw()).unwrap();
    let out = r.f.ssh.bootstrap_exec(&r.cfg, "true\n", &pw, Duration::from_secs(20)).unwrap();
    assert!(!out.stdout_text().contains(the_pw()) && !out.stderr.contains(the_pw()));
    nothing_keeps_the_password(&r);
}

#[test]
fn a_key_server_never_sees_askpass_and_stays_in_batch_mode() {
    let r = rig(Some(the_pw()));
    let cfg = ServerCfg { auth: AuthMode::Key, ..r.cfg.clone() };
    // (this server only takes a password, so the key login is refused: what counts is how it was tried)
    assert_eq!(r.f.ssh.exec(&cfg, "true\n", Duration::from_secs(20)).unwrap_err().kind, SshErrorKind::Auth);
    let log = r.f.log();
    assert!(log.contains("[BatchMode=yes]") && !log.contains("ASKPASS try=") && !log.contains("ENV: SSH_ASKPASS") && !log.contains("ENV: INTELY_ASKPASS"), "{log}");
}

#[test]
fn the_secret_fifo_is_read_once_so_a_second_prompt_gets_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = crate::auth::private_root(&dir.path().join("ap")).unwrap();
    let pw = Password::new(the_pw()).unwrap();
    let s = AskpassSession::start(&root, "dev", "h", &pw, Duration::from_secs(10)).unwrap();
    // (once the secret was read the helper is removed with the FIFO: starting it fails, which is as good as an exit 1)
    let ask = |prompt: &str| {
        let mut c = std::process::Command::new(&s.env().iter().find(|(k, _)| k == "SSH_ASKPASS").unwrap().1);
        c.env_clear().envs(s.env().iter().map(|(k, v)| (k.as_str(), v.as_str()))).arg(prompt);
        c.output().ok().filter(|o| o.status.success())
    };
    // another prompt (a server-sent one, or a substring) gets nothing and does not use the secret up
    assert!(ask("dev@h's password: and more").is_none());
    assert!(ask("Enter passphrase for key: ").is_none());
    let first = ask("dev@h's password: ").expect("the exact prompt gets the password");
    assert_eq!(String::from_utf8_lossy(&first.stdout), the_pw());
    assert!(ask("dev@h's password: ").is_none());
    assert!(ask("Password: ").is_none());
    drop(s);
}

#[test]
fn the_keyboard_interactive_prompt_is_released_in_the_format_openssh_really_prints() {
    let dir = tempfile::tempdir().unwrap();
    let root = crate::auth::private_root(&dir.path().join("ap")).unwrap();
    let pw = Password::new(the_pw()).unwrap();
    let s = AskpassSession::start(&root, "dev", "big.example.com", &pw, Duration::from_secs(10)).unwrap();
    let ask = |prompt: &str| {
        let mut c = std::process::Command::new(&s.env().iter().find(|(k, _)| k == "SSH_ASKPASS").unwrap().1);
        c.env_clear().envs(s.env().iter().map(|(k, v)| (k.as_str(), v.as_str()))).arg(prompt);
        c.output().ok().filter(|o| o.status.success())
    };
    // OpenSSH prints `(user@host) <server prompt>`; anything a server can add or change gets nothing and does not use the secret up
    assert!(ask("Password: ").is_none(), "the bare server prompt is not what ssh passes");
    assert!(ask("(dev@other.example.com) Password: ").is_none());
    assert!(ask("(dev@big.example.com) Password:").is_none());
    assert!(ask("(dev@big.example.com) Password: and more").is_none());
    assert!(ask("(dev@big.example.com) Verification code: ").is_none());
    let first = ask("(dev@big.example.com) Password: ").expect("the exact prefixed prompt gets the password");
    assert_eq!(String::from_utf8_lossy(&first.stdout), the_pw());
    // a second read gets nothing: a server cannot ask twice
    assert!(ask("(dev@big.example.com) Password: ").is_none());
    assert!(ask("dev@big.example.com's password: ").is_none());
    drop(s);
}

#[test]
fn a_one_time_password_is_one_attempt_in_its_own_connection_and_sets_no_state() {
    let r = rig(None);
    let cfg = ServerCfg { auth: AuthMode::Key, ..r.cfg.clone() };
    let bad = Password::new(secret("wrong")).unwrap();
    let e = r.f.ssh.bootstrap_exec(&cfg, "true\n", &bad, Duration::from_secs(20)).unwrap_err();
    assert_eq!(e.kind, SshErrorKind::Auth);
    assert_eq!(r.f.starts(), 1);
    assert_eq!(r.f.log().matches("ASKPASS try=").count(), 1);
    assert!(!r.creds.needs_sign_in("big"));
    let good = Password::new(the_pw()).unwrap();
    let b = r.f.ssh.bootstrap_command(&cfg, "true", &good).unwrap();
    let args: Vec<String> = b.command().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    for want in ["BatchMode=no", "NumberOfPasswordPrompts=1", "ControlMaster=no", "ControlPath=none", "StrictHostKeyChecking=yes", "PubkeyAuthentication=no"] {
        assert!(args.iter().any(|a| a == want), "{want} in {args:?}");
    }
    assert!(!args.iter().any(|a| a.contains(the_pw())));
    let envs: Vec<String> = b.command().get_envs().map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.map(|v| v.to_string_lossy().into_owned()).unwrap_or_default())).collect();
    assert!(envs.iter().all(|e| !e.contains(the_pw())) && envs.iter().any(|e| e.starts_with("SSH_ASKPASS=")), "{envs:?}");
    drop(b);
    nothing_keeps_the_password(&r);
}

#[test]
fn the_jail_stops_the_bootstrap_before_any_process_or_folder() {
    let r = rig(None);
    let cfg = ServerCfg { auth: AuthMode::Key, ..r.cfg.clone() };
    let jailed = r.f.ssh.clone().with_jail_mode(Mode::ReadOnly);
    let e = jailed.bootstrap_exec(&cfg, "true\n", &Password::new(the_pw()).unwrap(), Duration::from_secs(5)).unwrap_err();
    assert_eq!(e.kind, SshErrorKind::Jailed);
    assert_eq!(r.f.starts(), 0);
    assert_eq!(std::fs::read_dir(&r.askpass_root).unwrap().count(), 0);
}

#[test]
fn the_test_jail_runs_only_a_marked_or_fixture_double() {
    // the marker is in the fake from the testkit
    let r = rig(Some(the_pw()));
    let e2e = r.f.ssh.clone().with_jail_mode(Mode::E2e);
    assert!(e2e.check_jail().is_ok());
    // a program that is only called ssh, an absolute path to the real one, a relative path, a directory, and an unmarked file are not doubles
    let dir = tempfile::tempdir().unwrap();
    let unmarked = dir.path().join("ssh");
    std::fs::write(&unmarked, "#!/bin/sh\nexit 0\n").unwrap();
    for bin in [PathBuf::from("ssh"), PathBuf::from("/usr/bin/ssh"), PathBuf::from("fake-ssh"), dir.path().to_path_buf(), unmarked.clone(), dir.path().join("missing")] {
        let ssh = crate::ssh::Ssh::from_bin(Some(bin.clone().into_os_string()), PathBuf::new()).with_jail_mode(Mode::E2e);
        assert_eq!(ssh.check_jail().unwrap_err().kind, SshErrorKind::Jailed, "{}", bin.display());
    }
    std::fs::write(&unmarked, format!("#!/bin/sh\n# {TEST_DOUBLE_MARKER}\nexit 0\n")).unwrap();
    let ssh = crate::ssh::Ssh::from_bin(Some(unmarked.into_os_string()), PathBuf::new()).with_jail_mode(Mode::E2e);
    assert!(ssh.check_jail().is_ok());
}

// ---- management steps ----------------------------------------------------------------------------------------------------

struct Env {
    dir: tempfile::TempDir,
    tools: FakeTools,
    jail: Jail,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("home/.ssh")).unwrap();
        std::fs::create_dir_all(root.join("work")).unwrap();
        Self { dir, tools: FakeTools::new(1), jail: Jail::off() }
    }
    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.dir.path()).unwrap()
    }
    fn ctx<'a>(&'a self, app: &'a Path, home_kh: &'a Path, keys: &'a Path, home: &'a Path, work: &'a Path) -> Ctx<'a> {
        Ctx {
            runner: &self.tools,
            tools: Tools { keyscan: Path::new("ssh-keyscan"), keygen: Path::new("ssh-keygen") },
            app_known_hosts: app,
            home_known_hosts: Some(home_kh),
            keys_dir: keys,
            home: Some(home),
            jail: &self.jail,
            work_dir: work,
        }
    }
}

fn paths(e: &Env) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    let r = e.root();
    (r.join("servers_known_hosts"), r.join("home/.ssh/known_hosts"), r.join("servers_keys"), r.join("home"), r.join("work"))
}

#[test]
fn the_host_key_is_scanned_trusted_only_by_click_and_a_changed_key_is_refused() {
    let e = Env::new();
    let (app, hk, keys, home, work) = paths(&e);
    let ctx = e.ctx(&app, &hk, &keys, &home, &work);
    let rep = signin::hostkey_scan(&ctx, "Build.Example.test", 22).unwrap();
    assert_eq!(rep.status, signin::HostKeyState::Unknown);
    assert_eq!(rep.offered.len(), 1);
    assert!(rep.offered[0].fingerprint.starts_with("SHA256:") && rep.offered[0].randomart.as_deref().is_some_and(|a| a.lines().count() == 11), "{rep:?}");
    // a scan alone writes nothing, and its temporary file is gone
    assert!(!app.exists());
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);
    // a trust request for a fingerprint the server does not offer is refused
    let other = signin::hostkey_scan(&ctx, "build.example.test", 22).unwrap().offered[0].fingerprint.replace('A', "B");
    assert!(signin::hostkey_trust(&ctx, "build.example.test", 22, &other).is_err());
    assert!(!app.exists());
    // the click
    signin::hostkey_trust(&ctx, "build.example.test", 22, &rep.offered[0].fingerprint).unwrap();
    let text = std::fs::read_to_string(&app).unwrap();
    assert!(text.starts_with("build.example.test ssh-ed25519 ") && text.lines().count() == 1, "{text}");
    assert_eq!(signin::hostkey_scan(&ctx, "build.example.test", 22).unwrap().status, signin::HostKeyState::Known);
    // the server's key changes: refused with a clear code, never replaced
    e.tools.offer(2);
    let rep = signin::hostkey_scan(&ctx, "build.example.test", 22).unwrap();
    assert_eq!(rep.status, signin::HostKeyState::Changed);
    assert_eq!(rep.saved.len(), 1);
    assert_eq!(rep.saved[0].source, "app");
    let err = signin::hostkey_trust(&ctx, "build.example.test", 22, &rep.offered[0].fingerprint).unwrap_err();
    assert_eq!(err.code, "hostKeyChanged", "{err}");
    assert_eq!(std::fs::read_to_string(&app).unwrap(), text, "a changed key replaced the saved one");
    // forget needs the host typed, and only then removes it (and nothing else)
    assert_eq!(signin::hostkey_forget(&ctx, "build.example.test", 22, "other.example.test").unwrap_err().code, "typedHostMismatch");
    assert_eq!(std::fs::read_to_string(&app).unwrap(), text);
    let gone = signin::hostkey_forget(&ctx, "build.example.test", 22, "build.example.test").unwrap();
    assert_eq!(gone.len(), 1);
    assert_eq!(signin::hostkey_scan(&ctx, "build.example.test", 22).unwrap().status, signin::HostKeyState::Unknown);
    // a key saved in the user's own file is reported with its source and is never edited
    std::fs::write(&hk, format!("{}", intely_ssh_trust::knownhosts::known_hosts_line("build.example.test", 22, &ed_key(9).0, &ed_key(9).1).unwrap())).unwrap();
    let rep = signin::hostkey_scan(&ctx, "build.example.test", 22).unwrap();
    assert_eq!((rep.status, rep.saved[0].source), (signin::HostKeyState::Changed, "user"));
    let before = std::fs::read_to_string(&hk).unwrap();
    assert!(signin::hostkey_forget(&ctx, "build.example.test", 22, "build.example.test").unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&hk).unwrap(), before);
}

#[test]
fn a_jail_refuses_the_scan_and_every_write() {
    let e = Env::new();
    let (app, hk, keys, home, work) = paths(&e);
    let ro = Jail::read_only();
    let ctx = Ctx { jail: &ro, ..e.ctx(&app, &hk, &keys, &home, &work) };
    assert_eq!(signin::hostkey_scan(&ctx, "build.example.test", 22).unwrap_err().code, "jailed");
    assert_eq!(signin::hostkey_trust(&ctx, "build.example.test", 22, &format!("SHA256:{}", "A".repeat(43))).unwrap_err().code, "jailed");
    assert_eq!(signin::hostkey_forget(&ctx, "build.example.test", 22, "build.example.test").unwrap_err().code, "jailed");
    assert_eq!(signin::keygen(&ctx, "big", false).unwrap_err().code, "jailed");
    assert!(e.tools.names().is_empty(), "a tool was started under the jail: {:?}", e.tools.names());
    assert!(!app.exists() && !keys.exists());
    // the test jail refuses a tool that is not a double and a write outside its fixture root
    let e2e = Jail::e2e(e.root().join("fixture"));
    let ctx = Ctx { jail: &e2e, ..e.ctx(&app, &hk, &keys, &home, &work) };
    assert_eq!(signin::hostkey_scan(&ctx, "build.example.test", 22).unwrap_err().code, "jailed");
}

#[test]
fn hostile_hosts_never_reach_a_tool() {
    let e = Env::new();
    let (app, hk, keys, home, work) = paths(&e);
    let ctx = e.ctx(&app, &hk, &keys, &home, &work);
    for h in ["-oProxyCommand=x", "a b", "a;b", "a\nb", "", "*", "[::1]"] {
        assert!(signin::hostkey_scan(&ctx, h, 22).is_err(), "{h:?}");
        assert!(signin::hostkey_forget(&ctx, h, 22, h).is_err(), "{h:?}");
    }
    assert!(signin::hostkey_scan(&ctx, "ok.example.test", 0).is_err());
    assert!(e.tools.names().is_empty());
}

#[test]
fn a_key_is_generated_private_never_overwritten_and_installed_with_a_one_time_password() {
    let e = Env::new();
    let (app, hk, keys, home, work) = paths(&e);
    let ctx = e.ctx(&app, &hk, &keys, &home, &work);
    let g = signin::keygen(&ctx, "big", false).unwrap();
    assert_eq!(g.location, "state");
    assert!(g.path.starts_with(keys.to_str().unwrap()) && !g.path.contains("/.ssh/"));
    assert!(g.public_key.starts_with("ssh-ed25519 ") && g.fingerprint.starts_with("SHA256:"));
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&g.path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(keys.join("big")).unwrap().permissions().mode() & 0o777, 0o700);
    }
    assert_eq!(signin::keygen(&ctx, "big", false).unwrap_err().code, "keyExists");
    // in ~/.ssh only when asked
    let g2 = signin::keygen(&ctx, "big", true).unwrap();
    assert_eq!((g2.location, g2.path.as_str()), ("ssh", home.join(".ssh/intelyide_big_ed25519").to_str().unwrap()));
    // a failing ssh-keygen leaves no half key
    *e.tools.keygen_fails.lock().unwrap() = true;
    assert_eq!(signin::keygen(&ctx, "other", false).unwrap_err().code, "keyFailed");
    assert!(!keys.join("other/id_ed25519").exists());
    assert_eq!(signin::keygen(&ctx, "../x", false).unwrap_err().code, "invalidRequest");

    // the install: the server takes the key only after it was installed with the password
    let f = Fake::new();
    f.require_password(the_pw());
    f.require_key();
    let cfg = ServerCfg { identity_file: Some(g.path.clone()), destination: "dev@big.example.com".into(), port: Some(22), ..test_cfg() };
    let mut ssh = f.ssh.clone();
    ssh.askpass_root = Some(crate::auth::private_root(&f.root.join("askpass")).unwrap());
    let before = signin::verify(&ssh, &cfg);
    assert_eq!((before.ok, before.state), (false, ServerState::NeedsSignIn));
    let pw = Password::new(the_pw()).unwrap();
    assert_eq!(signin::key_install(&ssh, &cfg, &pw).unwrap(), signin::login::Installed::Added);
    {
        use std::os::unix::fs::PermissionsExt;
        let ak = f.home.join(".ssh/authorized_keys");
        assert_eq!(std::fs::metadata(&ak).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(f.home.join(".ssh")).unwrap().permissions().mode() & 0o777, 0o700);
        let text = std::fs::read_to_string(&ak).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.trim().ends_with(" intelyide-big") && text.starts_with("ssh-ed25519 "), "{text}");
    }
    assert!(signin::verify(&ssh, &cfg).ok);
    assert_eq!(signin::key_install(&ssh, &cfg, &pw).unwrap(), signin::login::Installed::AlreadyThere);
    assert_eq!(std::fs::read_to_string(f.home.join(".ssh/authorized_keys")).unwrap().lines().count(), 1);
    // with a wrong password: one attempt, an error, and nothing was installed or retried
    let f2 = Fake::new();
    f2.require_password(&secret("another"));
    let mut ssh2 = f2.ssh.clone();
    ssh2.askpass_root = Some(crate::auth::private_root(&f2.root.join("askpass")).unwrap());
    let err = signin::key_install(&ssh2, &cfg, &pw).unwrap_err();
    assert_eq!(err.code, "auth", "{err}");
    assert_eq!(f2.starts(), 1);
    assert!(!f2.home.join(".ssh/authorized_keys").exists());
    for log in [f.log(), f2.log()] {
        assert!(!log.contains(the_pw()));
    }
}

#[test]
fn the_terminal_command_installs_the_public_key_and_the_keys_in_ssh_are_found() {
    let e = Env::new();
    let (app, hk, keys, home, work) = paths(&e);
    let ctx = e.ctx(&app, &hk, &keys, &home, &work);
    let g = signin::keygen(&ctx, "big", false).unwrap();
    let cfg = ServerCfg { identity_file: Some(g.path.clone()), destination: "dev@big.example.com".into(), port: Some(2222), ..test_cfg() };
    let c = signin::install_command(&cfg).unwrap();
    assert!(c.starts_with("printf '%s\\n' 'umask 077; ") && c.ends_with("' | ssh -p 2222 dev@big.example.com 'sh -s'"), "{c}");
    assert!(c.contains(&g.public_key.split(' ').nth(1).unwrap().to_string()), "the key text is in the command: {c}");
    assert!(!c.contains(&g.path), "no path of this machine is in the command: {c}");
    assert!(signin::install_command(&test_cfg()).is_err());
    // detection: a private key file (by its first line), its .pub gives the type; a plain file, a .pub and a hidden file are not keys
    std::fs::write(home.join(".ssh/id_ed25519"), &format!("{}\nxx\n", begin())).unwrap();
    std::fs::write(home.join(".ssh/id_ed25519.pub"), format!("{} {} me@laptop\n", ed_key(3).0, ed_key(3).1)).unwrap();
    std::fs::write(home.join(".ssh/config"), "Host *\n").unwrap();
    std::fs::write(home.join(".ssh/.hidden"), &format!("{}\n", begin())).unwrap();
    let d = signin::detect_keys(Some(&home), true);
    assert!(d.agent);
    assert_eq!(d.keys.len(), 1, "{d:?}");
    assert_eq!((d.keys[0].name.as_str(), d.keys[0].key_type.as_deref()), ("id_ed25519", Some("ssh-ed25519")));
    assert!(d.keys[0].fingerprint.as_deref().is_some_and(|f| f.starts_with("SHA256:")));
    assert!(signin::detect_keys(None, false).keys.is_empty());
}

#[test]
fn the_state_follows_the_flag_then_the_last_probe() {
    use crate::probe::{ServerStatus, StatusError};
    let st = |code: Option<&str>, reachable: bool| ServerStatus { reachable, error: code.map(|c| StatusError { code: c.into(), message: "m".into(), hint: None }), ..Default::default() };
    assert_eq!(signin::state_of(false, None), ServerState::Unknown);
    assert_eq!(signin::state_of(false, Some(&st(None, true))), ServerState::Connected);
    assert_eq!(signin::state_of(true, Some(&st(None, true))), ServerState::NeedsSignIn);
    assert_eq!(signin::state_of(false, Some(&st(Some("host_key_changed"), false))), ServerState::HostKeyChanged);
    assert_eq!(signin::state_of(false, Some(&st(Some("auth"), false))), ServerState::NeedsSignIn);
    assert_eq!(signin::state_of(false, Some(&st(Some("refused"), false))), ServerState::Unreachable);
    assert_eq!(signin::state_of(false, Some(&st(Some("host_key_unknown"), false))), ServerState::Unreachable);
}

#[test]
fn the_system_runner_starts_nothing_it_was_not_given() {
    // (the real runner, with a harmless program: the environment is cleared and the output is returned)
    use intely_ssh_trust::ToolRunner;
    let out = SystemRunner.run(Path::new("/bin/sh"), &["-c".into(), "echo \"[$SSH_AUTH_SOCK][$HOME]\"".into()], Duration::from_secs(5)).unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "[][]");
}

// ---------------------------------------------------------------------------------------------------------------------
// Keychain honesty: a password is never "deleted" or "remembered" when the keychain did not do it
// ---------------------------------------------------------------------------------------------------------------------

/// A vault like the app's over a keychain that is gone: `set` falls back to memory (and says Ok), `remove` cannot reach the keychain.
struct DegradedVault {
    mem: MemVault,
    degraded: std::sync::atomic::AtomicBool,
}

impl DegradedVault {
    fn new(degraded: bool) -> Self {
        Self { mem: MemVault::default(), degraded: degraded.into() }
    }
}

impl PasswordVault for DegradedVault {
    fn get(&self, key: &str) -> Result<Option<Password>, String> {
        self.mem.get(key)
    }
    fn set(&self, key: &str, v: &Password) -> Result<(), String> {
        // the first failing keychain call latches "degraded" and the value goes to memory, answering Ok
        self.degraded.store(true, std::sync::atomic::Ordering::SeqCst);
        self.mem.set(key, v)
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        let _ = self.mem.remove(key);
        if self.degraded.load(std::sync::atomic::Ordering::SeqCst) {
            Err("the keychain did not answer".into())
        } else {
            Ok(())
        }
    }
    fn has(&self, key: &str) -> Result<bool, String> {
        self.mem.has(key)
    }
    fn persistent(&self) -> bool {
        !self.degraded.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[test]
fn a_password_that_fell_back_to_memory_is_refused_and_taken_out_again() {
    let vault = DegradedVault::new(false);
    let pw = Password::new(secret("memonly")).unwrap();
    let e = crate::auth::remember_password(&vault, "big", &pw).expect_err("memory only is not remembered");
    assert!(e.contains("not remembered"), "{e}");
    assert!(!vault.mem.has(&password_key("big")).unwrap(), "the memory copy is removed again");
    assert!(!e.contains(pw.expose()));
    // a healthy vault remembers
    let ok = MemVault::default();
    crate::auth::remember_password(&ok, "big", &pw).unwrap();
    assert!(ok.has(&password_key("big")).unwrap());
}

#[test]
fn forgetting_a_password_reports_a_keychain_that_could_not_delete_it() {
    let vault = DegradedVault::new(true);
    let flags = SignInFlags::in_memory();
    flags.set("big", true);
    vault.mem.set(&password_key("big"), &Password::new(secret("kept")).unwrap()).unwrap();
    let e = crate::auth::forget_password(&vault, &flags, "big").expect_err("a deletion the keychain did not do is not reported as done");
    assert!(e.contains("keychain"), "{e}");
    assert!(!flags.is_set("big"), "the sign-in flag is cleared either way");
    // and the honest case
    let ok = MemVault::default();
    ok.set(&password_key("big"), &Password::new(secret("gone")).unwrap()).unwrap();
    crate::auth::forget_password(&ok, &flags, "big").unwrap();
    assert!(!ok.has(&password_key("big")).unwrap());
}

#[test]
fn the_terminal_command_runs_the_idempotent_newline_safe_script_and_quotes_for_the_shell() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    let (app, hk, keys, home, work) = paths(&e);
    let ctx = e.ctx(&app, &hk, &keys, &home, &work);
    let g = signin::keygen(&ctx, "big", false).unwrap();
    let cfg = ServerCfg { identity_file: Some(g.path.clone()), destination: "dev@big.example.com".into(), ..test_cfg() };
    let cmd = signin::install_command(&cfg).unwrap();
    // run the printed command's own half (what `ssh ... 'sh -s'` would run on the server) in a fresh HOME whose authorized_keys has no final newline
    let server_home = tempfile::tempdir().unwrap();
    std::fs::create_dir(server_home.path().join(".ssh")).unwrap();
    let ak = server_home.path().join(".ssh/authorized_keys");
    std::fs::write(&ak, "ssh-ed25519 AAAAexisting other@host").unwrap();
    std::fs::set_permissions(&ak, std::fs::Permissions::from_mode(0o666)).unwrap();
    let run = || {
        let producer = cmd.split(" | ssh ").next().unwrap();
        let out = std::process::Command::new("sh").arg("-c").arg(format!("{producer} | sh -s")).env("HOME", server_home.path()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(run().contains("intely-added"));
    let text = std::fs::read_to_string(&ak).unwrap();
    let key_b64 = g.public_key.split(' ').nth(1).unwrap();
    assert_eq!(text.lines().count(), 2, "the new key is on its own line, not glued to the last one: {text:?}");
    assert!(text.starts_with("ssh-ed25519 AAAAexisting other@host\n") && text.contains(key_b64));
    assert_eq!(std::fs::metadata(&ak).unwrap().permissions().mode() & 0o777, 0o600, "the permissions are fixed");
    // run again: nothing is added twice
    assert!(run().contains("intely-already"));
    assert_eq!(std::fs::read_to_string(&ak).unwrap(), text);
    // a destination with a character a shell would glob or split on is quoted; a Windows path gives the PowerShell form without the path in it
    let odd = ServerCfg { destination: "dev@big[1].example.com".into(), ..cfg.clone() };
    assert!(signin::install_command(&odd).unwrap().ends_with("| ssh 'dev@big[1].example.com' 'sh -s'"));
    let win = signin::install_command(&ServerCfg { identity_file: Some("C:\\Users\\me (work)\\id_ed25519".into()), ..cfg.clone() });
    // (the .pub of that path does not exist here: the command is refused rather than built from nothing)
    assert!(win.is_err());
}

#[test]
fn an_identity_file_cannot_carry_what_a_shell_expands_or_chains() {
    for bad in ["/k/$HOME/id", "/k/`id`/id", "/k/a;b/id", "/k/a&b", "/k/a|b", "C:\\k\\$env:X\\id", "/k/a>b", "/k/a<b"] {
        assert!(crate::cfg::validate_identity_file(bad).is_err(), "{bad}");
    }
    for ok in ["/home/me/.ssh/id_ed25519", "/Users/me/Library/Application Support/x/id", "C:\\Users\\me\\.ssh\\id", "/s/a b/%d/id"] {
        assert!(crate::cfg::validate_identity_file(ok).is_ok(), "{ok}");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// One attempt, across threads and across every way to start ssh
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn concurrent_first_logins_with_a_wrong_password_make_exactly_one_attempt() {
    let r = rig(Some("not the password of this server"));
    r.f.slow_login();
    let ssh = Arc::new(r.f.ssh.clone());
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let (ssh, cfg) = (ssh.clone(), r.cfg.clone());
            std::thread::spawn(move || {
                // a health poll, a probe, a repo scan, a run start ...: different ways in, one server
                if i % 2 == 0 {
                    ssh.exec(&cfg, "true\n", Duration::from_secs(20))
                } else {
                    ssh.exec_with(&cfg, "true", b"", Duration::from_secs(20), 1024)
                }
            })
        })
        .collect();
    let errs: Vec<_> = handles.into_iter().map(|h| h.join().unwrap().unwrap_err().kind).collect();
    assert_eq!(errs.iter().filter(|k| **k == SshErrorKind::Auth).count(), 1, "{errs:?}");
    assert_eq!(errs.iter().filter(|k| **k == SshErrorKind::NeedsSignIn).count(), 7, "{errs:?}");
    assert_eq!(r.f.starts(), 1, "ssh was started once");
    assert_eq!(r.f.log().matches("ASKPASS try=").count(), 1, "the wrong password was offered once");
    assert!(r.creds.needs_sign_in("big"));
}

#[test]
fn after_a_working_login_commands_are_not_serialised_any_more() {
    let r = rig(Some(the_pw()));
    assert!(r.f.ssh.first_login_guard(&r.cfg).is_some(), "the first login holds the gate");
    r.f.ssh.exec(&r.cfg, "true\n", Duration::from_secs(20)).unwrap();
    assert!(r.f.ssh.first_login_guard(&r.cfg).is_none(), "once a login worked nobody waits");
    // a key server never uses the gate
    let key = ServerCfg { auth: AuthMode::Key, ..r.cfg.clone() };
    assert!(r.f.ssh.first_login_guard(&key).is_none());
}

#[test]
fn a_refused_login_of_the_sidecar_start_latches_needs_sign_in() {
    let r = rig(Some("wrong"));
    // `Ssh::command` only builds the command: the caller starts it, and tells ssh what its stderr said
    let _guard = r.f.ssh.first_login_guard(&r.cfg);
    let _cmd = r.f.ssh.command(&r.cfg, "node sidecar").unwrap();
    r.f.ssh.note_start_failure(&r.cfg, "dev@big.example.com: Permission denied (publickey,password,keyboard-interactive).");
    assert!(r.creds.needs_sign_in("big"));
    assert_eq!(r.f.ssh.command(&r.cfg, "node sidecar").unwrap_err().kind, SshErrorKind::NeedsSignIn);
    // another failure is not a refused password
    let r2 = rig(Some("wrong"));
    r2.f.ssh.note_start_failure(&r2.cfg, "ssh: connect to host big.example.com port 22: Connection refused");
    assert!(!r2.creds.needs_sign_in("big"));
}

#[test]
fn a_flag_that_cannot_be_written_still_holds_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let flags = SignInFlags::persisted(dir.path().join("no-such-folder").join("signin.txt"));
    assert!(flags.persist_problem().is_none());
    assert!(flags.set("big", true));
    assert!(flags.is_set("big"), "the latch holds for the life of the process");
    assert!(flags.persist_problem().is_some_and(|p| p.contains("could not be saved")), "{:?}", flags.persist_problem());
    // a later successful write clears the warning
    std::fs::create_dir(dir.path().join("no-such-folder")).unwrap();
    flags.set("other", true);
    assert!(flags.persist_problem().is_none());
}

#[test]
fn an_unreadable_flag_file_means_every_server_needs_a_sign_in_until_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("signin.txt");
    std::fs::create_dir(&path).unwrap(); // exists, cannot be read as a file
    let flags = SignInFlags::persisted(&path);
    assert!(flags.is_set("big") && flags.is_set("other"), "fail closed");
    flags.set("big", false);
    assert!(!flags.is_set("big") && flags.is_set("other"));
}

#[test]
fn a_keyboard_interactive_only_server_gets_that_method_alone_and_the_offer_is_asked_once() {
    let r = rig(Some(the_pw()));
    r.f.offer_methods("publickey,keyboard-interactive");
    for _ in 0..3 {
        // (the fake only takes a password at the `password` prompt text; what counts here is which method ssh is told to use)
        let _ = r.f.ssh.exec(&r.cfg, "true\n", Duration::from_secs(20));
        r.creds.set_needs_sign_in("big", false);
    }
    let log = r.f.log();
    assert!(log.contains("[PreferredAuthentications=keyboard-interactive]") && !log.contains("[PreferredAuthentications=password"), "{log}");
    assert_eq!(log.matches("[PreferredAuthentications=none]").count(), 1, "asked once per server and process: {log}");
    // a server that says nothing useful keeps both methods
    let r2 = rig(Some(the_pw()));
    r2.f.offer_methods("something-odd");
    let _ = r2.f.ssh.exec(&r2.cfg, "true\n", Duration::from_secs(20));
    assert!(r2.f.log().contains("[PreferredAuthentications=password,keyboard-interactive]"), "{}", r2.f.log());
}

#[test]
fn a_session_folder_a_crash_left_behind_is_swept_at_the_next_start_and_only_that() {
    let dir = tempfile::tempdir().unwrap();
    let root = crate::auth::private_root(&dir.path().join("ap")).unwrap();
    let pw = Password::new(the_pw()).unwrap();
    // a live session (just made) and a leftover (an app that died: helper and FIFO still there, old)
    let live = AskpassSession::start(&root, "dev", "h", &pw, Duration::from_secs(30)).unwrap();
    let stale = root.join("a0123456789abcdef");
    std::fs::create_dir(&stale).unwrap();
    std::fs::write(stale.join("askpass"), "#!/bin/sh\n").unwrap();
    // other things in the folder are not ours
    std::fs::create_dir(root.join("keep-me")).unwrap();
    std::fs::write(root.join("a-file"), "x").unwrap();
    // nothing is old enough yet
    assert_eq!(crate::auth::sweep_stale(&root, Duration::from_secs(3600)), 0);
    assert!(stale.exists());
    // "old enough" = zero here: the leftover and the live folder both look old, so make the live one the only exception by age ordering
    std::thread::sleep(Duration::from_millis(20));
    let removed = crate::auth::sweep_stale(&root, Duration::from_millis(10));
    assert!(removed >= 1 && !stale.exists(), "the leftover is gone");
    assert!(root.join("keep-me").exists() && root.join("a-file").exists(), "only session folders are touched");
    drop(live);
}
