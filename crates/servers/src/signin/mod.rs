//! Management of a server's sign-in, driven by a person in Settings > Servers (the first-login wizard and the recovery actions of the server
//! card): host key scan, trust and forget, key detection and generation, the key install with a one-time password, the password sign-in and
//! the verification. **UI only**: the agent host, the permission broker, the sidecar and the MCP server never name anything in here, and a test
//! (`tests/signin_guard.rs`) keeps it so, like the patch transfer.
//!
//! Nothing here starts a process by itself except through the [`SystemRunner`] (the OpenSSH tools) and [`crate::ssh::Ssh`] (every `ssh`), and
//! both ask the jail first. Every write (the host key file, a generated key) asks the jail too.

pub mod hostkey;
pub mod keys;
pub mod login;
pub mod runner;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use intely_core::jail::{Jail, Mode};
use intely_ssh_trust::{Class, Tools, TrustError};
use serde::Serialize;

pub use hostkey::{hostkey_forget, hostkey_scan, hostkey_trust, HostKeyEntry, HostKeyReport, HostKeyState, SavedKey};
pub use keys::{detect_keys, install_command, keygen, DetectedKey, DetectedKeys, GeneratedKey};
pub use login::{key_install, password_check, state_of, verify, ServerState, VerifyReport};
pub use runner::SystemRunner;

/// A failed management step. `code` is stable (the UI picks its text by it); `message` is plain English, already masked, and safe to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManageError {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
}

impl ManageError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), hint: None }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl std::fmt::Display for ManageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        if let Some(h) = &self.hint {
            write!(f, " ({h})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ManageError {}

pub type Result<T> = std::result::Result<T, ManageError>;

impl From<TrustError> for ManageError {
    fn from(e: TrustError) -> Self {
        use intely_ssh_trust::diag;
        let code = match (e.class, e.diag) {
            (_, diag::HOST_KEY_CHANGED) => "hostKeyChanged",
            (_, diag::NO_SSH) => "noTools",
            (_, diag::NETWORK) => "network",
            (Class::HostKey, _) | (Class::Tunnel, _) => "invalidRequest",
        };
        ManageError::new(code, e.message)
    }
}

impl From<crate::ssh::SshError> for ManageError {
    fn from(e: crate::ssh::SshError) -> Self {
        use crate::ssh::SshErrorKind as K;
        let code = match e.kind {
            K::Jailed => "jailed",
            K::HostKeyChanged => "hostKeyChanged",
            K::HostKeyUnknown | K::HostKey => "hostKeyUnknown",
            K::NeedsSignIn => "needsSignIn",
            K::Auth => "auth",
            K::Timeout | K::Dns | K::Refused => "network",
            K::Other => "ssh",
        };
        let mut m = ManageError::new(code, e.to_string());
        m.hint = e.hint;
        m
    }
}

/// What a management step needs: the OpenSSH tools through a runner, the files it may touch, and the jail.
pub struct Ctx<'a> {
    pub runner: &'a dyn intely_ssh_trust::ToolRunner,
    pub tools: Tools<'a>,
    /// The app-owned known_hosts file (the only one this crate ever writes).
    pub app_known_hosts: &'a Path,
    /// The user's own `~/.ssh/known_hosts` (read only), when it is known.
    pub home_known_hosts: Option<&'a Path>,
    /// `<state>/servers_keys`: generated keys live in `<keys_dir>/<server id>/`.
    pub keys_dir: &'a Path,
    /// The user's home folder (`~/.ssh` is looked at for keys).
    pub home: Option<&'a Path>,
    pub jail: &'a Jail,
    /// Where `ssh-keygen -l -v` reads a key from for the randomart (a private folder, files removed at once).
    pub work_dir: &'a Path,
}

impl Ctx<'_> {
    /// A jail allows no process and no connection (`INTELY_READONLY`), and under `INTELY_E2E` only test doubles and the fixture root.
    pub(crate) fn check_process(&self, tool: &Path) -> Result<()> {
        match self.jail.mode() {
            Mode::Off => Ok(()),
            Mode::ReadOnly => Err(ManageError::new("jailed", "read-only mode (INTELY_READONLY): no OpenSSH tool is started")),
            Mode::E2e if crate::ssh::is_test_double(tool) => Ok(()),
            Mode::E2e => Err(ManageError::new("jailed", "test jail (INTELY_E2E): only a test double of the OpenSSH tools is started")),
        }
    }

    /// A write of the app (the host key file, a key) under a jail: refused read-only, and under the test jail outside the fixture root.
    pub(crate) fn check_write(&self, path: &Path) -> Result<()> {
        match self.jail.mode() {
            Mode::Off => Ok(()),
            Mode::ReadOnly => Err(ManageError::new("jailed", "read-only mode (INTELY_READONLY): nothing is written")),
            Mode::E2e if self.jail.in_fixture(path) => Ok(()),
            Mode::E2e => Err(ManageError::new("jailed", "test jail (INTELY_E2E): a write outside the fixture root is refused")),
        }
    }

    /// The files ssh reads host keys from, with a label for the UI: the app file, the user's own file and the system-wide one.
    pub(crate) fn known_files(&self) -> Vec<(&'static str, PathBuf)> {
        let mut v = vec![("app", self.app_known_hosts.to_path_buf())];
        if let Some(h) = self.home_known_hosts {
            v.push(("user", h.to_path_buf()));
        }
        #[cfg(unix)]
        v.push(("system", PathBuf::from("/etc/ssh/ssh_known_hosts")));
        v
    }
}

/// The process-wide jail (`INTELY_READONLY`, `INTELY_E2E`).
pub fn global_jail() -> Arc<Jail> {
    Jail::global()
}

// ---------------------------------------------------------------------------------------------------------------------
// Paths, tools and what the system can do (no process, no connection)
// ---------------------------------------------------------------------------------------------------------------------

/// What this system can do for the wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub platform: &'static str,
    /// Remember a password in the OS vault, and the one-time password install of a key (askpass through a FIFO).
    pub passwords: bool,
    /// Generate an ed25519 key with `ssh-keygen`.
    pub keygen: bool,
}

pub fn capabilities() -> Capabilities {
    Capabilities { platform: if cfg!(unix) { "unix" } else { "windows" }, passwords: cfg!(unix), keygen: true }
}

/// The files the management steps use, derived from the state folder and the home folder.
#[derive(Debug, Clone)]
pub struct Paths {
    pub app_known_hosts: PathBuf,
    pub home_known_hosts: Option<PathBuf>,
    pub keys_dir: PathBuf,
    pub work_dir: PathBuf,
    pub askpass_dir: PathBuf,
    pub signin_file: PathBuf,
    pub home: Option<PathBuf>,
}

impl Paths {
    pub fn under(data_dir: &Path, home: Option<PathBuf>) -> Self {
        Self {
            app_known_hosts: data_dir.join("servers_known_hosts"),
            home_known_hosts: home.as_ref().map(|h| h.join(".ssh").join("known_hosts")),
            keys_dir: data_dir.join("servers_keys"),
            work_dir: data_dir.join("servers_tmp"),
            askpass_dir: data_dir.join("servers_askpass"),
            signin_file: data_dir.join("servers_signin"),
            home,
        }
    }
}

/// `ssh-keyscan` and `ssh-keygen` as paths: the ones next to the `ssh` program when it is a path to a file with them beside it (a test double
/// brings its own), otherwise the plain names, which the system looks up like it does for `ssh`.
pub fn tool_paths(ssh_bin: &Path) -> (PathBuf, PathBuf) {
    let pick = |name: &str| -> PathBuf {
        let sibling = ssh_bin.parent().filter(|d| !d.as_os_str().is_empty()).map(|d| d.join(name));
        match sibling {
            Some(s) if s.is_file() => s,
            _ => PathBuf::from(name),
        }
    };
    (pick("ssh-keyscan"), pick("ssh-keygen"))
}

/// The host and port ssh is told for an entry: the host part of the destination (a plain host name) and the port (22 when none is written).
pub fn host_port(cfg: &crate::cfg::ServerCfg) -> Option<(String, u16)> {
    let host = cfg.destination.rsplit('@').next()?;
    intely_ssh_trust::host_ok(host).then(|| (host.to_ascii_lowercase(), cfg.port.unwrap_or(22)))
}

/// The key saved for the entry in the app's own file (no process): ed25519 first. For the server card.
pub fn saved_host_key(app_known_hosts: &Path, cfg: &crate::cfg::ServerCfg) -> Option<(String, String)> {
    let (host, port) = host_port(cfg)?;
    intely_ssh_trust::knownhosts::read_app_entries(app_known_hosts, &host, port).into_iter().next().map(|k| (k.key_type, k.fingerprint))
}

/// Removes what the app made for server `id` in its state folder (a generated key and its folder). A key in `~/.ssh` is the person's and stays.
pub fn remove_generated_key(keys_dir: &Path, id: &str) {
    if crate::cfg::validate_id(id).is_ok() {
        let _ = std::fs::remove_dir_all(keys_dir.join(id));
    }
}

impl Paths {
    /// Makes the folders the steps write in (0700 on Unix): the work folder, the folder of generated keys and the folder of the known_hosts file.
    /// Only a command that has asked the jail calls this.
    pub fn ensure_private_dirs(&self) -> std::io::Result<()> {
        for d in [&self.work_dir, &self.keys_dir] {
            make_private(d)?;
        }
        if let Some(p) = self.app_known_hosts.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(p)?;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn make_private(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn make_private(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// The OpenSSH tools with the real process runner, owning their paths so a [`Ctx`] can borrow them.
#[derive(Debug, Clone)]
pub struct Toolbox {
    keyscan: PathBuf,
    keygen: PathBuf,
    runner: SystemRunner,
}

impl Toolbox {
    pub fn for_ssh(ssh_bin: &Path) -> Self {
        let (keyscan, keygen) = tool_paths(ssh_bin);
        Self { keyscan, keygen, runner: SystemRunner }
    }

    pub fn ctx<'a>(&'a self, paths: &'a Paths, jail: &'a Jail) -> Ctx<'a> {
        Ctx {
            runner: &self.runner,
            tools: Tools { keyscan: &self.keyscan, keygen: &self.keygen },
            app_known_hosts: &paths.app_known_hosts,
            home_known_hosts: paths.home_known_hosts.as_deref(),
            keys_dir: &paths.keys_dir,
            home: paths.home.as_deref(),
            jail,
            work_dir: &paths.work_dir,
        }
    }
}
