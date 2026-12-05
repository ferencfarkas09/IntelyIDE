//! The host key step of the wizard: what the server offers, what is saved, and the explicit trust and forget.
//!
//! * [`hostkey_scan`] changes nothing and sends no credential (`ssh-keyscan`).
//! * [`hostkey_trust`] writes the app-owned known_hosts file, and only for the fingerprint the person saw and clicked; a changed key has no trust path.
//! * [`hostkey_forget`] removes the app file's entries of that host and needs the host typed; the user's own `known_hosts` is never edited.

use intely_ssh_trust::knownhosts::{self as kh, HostKeyStatus, ScannedKey};
use serde::Serialize;

use super::{Ctx, ManageError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HostKeyState {
    Unknown,
    Known,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyEntry {
    pub key_type: String,
    pub fingerprint: String,
    /// The OpenSSH randomart (11 lines), when `ssh-keygen` could draw it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub randomart: Option<String>,
}

/// A key that is saved for the host: where (`app`: this app's file, `user`: `~/.ssh/known_hosts`, `system`: `/etc/ssh/ssh_known_hosts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedKey {
    pub key_type: String,
    pub fingerprint: String,
    pub source: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyReport {
    pub host: String,
    pub port: u16,
    pub status: HostKeyState,
    pub offered: Vec<HostKeyEntry>,
    pub saved: Vec<SavedKey>,
}

fn entries(ctx: &Ctx<'_>, host: &str, port: u16) -> Result<Vec<SavedKey>> {
    let mut out: Vec<SavedKey> = Vec::new();
    for (source, file) in ctx.known_files() {
        ctx.check_process(ctx.tools.keygen)?;
        let found = kh::lookup_entries(ctx.runner, ctx.tools, std::slice::from_ref(&file), host, port)?;
        for k in found {
            if !out.iter().any(|o| o.fingerprint == k.fingerprint && o.source == source) {
                out.push(SavedKey { key_type: k.key_type, fingerprint: k.fingerprint, source });
            }
        }
    }
    Ok(out)
}

/// The randomart of each key, drawn by `ssh-keygen -l -v` from a file that is written (0600) in the work folder and removed at once. A key
/// that cannot be drawn has none: the fingerprint is what the person compares.
fn randomart(ctx: &Ctx<'_>, host: &str, port: u16, key: &ScannedKey) -> Option<String> {
    ctx.check_process(ctx.tools.keygen).ok()?;
    let file = ctx.work_dir.join(format!("art-{}", key.fingerprint.trim_start_matches("SHA256:").chars().filter(char::is_ascii_alphanumeric).take(16).collect::<String>()));
    ctx.check_write(&file).ok()?;
    write_private(&file, &format!("{} {} {}\n", kh::host_pattern(host, port), key.key_type, key.b64)).ok()?;
    let args = kh::fingerprint_art_args(&file).ok()?;
    let out = ctx.runner.run(ctx.tools.keygen, &args, std::time::Duration::from_secs(5));
    let _ = std::fs::remove_file(&file);
    let out = out.ok()?;
    (out.code == Some(0)).then(|| kh::parse_randomart(&String::from_utf8_lossy(&out.stdout))).flatten()
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?.write_all(text.as_bytes())
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    std::fs::write(path, text)
}

fn state(s: HostKeyStatus) -> HostKeyState {
    match s {
        HostKeyStatus::Unknown => HostKeyState::Unknown,
        HostKeyStatus::Known => HostKeyState::Known,
        HostKeyStatus::Changed => HostKeyState::Changed,
    }
}

/// Wizard step "Host key": asks the server for its keys and compares them with what is saved. No credentials are sent, nothing is written (a
/// short-lived file in the work folder for the randomart, removed at once).
pub fn hostkey_scan(ctx: &Ctx<'_>, host: &str, port: u16) -> Result<HostKeyReport> {
    kh::check_target(host, port)?;
    ctx.check_process(ctx.tools.keyscan)?;
    let scanned = kh::scan_host_key(ctx.runner, ctx.tools, host, port)?;
    let saved = entries(ctx, host, port)?;
    let as_scanned: Vec<ScannedKey> = saved
        .iter()
        .map(|s| ScannedKey { key_type: s.key_type.clone(), b64: String::new(), fingerprint: s.fingerprint.clone() })
        .collect();
    let status = state(kh::classify_status(&as_scanned, &scanned));
    let offered = scanned
        .iter()
        .enumerate()
        .map(|(i, k)| HostKeyEntry { key_type: k.key_type.clone(), fingerprint: k.fingerprint.clone(), randomart: if i < 3 { randomart(ctx, host, port, k) } else { None } })
        .collect();
    Ok(HostKeyReport { host: host.to_ascii_lowercase(), port, status, offered, saved })
}

/// The explicit Trust click: saves the key with exactly `fingerprint` in the app file. Refused when a key is saved and differs (`hostKeyChanged`).
pub fn hostkey_trust(ctx: &Ctx<'_>, host: &str, port: u16, fingerprint: &str) -> Result<()> {
    kh::check_trust_request(host, port, fingerprint)?;
    ctx.check_process(ctx.tools.keyscan)?;
    ctx.check_write(ctx.app_known_hosts)?;
    let files: Vec<_> = ctx.known_files().into_iter().map(|(_, f)| f).collect();
    kh::trust_host_key(ctx.runner, ctx.tools, host, port, fingerprint, ctx.app_known_hosts, &files)?;
    Ok(())
}

/// Removes this host's entries from the app file. The person has typed the host name; the user's own file is never edited (an entry there is
/// reported by [`hostkey_scan`] with `source: "user"` and the person removes it with `ssh-keygen -R`). Returns the fingerprints removed.
pub fn hostkey_forget(ctx: &Ctx<'_>, host: &str, port: u16, typed: &str) -> Result<Vec<String>> {
    kh::check_forget_request(host, port)?;
    if typed.trim() != host {
        return Err(ManageError::new("typedHostMismatch", "The host name you typed does not match; nothing was removed."));
    }
    ctx.check_process(ctx.tools.keygen)?;
    ctx.check_write(ctx.app_known_hosts)?;
    let gone = kh::forget_host_key(ctx.runner, ctx.tools, host, port, ctx.app_known_hosts)?;
    Ok(gone.old)
}
