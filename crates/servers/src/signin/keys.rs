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

/// The `authorized_keys` line of the entry's key: type and key of its `.pub` file and a fixed comment, so nothing else can travel in it.
pub(super) fn public_key_line(cfg: &ServerCfg) -> Result<String> {
    let file = cfg.identity_file.as_deref().ok_or_else(|| ManageError::new("invalidRequest", "This server has no key yet."))?;
    let text = std::fs::read_to_string(format!("{file}.pub")).map_err(|_| ManageError::new("keyFailed", "The public key file could not be read."))?;
    let key = text.lines().find_map(kh::public_key_fingerprint).ok_or_else(|| ManageError::new("keyFailed", "The public key file does not hold a usable key."))?;
    Ok(format!("{} {} intelyide-{}", key.key_type, key.b64, cfg.id))
}

/// The one remote script that installs a key line, used by the in-app install (over the one-time password) and by the command for the person's own
/// terminal, so both behave alike: the folder is 0700 and the file 0600, a line that is already there is not added again, and a last line without a
/// newline does not get the new key glued on. It is ONE line without a quote or a line break (the line is limited to the characters of a key line), so
/// it travels the same through `sh -s`, a POSIX shell's single quotes and PowerShell's.
pub(super) fn install_script(line: &str) -> Result<String> {
    if line.is_empty() || !line.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'+' | b'/' | b'=' | b'-' | b'_' | b'.' | b'@')) {
        return Err(ManageError::new("keyFailed", "The public key line holds a character that cannot be installed."));
    }
    Ok(format!(
        "umask 077; mkdir -p \"$HOME/.ssh\" || exit 11; chmod 700 \"$HOME/.ssh\" 2>/dev/null; f=\"$HOME/.ssh/authorized_keys\"; touch \"$f\" || exit 12; chmod 600 \"$f\" 2>/dev/null; line=\"{line}\"; if grep -qxF -- \"$line\" \"$f\"; then echo intely-already; exit 0; fi; [ -s \"$f\" ] && [ \"$(tail -c 1 \"$f\" | wc -l)\" -eq 0 ] && echo >> \"$f\"; printf \"%s\\n\" \"$line\" >> \"$f\" || exit 13; echo intely-added"
    ))
}

/// What the person types in their own terminal to install the public key of the entry (Windows, or when the password route is not wanted): the
/// script above is piped to `sh -s` on the server, so no remote login shell matters. The key line is in the command (a public key); no path of
/// the person's machine is, so no character of it can be interpreted by the local shell. On Windows the command is for PowerShell.
pub fn install_command(cfg: &ServerCfg) -> Result<String> {
    let line = public_key_line(cfg)?;
    let script = install_script(&line)?;
    let file = cfg.identity_file.as_deref().unwrap_or_default();
    Ok(terminal_command(&script, &cfg.destination, cfg.port, cfg!(windows) || file.as_bytes().get(1) == Some(&b':')))
}

/// The command of [`install_command`] for a POSIX shell, or (`powershell`) for PowerShell.
fn terminal_command(script: &str, destination: &str, port: Option<u16>, powershell: bool) -> String {
    let quote = |s: &str| if powershell { format!("'{}'", s.replace('\'', "''")) } else { crate::quote::sh_quote(s) };
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'@' | b'.' | b'-' | b'_' | b':'));
    let target = if plain(destination) { destination.to_string() } else { quote(destination) };
    let port = port.map(|p| format!("-p {p} ")).unwrap_or_default();
    if powershell {
        format!("{} | ssh {port}{target} 'sh -s'", quote(script))
    } else {
        format!("printf '%s\\n' {} | ssh {port}{target} 'sh -s'", quote(script))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_powershell_form_quotes_with_single_quotes_and_holds_no_local_path() {
        let script = install_script("ssh-ed25519 AAAAC3Nz intelyide-big").unwrap();
        let c = terminal_command(&script, "dev@big[1].example.com", Some(2222), true);
        assert!(c.starts_with("'umask 077; ") && c.ends_with("' | ssh -p 2222 'dev@big[1].example.com' 'sh -s'"), "{c}");
        assert!(!c.contains("type ") && !c.contains("C:"), "{c}");
        assert_eq!(terminal_command(&script, "o'neil@h", None, true).matches("''").count(), 1, "a quote in the destination is doubled for PowerShell");
        // nothing but a key line can become part of the script
        for bad in ["a\"; rm -rf ~; \"", "a'b", "a\nb", "a$HOME", "a`id`", ""] {
            assert!(install_script(bad).is_err(), "{bad:?}");
        }
    }
}
