//! Keys: which private keys the person has, a new ed25519 key for one server, and the command for installing it by hand.

use std::path::{Path, PathBuf};

use intely_ssh_trust::knownhosts as kh;
use serde::Serialize;

use super::{Ctx, ManageError, Result};
use crate::cfg::ServerCfg;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedKey {
    pub path: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedKeys {
    pub keys: Vec<DetectedKey>,
    pub agent: bool,
}

/// The private key files in `<home>/.ssh` (a regular file whose first line says it is a private key; the file is never read further), with the
/// type and fingerprint of the `.pub` next to it when there is one. Starts no process. `agent` = `SSH_AUTH_SOCK` is set.
pub fn detect_keys(home: Option<&Path>, agent: bool) -> DetectedKeys {
    let mut keys = Vec::new();
    if let Some(dir) = home.map(|h| h.join(".ssh")) {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map(|rd| rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.sort();
        for name in names {
            if keys.len() >= 32 || name.ends_with(".pub") || name.starts_with('.') || name.chars().any(char::is_control) {
                continue;
            }
            let path = dir.join(&name);
            let is_key = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) && is_private_key(&path);
            if !is_key {
                continue;
            }
            let public = std::fs::read_to_string(dir.join(format!("{name}.pub"))).ok().and_then(|t| t.lines().find_map(kh::public_key_fingerprint));
            keys.push(DetectedKey {
                path: path.to_string_lossy().into_owned(),
                name,
                key_type: public.as_ref().map(|k| k.key_type.clone()),
                fingerprint: public.map(|k| k.fingerprint),
            });
        }
    }
    DetectedKeys { keys, agent }
}

fn is_private_key(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 40];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let t = String::from_utf8_lossy(&head[..n]);
    t.starts_with("-----BEGIN ") && t.contains("PRIVATE KEY")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedKey {
    pub path: String,
    pub public_key: String,
    pub fingerprint: String,
    /// `state` (the IDE's own folder) or `ssh` (`~/.ssh`, only when asked).
    pub location: &'static str,
}

/// Where the key of server `id` goes.
pub fn key_path(ctx: &Ctx<'_>, id: &str, in_ssh_dir: bool) -> Result<PathBuf> {
    crate::cfg::validate_id(id).map_err(|e| ManageError::new("invalidRequest", e.to_string()))?;
    if in_ssh_dir {
        let home = ctx.home.ok_or_else(|| ManageError::new("invalidRequest", "The home folder is not known, so ~/.ssh cannot be used."))?;
        Ok(home.join(".ssh").join(format!("intelyide_{id}_ed25519")))
    } else {
        Ok(ctx.keys_dir.join(id).join("id_ed25519"))
    }
}

/// Makes an ed25519 key without a passphrase for server `id` (`ssh-keygen`), in the state folder or, when asked, in `~/.ssh`. The private key is
/// 0600 and never leaves its file; an existing file is never overwritten (`keyExists`). The key is not installed anywhere.
pub fn keygen(ctx: &Ctx<'_>, id: &str, in_ssh_dir: bool) -> Result<GeneratedKey> {
    let path = key_path(ctx, id, in_ssh_dir)?;
    ctx.check_process(ctx.tools.keygen)?;
    ctx.check_write(&path)?;
    let pub_path = PathBuf::from(format!("{}.pub", path.display()));
    if path.exists() || pub_path.exists() {
        return Err(ManageError::new("keyExists", "A key for this server already exists; it was not replaced."));
    }
    let dir = path.parent().ok_or_else(|| ManageError::new("invalidRequest", "The key path is not valid."))?;
    make_private_dir(dir, in_ssh_dir)?;
    let args = kh::keygen_args(&path, &format!("intelyide-{id}"))?;
    let out = ctx.runner.run(ctx.tools.keygen, &args, std::time::Duration::from_secs(30)).map_err(|_| ManageError::new("noTools", "ssh-keygen could not be started."))?;
    if out.code != Some(0) || out.timed_out {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&pub_path);
        return Err(ManageError::new("keyFailed", format!("ssh-keygen did not make a key{}", why(&out.stderr))));
    }
    let public = std::fs::read_to_string(&pub_path).ok().and_then(|t| t.lines().next().map(str::to_string)).and_then(|l| kh::public_key_fingerprint(&l).map(|k| (l, k)));
    let Some((line, key)) = public else {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&pub_path);
        return Err(ManageError::new("keyFailed", "ssh-keygen made no usable public key."));
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).is_err() {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(&pub_path);
            return Err(ManageError::new("keyFailed", "The private key file could not be made private (0600), so it was removed."));
        }
    }
    Ok(GeneratedKey { path: path.to_string_lossy().into_owned(), public_key: line, fingerprint: key.fingerprint, location: if in_ssh_dir { "ssh" } else { "state" } })
}

fn why(stderr: &[u8]) -> String {
    let t = intely_ssh_trust::sanitize_stderr(stderr);
    let t = t.trim();
    if t.is_empty() {
        String::new()
    } else {
        format!(": {}", t.chars().take(300).collect::<String>())
    }
}

#[cfg(unix)]
fn make_private_dir(dir: &Path, existing_ok: bool) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let fail = |m: &str| ManageError::new("keyFailed", m.to_string());
    if existing_ok {
        // `~/.ssh` is the person's own folder: made when missing (0700), never re-moded
        return match std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir) {
            Ok(()) => Ok(()),
            Err(_) => Err(fail("The folder ~/.ssh could not be made.")),
        };
    }
    if let Some(parent) = dir.parent() {
        std::fs::DirBuilder::new().mode(0o700).recursive(true).create(parent).map_err(|_| fail("The key folder could not be made."))?;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir).map_err(|_| fail("The key folder could not be made."))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|_| fail("The key folder could not be made private."))
}

#[cfg(not(unix))]
fn make_private_dir(dir: &Path, _existing_ok: bool) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(|_| ManageError::new("keyFailed", "The key folder could not be made."))
}

/// What the person types in their own terminal to install the public key of the entry (Windows, or when the password route is not wanted). The
/// key text is not in the command: the command reads the `.pub` file.
pub fn install_command(cfg: &ServerCfg) -> Result<String> {
    let file = cfg.identity_file.as_deref().ok_or_else(|| ManageError::new("invalidRequest", "This server has no key yet."))?;
    let target = &cfg.destination;
    let port = cfg.port.map(|p| format!("-p {p} ")).unwrap_or_default();
    let remote = "umask 077; mkdir -p ~/.ssh && cat >> ~/.ssh/authorized_keys";
    Ok(if cfg!(windows) || file.as_bytes().get(1) == Some(&b':') {
        format!("type \"{file}.pub\" | ssh {port}{target} \"{remote}\"")
    } else {
        format!("cat {} | ssh {port}{target} '{remote}'", crate::quote::sh_quote(&format!("{file}.pub")))
    })
}
