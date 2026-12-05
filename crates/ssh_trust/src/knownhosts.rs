//! App-owned known_hosts, host-key scan, status and trust.
//!
//! The host key of a server is verified by ssh itself (`StrictHostKeyChecking=yes`) against an app-owned file plus the user's own
//! `~/.ssh/known_hosts` (read only here). This module only helps the user decide on a NEW key: it scans (`ssh-keyscan`), looks entries up (`ssh-keygen -F`) and, after an explicit confirmation bound
//! to a fresh scan, appends a line **it builds itself** from validated parts (scanned text is never appended verbatim,
//! so no wildcard, `@cert-authority` or marker can be smuggled in). A changed key has no trust path.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::{diag, host_ok, sanitize_stderr, Result, ToolOutput, ToolRunner, Tools, TrustError};

fn tunnel_error(d: &'static str, m: impl std::fmt::Display) -> TrustError {
    TrustError::tunnel(d, m)
}
fn host_key_error(d: &'static str, m: impl std::fmt::Display) -> TrustError {
    TrustError::host_key(d, m)
}

/// Whether a host key is saved, and whether it matches what the server offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyStatus {
    Unknown,
    Known,
    Changed,
}

/// The entries of the app-owned file are capped.
pub const MAX_ENTRIES: usize = 256;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_B64: usize = 8192;
/// Key types accepted from a scan, in the order the UI prefers them.
pub const KEY_TYPES: [&str; 5] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "ssh-rsa",
];

// ---------------------------------------------------------------------------------------------------------------------
// Base64 (std only; the keys are small)
// ---------------------------------------------------------------------------------------------------------------------

const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8], pad: bool) -> String {
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(ALPHA[(n >> 18 & 63) as usize] as char);
        out.push(ALPHA[(n >> 12 & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHA[(n >> 6 & 63) as usize] as char);
        } else if pad {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHA[(n & 63) as usize] as char);
        } else if pad {
            out.push('=');
        }
    }
    out
}

/// Strict standard-alphabet decoder: padded, canonical (re-encoding gives back the input), no whitespace.
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || s.len() % 4 != 0 {
        return None;
    }
    let trimmed = s.trim_end_matches('=');
    if s.len() - trimmed.len() > 2 {
        return None;
    }
    let (mut buf, mut bits, mut out) = (0u32, 0u32, Vec::with_capacity(s.len() * 3 / 4));
    for c in trimmed.bytes() {
        let v = ALPHA.iter().position(|a| *a == c)? as u32;
        buf = (buf << 6 | v) & 0xFFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits & 0xFF) as u8);
        }
    }
    (b64_encode(&out, true) == s).then_some(out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedKey {
    pub key_type: String,
    /// Canonical padded base64 of the key blob.
    pub b64: String,
    /// `SHA256:` plus unpadded base64 of the SHA-256 of the blob (what `ssh-keygen -l` prints).
    pub fingerprint: String,
}

/// Validates a key: a known type, canonical base64, and a blob whose embedded type string equals `key_type`.
pub fn parse_key(key_type: &str, b64: &str) -> Option<ScannedKey> {
    if !KEY_TYPES.contains(&key_type) || b64.len() > MAX_B64 {
        return None;
    }
    let blob = b64_decode(b64)?;
    if blob.len() < 4 {
        return None;
    }
    let n = u32::from_be_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
    if blob.get(4..4 + n)? != key_type.as_bytes() {
        return None;
    }
    Some(ScannedKey {
        key_type: key_type.to_string(),
        b64: b64_encode(&blob, true),
        fingerprint: format!("SHA256:{}", b64_encode(&Sha256::digest(&blob), false)),
    })
}

fn parse_lines(text: &str, skip_markers: bool) -> Vec<ScannedKey> {
    let mut out: Vec<ScannedKey> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || (skip_markers && line.starts_with('@')) {
            continue;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 {
            continue;
        }
        if let Some(k) = parse_key(f[1], f[2]) {
            if !out.iter().any(|o| o.fingerprint == k.fingerprint) && out.len() < 16 {
                out.push(k);
            }
        }
    }
    out
}

/// The keys in `ssh-keyscan` output (the host column is ignored: it is rebuilt from the validated host).
pub fn parse_keyscan(text: &str) -> Vec<ScannedKey> {
    let mut v = parse_lines(text, true);
    v.sort_by_key(|k| KEY_TYPES.iter().position(|t| *t == k.key_type));
    v
}

/// The keys in `ssh-keygen -F` output. Marker lines (`@revoked`, `@cert-authority`) never count as a match.
pub fn parse_known_entries(text: &str) -> Vec<ScannedKey> {
    parse_lines(text, true)
}

/// The `known_hosts` host field ssh matches: `host` on port 22, `[host]:port` otherwise.
pub fn host_pattern(host: &str, port: u16) -> String {
    let h = host.to_ascii_lowercase();
    if port == 22 {
        h
    } else {
        format!("[{h}]:{port}")
    }
}

/// The line that is appended on trust, built from validated parts only.
pub fn known_hosts_line(host: &str, port: u16, key_type: &str, b64: &str) -> Result<String> {
    if !host_ok(host) || port == 0 {
        return Err(host_key_error(diag::CONFIG, "the host is not valid"));
    }
    let key = parse_key(key_type, b64)
        .ok_or_else(|| host_key_error(diag::CONFIG, "the host key is not valid"))?;
    Ok(format!(
        "{} {} {}\n",
        host_pattern(host, port),
        key.key_type,
        key.b64
    ))
}

/// Overall status: `Known` when any scanned key equals an entry; `Changed` when entries exist and none matches (also
/// when they are of another key type: ssh would refuse); `Unknown` when no entry exists.
pub fn classify_status(entries: &[ScannedKey], scanned: &[ScannedKey]) -> HostKeyStatus {
    if entries.is_empty() {
        HostKeyStatus::Unknown
    } else if scanned
        .iter()
        .any(|s| entries.iter().any(|e| e.fingerprint == s.fingerprint))
    {
        HostKeyStatus::Known
    } else {
        HostKeyStatus::Changed
    }
}

/// Only an unknown key may be trusted from the UI. `Changed` has no trust path.
pub fn trust_allowed(status: HostKeyStatus) -> bool {
    status == HostKeyStatus::Unknown
}

/// The files ssh consults (and `ssh-keygen -F` must look in): the app file, plus `~/.ssh/known_hosts` unless the ssh
/// config is off (`-F /dev/null`, always so under a jail).
pub fn known_files(app_file: &Path, home_file: Option<&Path>, config_off: bool) -> Vec<PathBuf> {
    let mut v = vec![app_file.to_path_buf()];
    if let (false, Some(h)) = (config_off, home_file) {
        v.push(h.to_path_buf());
    }
    v
}

// ---------------------------------------------------------------------------------------------------------------------
// Scan, lookup (OpenSSH tools through the caller's runner)
// ---------------------------------------------------------------------------------------------------------------------

/// A host and port that may be scanned, looked up, trusted or forgotten.
pub fn check_target(host: &str, port: u16) -> Result<()> {
    if !host_ok(host) || port == 0 {
        return Err(host_key_error(diag::CONFIG, "the host is not valid"));
    }
    Ok(())
}

/// A trust request: a valid target and a `SHA256:` fingerprint.
pub fn check_trust_request(host: &str, port: u16, fingerprint: &str) -> Result<()> {
    if !host_ok(host) || port == 0 || !valid_fingerprint(fingerprint) {
        return Err(host_key_error(
            diag::CONFIG,
            "the host key request is not valid",
        ));
    }
    Ok(())
}

/// A forget request: a valid target (the typed-host confirmation is the caller's).
pub fn check_forget_request(host: &str, port: u16) -> Result<()> {
    if !host_ok(host) || port == 0 {
        return Err(host_key_error(
            diag::CONFIG,
            "the host key request is not valid",
        ));
    }
    Ok(())
}

fn run_tool(
    runner: &dyn ToolRunner,
    program: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<ToolOutput> {
    runner
        .run(program, args, timeout)
        .map_err(|_| tunnel_error(diag::NO_SSH, "an OpenSSH tool could not be started"))
}

/// `ssh-keyscan -T 5 -p <port> -t ed25519,ecdsa,rsa -- <host>`. No credentials are ever sent. The caller gates the connection.
pub fn scan_host_key(
    runner: &dyn ToolRunner,
    tools: Tools<'_>,
    host: &str,
    port: u16,
) -> Result<Vec<ScannedKey>> {
    check_target(host, port)?;
    let args: Vec<String> = ["-T", "5", "-p"]
        .iter()
        .map(|s| s.to_string())
        .chain([
            port.to_string(),
            "-t".into(),
            "ed25519,ecdsa,rsa".into(),
            "--".into(),
            host.to_string(),
        ])
        .collect();
    let out = run_tool(runner, tools.keyscan, &args, Duration::from_secs(15))?;
    let keys = parse_keyscan(&String::from_utf8_lossy(&out.stdout));
    if keys.is_empty() {
        let why = sanitize_stderr(&out.stderr);
        return Err(tunnel_error(
            diag::NETWORK,
            format!(
                "no host key was received{}",
                if why.is_empty() {
                    String::new()
                } else {
                    format!(": {}", why.trim())
                }
            ),
        ));
    }
    Ok(keys)
}

/// `ssh-keygen -F <pattern> -f <file>` over every file; a missing file or no entry is simply no entry.
pub fn lookup_entries(
    runner: &dyn ToolRunner,
    tools: Tools<'_>,
    files: &[PathBuf],
    host: &str,
    port: u16,
) -> Result<Vec<ScannedKey>> {
    let pattern = host_pattern(host, port);
    let mut all: Vec<ScannedKey> = Vec::new();
    for f in files {
        let f = f
            .to_str()
            .ok_or_else(|| tunnel_error(diag::CONFIG, "a known_hosts path is not valid text"))?;
        let args = vec![
            "-F".to_string(),
            pattern.clone(),
            "-f".to_string(),
            f.to_string(),
        ];
        let out = run_tool(runner, tools.keygen, &args, Duration::from_secs(5))?;
        if out.timed_out {
            return Err(tunnel_error(diag::CONFIG, "ssh-keygen did not answer"));
        }
        if out.code == Some(0) {
            for k in parse_known_entries(&String::from_utf8_lossy(&out.stdout)) {
                if !all.iter().any(|o| o.fingerprint == k.fingerprint) {
                    all.push(k);
                }
            }
        }
    }
    Ok(all)
}

// ---------------------------------------------------------------------------------------------------------------------
// Trust and forget (writes: the caller gates them; app-owned file only)
// ---------------------------------------------------------------------------------------------------------------------

fn valid_fingerprint(f: &str) -> bool {
    f.strip_prefix("SHA256:")
        .is_some_and(|r| r.len() == 43 && r.bytes().all(|c| ALPHA.contains(&c)))
}

fn count_entries(path: &Path) -> Result<usize> {
    match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_FILE_BYTES => Err(host_key_error(
            diag::CONFIG,
            "the saved host key file is too large",
        )),
        Ok(_) => {
            let text = std::fs::read_to_string(path).map_err(|_| {
                host_key_error(diag::CONFIG, "the saved host key file could not be read")
            })?;
            Ok(text
                .lines()
                .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
                .count())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(_) => Err(host_key_error(
            diag::CONFIG,
            "the saved host key file could not be read",
        )),
    }
}

#[cfg(unix)]
fn append_line(path: &Path, line: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let fail = |m: &str| host_key_error(diag::CONFIG, m);
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| fail("the saved host key file could not be opened"))?;
    if !f
        .metadata()
        .map_err(|_| fail("the saved host key file could not be read"))?
        .is_file()
    {
        return Err(fail("the saved host key file is not a regular file"));
    }
    // a file that does not end in a newline would glue our line onto its last one
    let needs_nl = std::fs::read(path)
        .map(|b| !b.is_empty() && b.last() != Some(&b'\n'))
        .unwrap_or(false);
    let data = if needs_nl {
        format!("\n{line}")
    } else {
        line.to_string()
    };
    f.write_all(data.as_bytes())
        .map_err(|_| fail("the host key could not be saved"))
}

/// Windows: the same promises without `O_NOFOLLOW`/append. The file is never written in place: the new content (the old one plus the
/// line) goes to a fresh file next to it (`create_new`, so nothing is followed or overwritten) and replaces the old one with one rename.
/// A link or reparse point, a file that is not a regular file and a file over the size cap are refused.
#[cfg(not(unix))]
fn append_line(path: &Path, line: &str) -> Result<()> {
    append_line_atomic(path, line)
}

/// The portable, atomic form of [`append_line`] (compiled everywhere so the Windows path is tested on every platform).
#[cfg_attr(unix, allow(dead_code))]
fn append_line_atomic(path: &Path, line: &str) -> Result<()> {
    use std::io::Write;
    let fail = |m: &str| host_key_error(diag::CONFIG, m);
    let mut content = match std::fs::symlink_metadata(path) {
        Ok(m) => {
            if m.file_type().is_symlink() || is_reparse_point(&m) {
                return Err(fail("the saved host key file is a link"));
            }
            if !m.is_file() {
                return Err(fail("the saved host key file is not a regular file"));
            }
            if m.len() > MAX_FILE_BYTES {
                return Err(fail("the saved host key file is too large"));
            }
            std::fs::read(path).map_err(|_| fail("the saved host key file could not be read"))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return Err(fail("the saved host key file could not be read")),
    };
    // a file that does not end in a newline would glue our line onto its last one
    if !content.is_empty() && content.last() != Some(&b'\n') {
        content.push(b'\n');
    }
    content.extend_from_slice(line.as_bytes());
    if content.len() as u64 > MAX_FILE_BYTES {
        return Err(fail("the saved host key file is too large"));
    }
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(format!(".new{}", std::process::id()));
    let tmp = PathBuf::from(tmp_name);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(&content).and_then(|()| f.sync_all()));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(fail("the host key could not be saved"));
    }
    std::fs::rename(&tmp, path).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        fail("the host key could not be saved")
    })
}

#[cfg(windows)]
fn is_reparse_point(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_: &std::fs::Metadata) -> bool {
    false
}

/// Re-scans, requires a key with exactly `fingerprint`, refuses when the status is `Changed`, builds the line itself and appends it to
/// the app-owned file. `files` are the files ssh consults ([`known_files`]). The caller has validated the request
/// ([`check_trust_request`]) and gated the connection and the write.
pub fn trust_host_key(
    runner: &dyn ToolRunner,
    tools: Tools<'_>,
    host: &str,
    port: u16,
    fingerprint: &str,
    app_file: &Path,
    files: &[PathBuf],
) -> Result<()> {
    check_trust_request(host, port, fingerprint)?;
    let scanned = scan_host_key(runner, tools, host, port)?;
    let key = scanned
        .iter()
        .find(|k| k.fingerprint == fingerprint)
        .ok_or_else(|| {
            host_key_error(
                diag::HOST_KEY_CHANGED,
                "the server now offers a different key than the one you confirmed",
            )
        })?;
    let entries = lookup_entries(runner, tools, files, host, port)?;
    match classify_status(&entries, &scanned) {
        HostKeyStatus::Known => return Ok(()),
        s if !trust_allowed(s) => {
            return Err(host_key_error(
                diag::HOST_KEY_CHANGED,
                "the saved key for this server differs; forget it first",
            ))
        }
        _ => {}
    }
    if count_entries(app_file)? >= MAX_ENTRIES {
        return Err(host_key_error(
            diag::CONFIG,
            "the saved host key file is full",
        ));
    }
    append_line(
        app_file,
        &known_hosts_line(host, port, &key.key_type, &key.b64)?,
    )
}

/// The path of the backup `ssh-keygen -R` leaves next to `app_file` (the caller gates its write as well).
pub fn backup_path(app_file: &Path) -> PathBuf {
    let mut backup = app_file.as_os_str().to_os_string();
    backup.push(".old");
    PathBuf::from(backup)
}

/// What [`forget_host_key`] did: `old` are the removed fingerprints, `current` the fingerprints the server offers now (empty when it
/// cannot be reached).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forgotten {
    pub old: Vec<String>,
    pub current: Vec<String>,
}

/// Removes only the entries of `host:port` from the app-owned file (`ssh-keygen -R ... -f`). The caller has validated the request
/// ([`check_forget_request`]), had the host name typed, and gated the connection and the writes.
pub fn forget_host_key(
    runner: &dyn ToolRunner,
    tools: Tools<'_>,
    host: &str,
    port: u16,
    app_file: &Path,
) -> Result<Forgotten> {
    check_forget_request(host, port)?;
    let backup = backup_path(app_file);
    let old: Vec<String> = lookup_entries(runner, tools, &[app_file.to_path_buf()], host, port)?
        .into_iter()
        .map(|k| k.fingerprint)
        .collect();
    if !old.is_empty() {
        let f = app_file
            .to_str()
            .ok_or_else(|| tunnel_error(diag::CONFIG, "a known_hosts path is not valid text"))?;
        let args = vec![
            "-R".to_string(),
            host_pattern(host, port),
            "-f".to_string(),
            f.to_string(),
        ];
        let out = run_tool(runner, tools.keygen, &args, Duration::from_secs(5))?;
        let _ = std::fs::remove_file(&backup);
        if out.timed_out || out.code != Some(0) {
            return Err(host_key_error(
                diag::CONFIG,
                "the saved host key could not be removed",
            ));
        }
    }
    let current = scan_host_key(runner, tools, host, port)
        .map(|v| v.into_iter().map(|k| k.fingerprint).collect())
        .unwrap_or_default();
    Ok(Forgotten { old, current })
}

// ---------------------------------------------------------------------------------------------------------------------
// Reading the app-owned file without a process, randomart, public keys
// ---------------------------------------------------------------------------------------------------------------------

/// The keys saved for `host:port` in a known_hosts file **this app wrote** (plain `host` / `[host]:port` patterns; it never writes hashed names,
/// wildcards or markers, and a line of another shape is ignored here). Read-only and starts no process, so a list of servers can show the saved
/// fingerprint without `ssh-keygen`. A missing, unreadable or oversized file is no entry. The file `ssh` itself uses is the authority at
/// connect time; this is for display.
pub fn read_app_entries(app_file: &Path, host: &str, port: u16) -> Vec<ScannedKey> {
    if check_target(host, port).is_err() {
        return Vec::new();
    }
    let Ok(meta) = std::fs::metadata(app_file) else { return Vec::new() };
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(app_file) else { return Vec::new() };
    let pattern = host_pattern(host, port);
    let mine: String = text
        .lines()
        .filter(|l| l.split_whitespace().next() == Some(pattern.as_str()))
        .map(|l| format!("{l}\n"))
        .collect();
    parse_known_entries(&mine)
}

/// The randomart picture in `ssh-keygen -l -v` output: from the `+---[` line to the closing `+----[` line, trimmed of trailing blanks. `None` when
/// the text has no such picture or one that is not a 9-row box (a hostile tool must not make the UI show arbitrary text).
pub fn parse_randomart(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| l.starts_with("+---["))?;
    let end = start + lines[start..].iter().skip(1).position(|l| l.starts_with("+----["))? + 1;
    let art = &lines[start..=end];
    let width = art[0].chars().count();
    let ok = art.len() == 11
        && width == 19
        && art.iter().all(|l| l.chars().count() == width && l.chars().all(|c| c.is_ascii() && !c.is_ascii_control()))
        && art[1..art.len() - 1].iter().all(|l| l.starts_with('|') && l.ends_with('|'));
    ok.then(|| art.join("\n"))
}

/// The fingerprint of an OpenSSH public key line (`ssh-ed25519 AAAA... comment`).
pub fn public_key_fingerprint(line: &str) -> Option<ScannedKey> {
    let f: Vec<&str> = line.split_whitespace().collect();
    parse_key(f.first()?, f.get(1)?)
}

/// The arguments of `ssh-keygen -l -v -f <file>` (fingerprint and randomart of every key in a file of the known_hosts or public key shape).
pub fn fingerprint_art_args(file: &Path) -> Result<Vec<String>> {
    let f = file
        .to_str()
        .ok_or_else(|| tunnel_error(diag::CONFIG, "a key file path is not valid text"))?;
    Ok(vec!["-l".into(), "-v".into(), "-f".into(), f.to_string()])
}

/// The arguments that make a new ed25519 key without a passphrase: `ssh-keygen -q -t ed25519 -N "" -C <comment> -f <file>`. `comment` is limited to
/// `[A-Za-z0-9._@-]` and `file` must not exist yet (`ssh-keygen` would ask before overwriting; the caller checks).
pub fn keygen_args(file: &Path, comment: &str) -> Result<Vec<String>> {
    let f = file
        .to_str()
        .ok_or_else(|| tunnel_error(diag::CONFIG, "a key file path is not valid text"))?;
    let ok = !comment.is_empty()
        && comment.len() <= 64
        && !comment.starts_with('-')
        && comment.chars().all(|c| c.is_ascii_alphanumeric() || "._@-".contains(c));
    if !ok || f.starts_with('-') || f.chars().any(char::is_control) {
        return Err(tunnel_error(diag::CONFIG, "the key request is not valid"));
    }
    Ok(["-q", "-t", "ed25519", "-N", "", "-C", comment, "-f", f].iter().map(|s| s.to_string()).collect())
}

#[cfg(test)]
mod append_tests {
    use super::*;

    const LINE: &str = "host.example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl\n";

    #[test]
    fn the_portable_append_creates_keeps_and_separates_lines() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("servers_known_hosts");
        append_line_atomic(&f, LINE).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), LINE);
        // a file whose last line has no newline: the new line must not be glued onto it
        std::fs::write(&f, "old.example.com ssh-ed25519 AAAA").unwrap();
        append_line_atomic(&f, LINE).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), format!("old.example.com ssh-ed25519 AAAA\n{LINE}"));
        // nothing is left behind next to it
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
    }

    #[test]
    fn the_portable_append_refuses_a_directory_a_huge_file_and_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("a_dir");
        std::fs::create_dir(&d).unwrap();
        assert!(append_line_atomic(&d, LINE).is_err());
        let big = dir.path().join("big");
        std::fs::write(&big, vec![b'#'; (MAX_FILE_BYTES + 1) as usize]).unwrap();
        assert!(append_line_atomic(&big, LINE).is_err());
        assert_eq!(std::fs::metadata(&big).unwrap().len(), MAX_FILE_BYTES + 1, "left as it was");
        #[cfg(unix)]
        {
            let target = dir.path().join("target");
            std::fs::write(&target, "x\n").unwrap();
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(append_line_atomic(&link, LINE).is_err());
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "x\n", "the link's target is not touched");
        }
    }
}
