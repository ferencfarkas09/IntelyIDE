//! App-owned known_hosts, host-key scan, status and trust (T4a).
//!
//! The host key of the bastion is verified by ssh itself (`StrictHostKeyChecking=yes`) against the app-owned file
//! `mongo_known_hosts` plus the user's own `~/.ssh/known_hosts` (read only here). The parsing, the line building, the file writes and
//! the changed-key refusal live in `intely-ssh-trust` (`crates/ssh_trust`), shared with the managed servers; this module adds what
//! only the studio has: the jail gate, the `ssh -G` resolution, the environment of the OpenSSH tools and the studio's error codes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use intely_ssh_trust::knownhosts as core;
use intely_ssh_trust::{ToolOutput, ToolRunner, Tools};

pub use intely_ssh_trust::knownhosts::{
    b64_decode, b64_encode, host_pattern, known_files, parse_key, parse_keyscan,
    parse_known_entries, ScannedKey, KEY_TYPES, MAX_ENTRIES,
};

use super::ssh::{
    gate, host_key_error, refuse_under_readonly, resolve_host, tcode, Resolved, RunRequest, SshCtx,
};
use crate::api::{ForgetReport, HostKeyStatus, HostKeyView};
use crate::connspec::SshSpec;
use crate::error::{code, Result, StudioError};

fn from_core(s: core::HostKeyStatus) -> HostKeyStatus {
    match s {
        core::HostKeyStatus::Unknown => HostKeyStatus::Unknown,
        core::HostKeyStatus::Known => HostKeyStatus::Known,
        core::HostKeyStatus::Changed => HostKeyStatus::Changed,
    }
}

fn to_core(s: HostKeyStatus) -> core::HostKeyStatus {
    match s {
        HostKeyStatus::Unknown => core::HostKeyStatus::Unknown,
        HostKeyStatus::Known => core::HostKeyStatus::Known,
        HostKeyStatus::Changed => core::HostKeyStatus::Changed,
    }
}

/// Runs the OpenSSH tools the way the tunnel does: through the context's runner, with its environment (no secret, no agent socket).
struct CtxRunner<'a, 'b>(&'a SshCtx<'b>);

impl ToolRunner for CtxRunner<'_, '_> {
    fn run(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> std::io::Result<ToolOutput> {
        let o = self.0.runner.run(&RunRequest {
            program,
            args,
            env: self.0.env,
            stdin: None,
            timeout,
        })?;
        Ok(ToolOutput {
            code: o.code,
            stdout: o.stdout,
            stderr: o.stderr,
            timed_out: o.timed_out,
        })
    }
}

fn tools<'a>(ctx: &'a SshCtx<'_>) -> Tools<'a> {
    Tools {
        keyscan: &ctx.bin.keyscan,
        keygen: &ctx.bin.keygen,
    }
}

fn host_only_spec(host: &str) -> SshSpec {
    SshSpec {
        host: host.to_string(),
        ..Default::default()
    }
}

/// The line that is appended on trust, built from validated parts only.
pub fn known_hosts_line(host: &str, port: u16, key_type: &str, b64: &str) -> Result<String> {
    Ok(core::known_hosts_line(host, port, key_type, b64)?)
}

/// Overall status: `Known` when any scanned key equals an entry; `Changed` when entries exist and none matches (also
/// when they are of another key type: ssh would refuse); `Unknown` when no entry exists.
pub fn classify_status(entries: &[ScannedKey], scanned: &[ScannedKey]) -> HostKeyStatus {
    from_core(core::classify_status(entries, scanned))
}

/// Only an unknown key may be trusted from the UI. `Changed` has no trust path.
pub fn trust_allowed(status: HostKeyStatus) -> bool {
    core::trust_allowed(to_core(status))
}

/// `ssh-keyscan -T 5 -p <port> -t ed25519,ecdsa,rsa -- <host>`. Jail-gated; no credentials are ever sent.
pub fn scan_host_key(ctx: &SshCtx<'_>, host: &str, port: u16) -> Result<Vec<ScannedKey>> {
    core::check_target(host, port)?;
    gate(ctx.jail, &host_only_spec(host))?;
    Ok(core::scan_host_key(
        &CtxRunner(ctx),
        tools(ctx),
        host,
        port,
    )?)
}

/// `ssh-keygen -F <pattern> -f <file>` over every file; a missing file or no entry is simply no entry.
pub fn lookup_entries(
    ctx: &SshCtx<'_>,
    files: &[PathBuf],
    host: &str,
    port: u16,
) -> Result<Vec<ScannedKey>> {
    refuse_under_readonly(ctx.jail)?;
    Ok(core::lookup_entries(
        &CtxRunner(ctx),
        tools(ctx),
        files,
        host,
        port,
    )?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyReport {
    pub resolved: Resolved,
    pub status: HostKeyStatus,
    /// Every scanned key; each carries the overall status.
    pub keys: Vec<HostKeyView>,
}

/// `mongo_ssh_hostkey`: resolve with `ssh -G`, scan the resolved `HostName:Port`, look it up in the known files.
/// A bastion reached through `ProxyJump` or `ProxyCommand` cannot be scanned: `tunnel.hostKeyUnscannable`.
pub fn inspect_host_key(
    ctx: &SshCtx<'_>,
    spec: &SshSpec,
    app_file: &Path,
    home_file: Option<&Path>,
) -> Result<HostKeyReport> {
    let resolved = resolve_host(ctx, spec)?;
    if !resolved.scannable() {
        return Err(host_key_error(tcode::HOST_KEY_UNSCANNABLE, "this server is reached through a jump host or proxy command; run ssh to it once in a terminal, then retry"));
    }
    let scanned = scan_host_key(ctx, &resolved.hostname, resolved.port)?;
    let files = known_files(
        app_file,
        home_file,
        super::ssh::config_off(spec, ctx.jail.policy()),
    );
    let entries = lookup_entries(ctx, &files, &resolved.hostname, resolved.port)?;
    let status = classify_status(&entries, &scanned);
    let keys = scanned
        .iter()
        .map(|k| HostKeyView {
            host: resolved.hostname.clone(),
            port: resolved.port,
            key_type: k.key_type.clone(),
            fingerprint: k.fingerprint.clone(),
            status,
        })
        .collect();
    Ok(HostKeyReport {
        resolved,
        status,
        keys,
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Trust and forget (writes: jail-gated, app-owned file only)
// ---------------------------------------------------------------------------------------------------------------------

/// `mongo_ssh_trust`: re-scans, requires a key with exactly `fingerprint`, refuses when the status is `Changed`, builds the
/// line itself and appends it to the app-owned file. `files` are the files ssh consults ([`known_files`]).
pub fn trust_host_key(
    ctx: &SshCtx<'_>,
    host: &str,
    port: u16,
    fingerprint: &str,
    app_file: &Path,
    files: &[PathBuf],
) -> Result<()> {
    core::check_trust_request(host, port, fingerprint)?;
    gate(ctx.jail, &host_only_spec(host))?;
    ctx.jail.check_write(app_file)?;
    refuse_under_readonly(ctx.jail)?;
    Ok(core::trust_host_key(
        &CtxRunner(ctx),
        tools(ctx),
        host,
        port,
        fingerprint,
        app_file,
        files,
    )?)
}

/// `mongo_ssh_forget`: removes only the entries of `host:port` from the app-owned file (`ssh-keygen -R ... -f`), after the
/// user typed the host name. `old` are the removed fingerprints, `current` the fingerprints the server offers now (empty
/// when it cannot be reached).
pub fn forget_host_key(
    ctx: &SshCtx<'_>,
    host: &str,
    port: u16,
    typed_host: &str,
    app_file: &Path,
) -> Result<ForgetReport> {
    core::check_forget_request(host, port)?;
    if !typed_host.trim().eq_ignore_ascii_case(host) {
        return Err(StudioError::new(
            code::CONFIRM,
            "type the host name to forget its saved key",
        ));
    }
    gate(ctx.jail, &host_only_spec(host))?;
    ctx.jail.check_write(app_file)?;
    ctx.jail.check_write(&core::backup_path(app_file))?;
    refuse_under_readonly(ctx.jail)?;
    let done = core::forget_host_key(&CtxRunner(ctx), tools(ctx), host, port, app_file)?;
    Ok(ForgetReport {
        old: done.old,
        current: done.current,
    })
}
