//! Credentials for the servers whose `auth` is `password`: the injected [`Credentials`] trait, the secret type, the "Needs sign-in" flags and
//! the askpass session that hands ONE password to ONE `ssh` through a FIFO.
//!
//! The rules, all of them enforced here or in [`crate::ssh::Ssh`] (every way to start `ssh` goes through it):
//!
//! * A password is read from the vault only at the moment `ssh` is about to start, travels through a FIFO in a private folder (never an
//!   argument, never an environment variable, never a file) and is written exactly once.
//! * One attempt: `NumberOfPasswordPrompts=1`, and the FIFO is gone after the first read, so a second prompt gets nothing. Nothing retries.
//! * A failed login sets "Needs sign-in" for that server, and while it is set **no** `ssh` is started for it (polling, probes, runs): only the
//!   person's own sign-in clears it. The flag is kept in a file, so a restart does not start the attempts again.
//! * Everything `ssh` prints is passed through the [`crate::mask::Masker`] with the password in it before it is kept, shown or put in an error.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use zeroize::Zeroizing;

use crate::ssh::{SshError, SshErrorKind};

/// A password. `Debug` prints a placeholder, there is no `Display` and no `Clone`, and the memory is zeroed when it is dropped.
pub struct Password(Zeroizing<String>);

impl Password {
    /// 1 to 1000 bytes without a line break or NUL (what ssh can read through askpass). Pass an owned `String` where there is one (it is moved in and
    /// zeroed with this value); a `&str` is copied, and the caller's own copy is theirs to zero.
    pub fn new(value: impl Into<String>) -> Result<Self, SshError> {
        let value = Zeroizing::new(value.into());
        intely_ssh_trust::askpass::check_secret(&value).map_err(|e| SshError::invalid(e.message))?;
        Ok(Self(value))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password([redacted])")
    }
}

/// The vault key of a server's password. The only place it is saved.
pub fn password_key(server_id: &str) -> String {
    format!("servers/{server_id}/password")
}

/// What `ssh` needs from the app for a `password` server. Injected into [`crate::ssh::Ssh`]; implemented by the app over the OS vault.
pub trait Credentials: Send + Sync + fmt::Debug {
    /// The saved password of this server; `Ok(None)` when none is saved.
    fn password(&self, server_id: &str) -> Result<Option<Password>, String>;
    /// "Needs sign-in" is set for this server: no `ssh` may be started for it.
    fn needs_sign_in(&self, server_id: &str) -> bool;
    /// Sets or clears "Needs sign-in" (a failed login sets it; only a sign-in by the person clears it).
    fn set_needs_sign_in(&self, server_id: &str, needed: bool);
}

/// Where passwords live: the OS vault (a `SecretStore` in the app). The trait keeps this crate free of the settings crate.
pub trait PasswordVault: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<Password>, String>;
    fn set(&self, key: &str, value: &Password) -> Result<(), String>;
    /// Removing a key that is not there is not an error. `Ok` means the key is really gone from the persistent store (never just from a
    /// memory fallback): an implementation that cannot confirm that returns an error.
    fn remove(&self, key: &str) -> Result<(), String>;
    fn has(&self, key: &str) -> Result<bool, String>;
    /// False when what is saved now would live only in memory (the keychain refused and the vault fell back): it would be gone after a restart.
    fn persistent(&self) -> bool {
        true
    }
}

/// Saves a password and checks that it really went to the persistent store. A vault that fell back to memory during this very `set` still
/// answers `Ok`; the password is taken out again and the call fails, so a server is never switched to `password` with a password that a restart loses.
pub fn remember_password(vault: &dyn PasswordVault, server_id: &str, password: &Password) -> Result<(), String> {
    let key = password_key(server_id);
    vault.set(&key, password)?;
    if !vault.persistent() {
        let _ = vault.remove(&key);
        return Err("the system keychain is not available, so the password was not remembered".into());
    }
    Ok(())
}

/// Deletes the saved password of a server and clears its "Needs sign-in" flag. The flag is cleared either way (the password is not used
/// any more); the error says the password may still be in the keychain, and the caller must tell the person so rather than report a deletion.
pub fn forget_password(vault: &dyn PasswordVault, flags: &SignInFlags, server_id: &str) -> Result<(), String> {
    let deleted = vault.remove(&password_key(server_id));
    flags.set(server_id, false);
    deleted
}

/// The servers that need a sign-in, kept in memory and (when a path is given) in a small file of ids, so a restart does not forget them.
///
/// The memory is the latch for the life of the process: a flag that could not be written to the file still holds until the app quits, and the failed
/// write is not silent ([`SignInFlags::persist_problem`], also printed). A file that exists but cannot be read is not "no server needs a sign-in": until
/// the person signs in to a server again, every password server counts as needing one (fail closed).
#[derive(Debug, Default)]
pub struct SignInFlags {
    path: Option<PathBuf>,
    state: Mutex<FlagState>,
    problem: Mutex<Option<String>>,
}

#[derive(Debug, Default)]
struct FlagState {
    ids: BTreeSet<String>,
    /// The file could not be read: everything needs a sign-in except what the person signed in to since.
    unknown: bool,
    cleared: BTreeSet<String>,
}

impl SignInFlags {
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Reads `path` (a missing file is "none"; one that exists but cannot be read is "all", see above); every change is written back. Ids that are not
    /// valid server ids are dropped.
    pub fn persisted(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut state = FlagState::default();
        match std::fs::read_to_string(&path) {
            Ok(t) => state.ids = t.lines().map(str::trim).filter(|l| crate::cfg::validate_id(l).is_ok()).map(str::to_string).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                state.unknown = true;
                eprintln!("servers: the sign-in flags could not be read ({e}); every password server needs a sign-in until you sign in to it again");
            }
        }
        Self { path: Some(path), state: Mutex::new(state), problem: Mutex::new(None) }
    }

    pub fn is_set(&self, id: &str) -> bool {
        let s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.ids.contains(id) || (s.unknown && !s.cleared.contains(id))
    }

    /// Why the last change could not be written to the file (the flag still holds in memory until the app quits), if it could not.
    pub fn persist_problem(&self) -> Option<String> {
        self.problem.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Returns true when the flag changed.
    pub fn set(&self, id: &str, needed: bool) -> bool {
        if crate::cfg::validate_id(id).is_err() {
            return false;
        }
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let was = s.ids.contains(id) || (s.unknown && !s.cleared.contains(id));
        if needed {
            s.ids.insert(id.to_string());
            s.cleared.remove(id);
        } else {
            s.ids.remove(id);
            s.cleared.insert(id.to_string());
        }
        let changed = was != needed;
        if changed || (needed && s.unknown) {
            if let Some(p) = &self.path {
                let text: String = s.ids.iter().map(|i| format!("{i}\n")).collect();
                let tmp = p.with_extension("tmp");
                let written = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, p));
                let mut problem = self.problem.lock().unwrap_or_else(PoisonError::into_inner);
                match written {
                    Ok(()) => *problem = None,
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp);
                        let why = format!("the sign-in flags could not be saved ({e}); a restart would forget which servers need a sign-in");
                        eprintln!("servers: {why}");
                        *problem = Some(why);
                    }
                }
            }
        }
        changed
    }
}

/// Called with the server id when its "Needs sign-in" changes.
pub type ChangeHook = Arc<dyn Fn(&str) + Send + Sync>;

/// [`Credentials`] over a [`PasswordVault`] and [`SignInFlags`].
pub struct VaultCredentials {
    vault: Arc<dyn PasswordVault>,
    flags: Arc<SignInFlags>,
    on_change: Mutex<Option<ChangeHook>>,
}

impl fmt::Debug for VaultCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultCredentials").finish_non_exhaustive()
    }
}

impl VaultCredentials {
    pub fn new(vault: Arc<dyn PasswordVault>, flags: Arc<SignInFlags>) -> Self {
        Self { vault, flags, on_change: Mutex::new(None) }
    }

    /// Called with the server id whenever "Needs sign-in" changes (the app tells the UI).
    pub fn on_change(&self, f: ChangeHook) {
        *self.on_change.lock().unwrap_or_else(PoisonError::into_inner) = Some(f);
    }

    pub fn flags(&self) -> &Arc<SignInFlags> {
        &self.flags
    }
}

impl Credentials for VaultCredentials {
    fn password(&self, server_id: &str) -> Result<Option<Password>, String> {
        self.vault.get(&password_key(server_id))
    }

    fn needs_sign_in(&self, server_id: &str) -> bool {
        self.flags.is_set(server_id)
    }

    fn set_needs_sign_in(&self, server_id: &str, needed: bool) {
        if self.flags.set(server_id, needed) {
            let f = self.on_change.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if let Some(f) = f {
                f(server_id);
            }
        }
    }
}

/// The error of a server that must not be connected to until the person signs in.
pub fn needs_sign_in_error(detail: &str) -> SshError {
    SshError { kind: SshErrorKind::NeedsSignIn, detail: detail.into(), hint: SshErrorKind::NeedsSignIn.hint("", None) }
}

// ---------------------------------------------------------------------------------------------------------------------
// The askpass session
// ---------------------------------------------------------------------------------------------------------------------

/// One password handed to one `ssh`: the helper script and the FIFO in a private folder of their own, the writer thread, and the environment
/// `ssh` needs. Dropping it (or [`AskpassSession::finish`]) stops the writer; the folder is removed when the writer has ended. A session that
/// belongs to a long-running `ssh` is [`AskpassSession::detach`]ed: the writer then ends by itself at its deadline.
#[derive(Debug)]
pub struct AskpassSession {
    cancel: intely_ssh_trust::CancelFlag,
    env: Vec<(String, String)>,
    detached: bool,
}

/// How long the writer waits for `ssh` to ask: the connect timeout (10 s) plus the time to the prompt.
pub const WRITER_DEADLINE: Duration = Duration::from_secs(25);

impl AskpassSession {
    /// Creates `<root>/<random>` (0700), the helper and the FIFO in it, and starts the one-shot writer. `prompt` is the exact text `ssh` prints before
    /// reading the password (`user@host's password: `); the helper releases the password for that text and for the keyboard-interactive
    /// prompt as OpenSSH prints it, `(user@host) Password: ` (same host), and for nothing else. `root` is a private folder of this user (see [`private_root`]).
    #[cfg(unix)]
    pub fn start(root: &Path, user: &str, prompt_host: &str, password: &Password, deadline: Duration) -> Result<Self, SshError> {
        use intely_ssh_trust::askpass::{self, AskpassKind};
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::AtomicBool;

        let invalid = |m: &str| SshError::other(format!("the password sign-in could not be prepared: {m}"));
        let mut dir = None;
        for _ in 0..8 {
            let candidate = root.join(unique_name());
            match std::fs::DirBuilder::new().mode(0o700).create(&candidate) {
                Ok(()) => {
                    dir = Some(candidate);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(invalid("the private folder could not be created")),
            }
        }
        let dir = dir.ok_or_else(|| invalid("no free folder name"))?;
        let cleanup = |dir: &Path| {
            let _ = std::fs::remove_file(askpass::fifo_path(dir));
            let _ = std::fs::remove_file(askpass::script_path(dir));
            let _ = std::fs::remove_dir(dir);
        };
        let kind = AskpassKind::Password { user: user.to_string(), host: prompt_host.to_string() };
        let setup = match askpass::install(&dir, &kind) {
            Ok(s) => s,
            Err(e) => {
                cleanup(&dir);
                return Err(invalid(&e.message));
            }
        };
        let cancel: intely_ssh_trust::CancelFlag = Arc::new(AtomicBool::new(false));
        let writer = match askpass::spawn_writer(setup.fifo_path(), password.expose(), deadline, cancel.clone()) {
            Ok(w) => w,
            Err(e) => {
                cleanup(&dir);
                return Err(invalid(&e.message));
            }
        };
        // the reaper: when the writer has ended (delivered, timed out or cancelled) the helper, the FIFO and the folder go
        let reap_dir = dir.clone();
        std::thread::spawn(move || {
            let _ = writer.join();
            cleanup(&reap_dir);
        });
        Ok(Self { cancel, env: setup.env(), detached: false })
    }

    #[cfg(not(unix))]
    pub fn start(_root: &Path, _user: &str, _prompt_host: &str, _password: &Password, _deadline: Duration) -> Result<Self, SshError> {
        Err(SshError::other("password sign-in is not available on this system".into()))
    }

    /// The variables `ssh` needs: paths and prompt text, never the password.
    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }

    /// `ssh` has ended: nobody will read the FIFO any more.
    pub fn finish(self) {}

    /// The `ssh` outlives the caller (a long-running process): the writer ends at its deadline.
    pub fn detach(mut self) {
        self.detached = true;
    }
}

impl Drop for AskpassSession {
    fn drop(&mut self) {
        if !self.detached {
            self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

#[cfg(unix)]
fn unique_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(N.fetch_add(1, Ordering::Relaxed));
    h.write_u32(std::process::id());
    format!("a{:016x}", h.finish())
}

/// A private folder of this user for the askpass sessions: it is created (0700) when missing and refused when it is a link, belongs to someone
/// else or others can enter it.
#[cfg(unix)]
pub fn private_root(dir: &Path) -> Result<PathBuf, SshError> {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::geteuid() };
    if let Some(parent) = dir.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    crate::ssh::claim_dir(dir, uid).map_err(|e| SshError::other(format!("the folder for password sign-in is not private: {e}")))?;
    sweep_stale(dir, STALE_AFTER);
    Ok(dir.to_path_buf())
}

/// A session folder older than this is left over from an app that crashed or was killed (a live one lasts at most [`WRITER_DEADLINE`]).
pub const STALE_AFTER: Duration = Duration::from_secs(120);

/// Removes the session folders (`a<hex>`: the helper, the FIFO, nothing else) that a crash left behind. The normal path removes a folder as soon as
/// its writer has ended; only a process that died in between leaves one. It holds no password (the FIFO is empty or gone), but it should not pile up.
/// Only plain folders of this shape and age are touched: a link or any other name is left alone.
#[cfg(unix)]
pub fn sweep_stale(root: &Path, older_than: Duration) -> usize {
    let mut removed = 0;
    let Ok(rd) = std::fs::read_dir(root) else { return 0 };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let looks_ours = name.len() == 17 && name.starts_with('a') && name[1..].bytes().all(|c| c.is_ascii_hexdigit());
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        let old = meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age >= older_than);
        if !looks_ours || !meta.is_dir() || !old {
            continue;
        }
        let dir = e.path();
        let _ = std::fs::remove_file(intely_ssh_trust::askpass::fifo_path(&dir));
        let _ = std::fs::remove_file(intely_ssh_trust::askpass::script_path(&dir));
        if std::fs::remove_dir(&dir).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(not(unix))]
pub fn private_root(_dir: &Path) -> Result<PathBuf, SshError> {
    Err(SshError::other("password sign-in is not available on this system".into()))
}
