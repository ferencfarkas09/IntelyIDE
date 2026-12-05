//! Signing in: the key install with a one-time password, the check of a password, the verification with the key, and the state a server card shows.

use std::time::Duration;

use intely_ssh_trust::knownhosts as kh;
use serde::Serialize;

use super::{ManageError, Result};
use crate::auth::Password;
use crate::cfg::ServerCfg;
use crate::probe::ServerStatus;
use crate::quote::sh_quote;
use crate::ssh::{Ssh, SshError, SshErrorKind};

/// What a server card shows; every one except `Connected` has a recovery action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerState {
    Unknown,
    Connected,
    NeedsSignIn,
    HostKeyChanged,
    Unreachable,
}

/// The state from what is known without connecting: the "Needs sign-in" flag first (it overrides everything, nothing connects), then the last
/// probe.
pub fn state_of(needs_sign_in: bool, status: Option<&ServerStatus>) -> ServerState {
    if needs_sign_in {
        return ServerState::NeedsSignIn;
    }
    let Some(st) = status else { return ServerState::Unknown };
    if st.reachable {
        return ServerState::Connected;
    }
    match st.error.as_ref().map(|e| e.code.as_str()) {
        Some("host_key_changed") => ServerState::HostKeyChanged,
        Some("auth" | "needs_sign_in") => ServerState::NeedsSignIn,
        _ => ServerState::Unreachable,
    }
}

fn state_of_error(kind: SshErrorKind) -> ServerState {
    match kind {
        SshErrorKind::HostKeyChanged => ServerState::HostKeyChanged,
        SshErrorKind::Auth | SshErrorKind::NeedsSignIn => ServerState::NeedsSignIn,
        _ => ServerState::Unreachable,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReport {
    pub ok: bool,
    pub state: ServerState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

fn report(r: std::result::Result<crate::ssh::ExecOut, SshError>) -> VerifyReport {
    match r {
        Ok(out) if out.success() && out.stdout_text().contains("intely-ok") => VerifyReport { ok: true, state: ServerState::Connected, message: None, hint: None, code: None },
        Ok(out) => VerifyReport {
            ok: false,
            state: ServerState::Unreachable,
            message: Some(format!("The server answered, but the test command failed (exit {}).", out.code)),
            hint: None,
            code: Some("ssh".into()),
        },
        Err(e) => VerifyReport { ok: false, state: state_of_error(e.kind), code: Some(e.kind.code().into()), hint: e.hint.clone(), message: Some(e.to_string()) },
    }
}

const TEST_COMMAND: &str = "echo intely-ok\n";

/// Signs in with the entry's own way (key or agent in `BatchMode`, or the saved password) in one connection and says what the card should show.
/// Never prompts. For a server that needs a sign-in this refuses without starting ssh (`needs_sign_in`).
pub fn verify(ssh: &Ssh, cfg: &ServerCfg) -> VerifyReport {
    report(ssh.exec(cfg, TEST_COMMAND, Duration::from_secs(25)))
}

/// ONE login attempt with `password` (not saved by this call): used to check a password before it is remembered and to sign in again. A wrong
/// password is the report `auth` / `needsSignIn`; nothing retries.
pub fn password_check(ssh: &Ssh, cfg: &ServerCfg, password: &Password) -> VerifyReport {
    report(ssh.bootstrap_exec(cfg, TEST_COMMAND, password, Duration::from_secs(30)))
}

/// What the key install did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    Added,
    AlreadyThere,
}

/// Puts the public key of the entry's `identityFile` in `~/.ssh/authorized_keys` on the server, with the ONE-TIME password (one attempt through askpass, never
/// retried, never stored). The line is rebuilt from the validated key (type and key, a fixed comment), so nothing else can travel in it. The remote script
/// is idempotent and leaves the folder 0700 and the file 0600.
pub fn key_install(ssh: &Ssh, cfg: &ServerCfg, password: &Password) -> Result<Installed> {
    let file = cfg.identity_file.as_deref().ok_or_else(|| ManageError::new("invalidRequest", "This server has no key yet."))?;
    let text = std::fs::read_to_string(format!("{file}.pub")).map_err(|_| ManageError::new("keyFailed", "The public key file could not be read."))?;
    let key = text.lines().find_map(kh::public_key_fingerprint).ok_or_else(|| ManageError::new("keyFailed", "The public key file does not hold a usable key."))?;
    let line = format!("{} {} intelyide-{}", key.key_type, key.b64, cfg.id);
    let script = format!(
        "umask 077\nmkdir -p \"$HOME/.ssh\" || exit 11\nchmod 700 \"$HOME/.ssh\" 2>/dev/null\nf=\"$HOME/.ssh/authorized_keys\"\ntouch \"$f\" || exit 12\nchmod 600 \"$f\" 2>/dev/null\nline={}\nif grep -qxF -- \"$line\" \"$f\"; then echo intely-already; exit 0; fi\n[ -s \"$f\" ] && [ \"$(tail -c 1 \"$f\" | wc -l)\" -eq 0 ] && echo >> \"$f\"\nprintf '%s\\n' \"$line\" >> \"$f\" || exit 13\necho intely-added\n",
        sh_quote(&line)
    );
    let out = ssh.bootstrap_exec(cfg, &script, password, Duration::from_secs(40))?;
    if !out.success() {
        return Err(ManageError::new("installFailed", format!("The server could not store the key (exit {}).", out.code)).with_hint("check that the home folder is writable and not full"));
    }
    let text = out.stdout_text();
    if text.contains("intely-already") {
        Ok(Installed::AlreadyThere)
    } else if text.contains("intely-added") {
        Ok(Installed::Added)
    } else {
        Err(ManageError::new("installFailed", "The server did not confirm that the key was stored."))
    }
}
