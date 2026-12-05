//! SSH trust helpers, extracted from the MongoDB tunnel so the managed servers rest on the same code.
//!
//! * [`askpass`]: the `SSH_ASKPASS` helper script and the one secret FIFO. A secret reaches ssh through a FIFO that is written once and
//!   unlinked; it is never in an argv or an environment variable.
//! * [`knownhosts`]: the app-owned known_hosts file, `ssh-keyscan` / `ssh-keygen` parsing, status, and trust of a NEW key after an
//!   explicit confirmation. A line is always built from validated parts, and a changed key has no trust path.
//!
//! This crate opens no connection and starts no process by itself: the OpenSSH tools are run through a [`ToolRunner`] the caller
//! supplies (the jail, the environment and the binary choice stay with the caller). It depends on no network crate.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

pub mod askpass;
pub mod knownhosts;

/// Set to stop a background writer early.
pub type CancelFlag = Arc<AtomicBool>;

/// The class of an error, which the caller maps to its own error code (the MongoDB studio has one code per class).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A problem with the tunnel or the OpenSSH tools themselves.
    Tunnel,
    /// A problem with a host key request or the known_hosts file.
    HostKey,
}

/// Diagnosis codes. The strings are part of the studio's UI contract: do not change them.
pub mod diag {
    pub const NO_SSH: &str = "tunnel.noSsh";
    pub const CONFIG: &str = "tunnel.config";
    pub const PASSPHRASE: &str = "tunnel.passphrase";
    pub const NETWORK: &str = "tunnel.network";
    pub const HOST_KEY_CHANGED: &str = "tunnel.hostKeyChanged";
}

/// A failure of this crate: `<diag>: <message>` once displayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustError {
    pub class: Class,
    pub diag: &'static str,
    pub message: String,
}

impl TrustError {
    pub fn tunnel(diag: &'static str, message: impl std::fmt::Display) -> Self {
        Self {
            class: Class::Tunnel,
            diag,
            message: message.to_string(),
        }
    }
    pub fn host_key(diag: &'static str, message: impl std::fmt::Display) -> Self {
        Self {
            class: Class::HostKey,
            diag,
            message: message.to_string(),
        }
    }
}

impl std::fmt::Display for TrustError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.diag, self.message)
    }
}

impl std::error::Error for TrustError {}

pub type Result<T> = std::result::Result<T, TrustError>;

/// What an OpenSSH helper tool printed.
#[derive(Debug, Clone, Default)]
pub struct ToolOutput {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
}

/// Runs `ssh-keyscan` and `ssh-keygen`. The implementation owns the environment (it must not pass secrets or an agent socket), the
/// output caps, the timeout and the jail.
pub trait ToolRunner {
    fn run(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> std::io::Result<ToolOutput>;
}

/// The two tools, as paths.
#[derive(Debug, Clone, Copy)]
pub struct Tools<'a> {
    pub keyscan: &'a Path,
    pub keygen: &'a Path,
}

/// `[A-Za-z0-9._-]`, 1 to 253 characters, no leading `-`. Never an IPv6 literal, never a wildcard.
pub fn host_ok(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && !h.starts_with('-')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn is_bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// ssh stderr is remote-influenced text: at most the first 8 KB, control and bidi-override characters stripped (newline and tab kept).
pub fn sanitize_stderr(raw: &[u8]) -> String {
    let cap = raw.len().min(8 * 1024);
    String::from_utf8_lossy(&raw[..cap])
        .chars()
        .filter(|c| (*c == '\n' || *c == '\t' || !c.is_control()) && !is_bidi(*c))
        .collect()
}

/// A path passed to ssh as an option value: `%` is a token character there (`%d`, `%h`, `%u` ...) and is written `%%`.
pub fn pct(p: &str) -> String {
    p.replace('%', "%%")
}

/// `C:\x` or `C:/x`: a Windows drive path (never `\\server\share`, never `C:x`, which is relative to a drive's current folder).
fn is_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 4 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// The path of an option value inside double quotes (`UserKnownHostsFile`, `IdentityFile`): absolute, valid text, and no quote or control
/// character (ssh_config has no way to say those safely). `%` is escaped. The result includes the quotes.
///
/// A Unix path (`/x`) may not contain a backslash either. A Windows drive path (`C:\Users\me\x`) is accepted and written with forward slashes
/// (`C:/Users/me/x`, which OpenSSH for Windows reads the same; a backslash inside quotes would be an escape character of ssh_config). A UNC
/// path (`\\server\share`) is refused. The check is on the text, so it behaves the same on every system.
pub fn quoted_path(p: &Path) -> Result<String> {
    let s = p.to_str().ok_or_else(|| TrustError::tunnel(diag::CONFIG, "a state path is not valid text"))?;
    let bad = || TrustError::tunnel(diag::CONFIG, "a state path contains characters ssh cannot be given safely");
    if s.chars().any(char::is_control) || s.contains(['"', '\'']) {
        return Err(bad());
    }
    let text = if s.starts_with('/') {
        if s.contains('\\') {
            return Err(bad());
        }
        s.to_string()
    } else if is_drive_path(s) {
        s.replace('\\', "/")
    } else {
        return Err(bad());
    };
    Ok(format!("\"{}\"", pct(&text)))
}
