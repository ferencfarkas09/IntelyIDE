//! The system `ssh` binary: argument vectors, one-shot execution with a wall-clock timeout, tar upload, error classes.
//!
//! A server's `auth` decides how ssh signs in. `key` (the default) is the user's key or agent: `BatchMode=yes` forbids prompts and no secret passes
//! through here. `password` is a password from the OS vault, handed to ssh through askpass and a FIFO ([`crate::auth`]): one attempt, never
//! retried, and every byte ssh prints is masked with the password before it is kept. See [`Ssh::bootstrap_command`] for the one-time password
//! of the key install.

use crate::auth::{needs_sign_in_error, AskpassSession, Credentials, Password, WRITER_DEADLINE};
use crate::cfg::{validate_remote_path, AuthMode, ServerCfg};
use crate::mask::Masker;
use intely_core::jail::{Jail, Mode};
use crate::quote::sh_quote_path_for_remote;
use serde::Serialize;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// A test double of `ssh` carries this text in its first 4 KiB (a comment line is enough). The test jail runs no other `ssh` program.
pub const TEST_DOUBLE_MARKER: &str = "intely-ssh-test-double";

/// See [`Ssh::check_jail`]: an absolute path to a regular file that is under the fixture root of the process-wide jail or has the marker.
pub(crate) fn is_test_double(bin: &Path) -> bool {
    use std::io::Read;
    if !bin.is_absolute() {
        return false;
    }
    let Ok(meta) = std::fs::metadata(bin) else { return false };
    if !meta.is_file() {
        return false;
    }
    if Jail::global().in_fixture(bin) {
        return true;
    }
    let mut head = Vec::new();
    std::fs::File::open(bin).and_then(|f| f.take(4096).read_to_end(&mut head)).is_ok() && String::from_utf8_lossy(&head).contains(TEST_DOUBLE_MARKER)
}

/// Own process group on Unix (so the whole tree can be killed); no console window on Windows.
fn new_group(cmd: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        std::os::unix::process::CommandExt::process_group(cmd, 0)
    }
    #[cfg(windows)]
    {
        std::os::windows::process::CommandExt::creation_flags(cmd, 0x0800_0000) // CREATE_NO_WINDOW
    }
}

/// Output cap per stream (stdout and stderr each).
pub const OUTPUT_CAP: usize = 1024 * 1024;
/// Longest stderr tail kept in an error.
pub const TAIL_MAX: usize = 2048;

/// How to start `ssh`.
#[derive(Debug, Clone)]
pub struct Ssh {
    /// The ssh executable (`ssh`, or `$INTELY_SSH_BIN`).
    pub bin: PathBuf,
    /// Directory of the control sockets, made by [`private_control_dir`] (a folder of this user that nobody else can enter). Empty =
    /// no sharing of connections: every call opens its own.
    ///
    /// Unix socket paths are limited to about 100 bytes and `%C` is 40 chars plus a temporary suffix of 17, so keep
    /// this path short (for example `/tmp/intely-ssh-501`); see [`Ssh::control_path_fits`].
    pub control_dir: PathBuf,
    /// The app-owned `known_hosts` file, consulted first (the user's own `~/.ssh/known_hosts` always is as well). `None` = only the user's
    /// file. ssh never writes to either: a key is never accepted on first use, see [`Ssh::base_args`].
    pub known_hosts: Option<PathBuf>,
    /// The jail mode this `Ssh` obeys. `None` = the process-wide jail (`INTELY_READONLY`, `INTELY_E2E`); tests set one.
    pub jail_mode: Option<Mode>,
    /// Where the passwords of `auth: password` servers come from, and where "Needs sign-in" is kept. `None` = no password server can connect.
    pub(crate) credentials: Option<Arc<dyn Credentials>>,
    /// A private folder of this user for the askpass sessions of password logins ([`crate::auth::private_root`]). `None` = no password login.
    pub(crate) askpass_root: Option<PathBuf>,
    /// Why the app's own known_hosts file could not be used (set by [`Ssh::with_known_hosts_or_note`]); shown on the server card, never silent.
    pub known_hosts_problem: Option<String>,
    /// Which password servers have had a working login in this process, and the single-flight gate of the first one (see [`Ssh::first_login_guard`]).
    pub(crate) logins: Arc<Logins>,
}

/// The first login of a password server is single-flight: concurrent callers (the health poll, a probe, a repo scan, a run start) wait for it
/// instead of each trying the password before "Needs sign-in" can be set.
#[derive(Debug, Default)]
pub(crate) struct Logins {
    verified: std::sync::Mutex<std::collections::HashSet<String>>,
    gates: std::sync::Mutex<std::collections::HashMap<String, Arc<Gate>>>,
    /// The password method a server offers (`id|destination|port` -> `password` or `keyboard-interactive`), asked once without any credential.
    methods: std::sync::Mutex<std::collections::HashMap<String, &'static str>>,
}

#[derive(Debug, Default)]
struct Gate {
    busy: std::sync::Mutex<bool>,
    open: std::sync::Condvar,
}

/// Held while the first login of a password server is under way; others wait for it. Dropping it opens the gate.
#[derive(Debug)]
pub struct LoginGuard(Arc<Gate>);

impl Drop for LoginGuard {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        self.0.open.notify_one();
    }
}

/// How long a caller waits for another first login (a connect is 10 s and the sidecar greets within 45 s). After that it goes on without the gate:
/// it still meets the "Needs sign-in" flag of the attempt it waited for, if that failed.
const GATE_WAIT: Duration = Duration::from_secs(90);

impl Ssh {
    /// `bin` = `$INTELY_SSH_BIN` when set and not empty, else `ssh`.
    pub fn from_env(control_dir: impl Into<PathBuf>) -> Self {
        Self::from_bin(std::env::var_os("INTELY_SSH_BIN"), control_dir)
    }

    /// Same as [`Ssh::from_env`] with the variable passed in (testable without touching the process env).
    pub fn from_bin(bin: Option<OsString>, control_dir: impl Into<PathBuf>) -> Self {
        let bin = match bin {
            Some(b) if !b.is_empty() => PathBuf::from(b),
            _ => PathBuf::from("ssh"),
        };
        Self { bin, control_dir: control_dir.into(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Arc::default() }
    }

    /// The same, with the credentials of password servers and the private folder of their askpass sessions.
    pub fn with_credentials(mut self, credentials: Arc<dyn Credentials>, askpass_root: impl Into<PathBuf>) -> Self {
        self.credentials = Some(credentials);
        self.askpass_root = Some(askpass_root.into());
        self
    }

    /// [`Ssh::with_known_hosts`], but a refused path is not swallowed: the user's own known_hosts file is still read (strict checking stays on), and
    /// the reason is kept in [`Ssh::known_hosts_problem`] so the app can log it and the server card can show a warning.
    pub fn with_known_hosts_or_note(self, file: impl Into<PathBuf>) -> Self {
        let file = file.into();
        match self.clone().with_known_hosts(file.clone()) {
            Ok(ok) => ok,
            Err(e) => {
                let mut me = self;
                me.known_hosts_problem = Some(format!("{}: {}", file.display(), e.detail));
                me
            }
        }
    }

    /// The same, with the app-owned known_hosts file (consulted before `~/.ssh/known_hosts`). The path must be absolute and free of quotes,
    /// backslashes and control characters (`%` is escaped), because it becomes an option value of ssh; anything else is refused here
    /// and the file is not used (the user's own file still is).
    pub fn with_known_hosts(mut self, file: impl Into<PathBuf>) -> Result<Self, SshError> {
        let file = file.into();
        intely_ssh_trust::quoted_path(&file).map_err(|e| SshError::invalid(e.message))?;
        self.known_hosts = Some(file);
        Ok(self)
    }

    /// The same, obeying `mode` instead of the process-wide jail (tests).
    pub fn with_jail_mode(mut self, mode: Mode) -> Self {
        self.jail_mode = Some(mode);
        self
    }

    /// A jail allows no connection to a server. `INTELY_READONLY` refuses always; `INTELY_E2E` refuses unless `INTELY_SSH_BIN` named a
    /// **test double**: an absolute path to a regular file that either sits under the jail's fixture root or carries the marker
    /// [`TEST_DOUBLE_MARKER`] in its first 4 KiB (a program name such as `ssh` or `/usr/bin/ssh` is never a double). Every way to start `ssh`
    /// (`command`, `exec`, `exec_with`, `push_tar`, `bootstrap_command`) calls this first, so no caller (probe, setup, the sidecar start, the shim
    /// upload ...) can forget it.
    pub fn check_jail(&self) -> Result<(), SshError> {
        let mode = self.jail_mode.unwrap_or_else(|| Jail::global().mode());
        let refuse = |why: &str| Err(SshError { kind: SshErrorKind::Jailed, detail: why.into(), hint: SshErrorKind::Jailed.hint("", None) });
        match mode {
            Mode::Off => Ok(()),
            Mode::ReadOnly => refuse("read-only mode (INTELY_READONLY): no connection to a server is made"),
            Mode::E2e if is_test_double(&self.bin) => Ok(()),
            Mode::E2e => refuse("test jail (INTELY_E2E): no connection to a server is made (INTELY_SSH_BIN must name a test double: a file under the fixture root, or one that contains the marker `intely-ssh-test-double`)"),
        }
    }

    /// The value of `UserKnownHostsFile`: the app file (if any, in double quotes) and the user's own file, space separated.
    pub fn known_hosts_option(&self) -> OsString {
        let mut v = OsString::from("UserKnownHostsFile=");
        if let Some(q) = self.known_hosts.as_deref().and_then(|f| intely_ssh_trust::quoted_path(f).ok()) {
            v.push(q);
            v.push(" ");
        }
        v.push("~/.ssh/known_hosts");
        v
    }

    /// True when `<control_dir>/%C` stays under the unix socket path limit (104 on macOS, 108 on Linux).
    pub fn control_path_fits(&self) -> bool {
        self.control_dir.as_os_str().is_empty() || self.control_dir.as_os_str().len() + 1 + 40 + 17 < 104
    }

    /// Options, optional port, `--` and the destination. The remote command is appended by the caller as ONE argument.
    pub fn base_args(&self, cfg: &ServerCfg) -> Vec<OsString> {
        self.args(cfg, Login::Normal)
    }

    /// The host key name ssh looks a server up under when the entry has an explicit port: `host` on port 22, `[host]:port` otherwise, exactly the
    /// name the wizard saved the key under. It is pinned with `HostKeyAlias`, so a `HostKeyAlias` of the user's ssh config (`Host *
    /// HostKeyAlias shared`, which would make every server share one key entry) cannot move the lookup. An entry without a port is left to ssh
    /// (a destination that is an alias of `~/.ssh/config` keeps working with the key a terminal saved under its `HostName`).
    pub fn host_key_alias(cfg: &ServerCfg) -> Option<String> {
        let port = cfg.port?;
        let host = cfg.destination.rsplit('@').next()?;
        intely_ssh_trust::host_ok(host).then(|| intely_ssh_trust::knownhosts::host_pattern(host, port))
    }

    fn args(&self, cfg: &ServerCfg, login: Login) -> Vec<OsString> {
        let password = login == Login::Bootstrap || (login == Login::Normal && cfg.auth == AuthMode::Password);
        // `-a` and `-x`, and the options after them, switch off what a `Host *` line of the user's `~/.ssh/config` may have switched on: the agent
        // that is forwarded to a server would let the agent running there sign in as the user to other machines, and a forwarded port or
        // a local command is not what this connection is for. The first value of an option wins, and the command line is read first.
        let mut a: Vec<OsString> = vec!["-T".into(), "-a".into(), "-x".into()];
        // `KnownHostsCommand` (OpenSSH 8.5+) would let a config line ask a program for host keys; an older ssh does not know the option, which
        // `IgnoreUnknown` (first, it only applies to what follows) turns from a fatal "Bad configuration option" into nothing.
        for o in ["IgnoreUnknown=KnownHostsCommand", "KnownHostsCommand=none"] {
            a.push("-o".into());
            a.push(o.into());
        }
        let batch = if password { "BatchMode=no" } else { "BatchMode=yes" };
        for o in [
            batch,
            "ConnectTimeout=10",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ClearAllForwardings=yes",
            "PermitLocalCommand=no",
            // Host keys: never accepted on first use (BatchMode would refuse anyway, but a `Host *` line of the user's ssh config must not
            // loosen it), never rewritten by the server (`UpdateHostKeys`), and read from the app file and the user's own file.
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
            // no host key from DNS (a `Host * VerifyHostKeyDNS yes` line would let a DNS answer vouch for a key) and no second lookup by IP
            "VerifyHostKeyDNS=no",
            "CheckHostIP=no",
            // the system-wide file stays readable (an organisation may ship its keys there), but where it is no config line can change
            #[cfg(unix)]
            "GlobalKnownHostsFile=/etc/ssh/ssh_known_hosts",
        ] {
            a.push("-o".into());
            a.push(o.into());
        }
        if login == Login::Discover {
            for o in ["PubkeyAuthentication=no", "PreferredAuthentications=none", "ConnectionAttempts=1"] {
                a.push("-o".into());
                a.push(o.into());
            }
        } else if password {
            // exactly one attempt with exactly one password: no key or agent first, one prompt, one connection attempt. (The FIFO of the askpass
            // session is read once, so a second prompt gets nothing whatever ssh does.) One method when the server's offer is known: trying
            // `password` and then `keyboard-interactive` costs the server two failed logins for one wrong password (the second is an empty answer).
            let methods = self.logins.methods.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&methods_key(cfg)).copied().unwrap_or("password,keyboard-interactive");
            for o in ["PubkeyAuthentication=no".to_string(), format!("PreferredAuthentications={methods}"), "NumberOfPasswordPrompts=1".into(), "ConnectionAttempts=1".into()] {
                a.push("-o".into());
                a.push(o.into());
            }
        } else if let Some(f) = cfg.identity_file.as_deref() {
            // the entry's own key, and no other: an agent holding many keys must not make the server count a dozen failed attempts
            a.push("-o".into());
            a.push("IdentitiesOnly=yes".into());
            a.push("-i".into());
            a.push(intely_ssh_trust::pct(f).into());
        }
        if let Some(alias) = Self::host_key_alias(cfg) {
            let mut o = OsString::from("HostKeyAlias=");
            o.push(alias);
            a.push("-o".into());
            a.push(o);
        }
        a.push("-o".into());
        a.push(self.known_hosts_option());
        if self.control_dir.as_os_str().is_empty() || login != Login::Normal {
            for o in ["ControlMaster=no", "ControlPath=none"] {
                a.push("-o".into());
                a.push(o.into());
            }
        } else {
            for o in ["ControlMaster=auto", "ControlPersist=60"] {
                a.push("-o".into());
                a.push(o.into());
            }
            let mut cp = OsString::from("ControlPath=");
            cp.push(self.control_dir.join("%C"));
            a.push("-o".into());
            a.push(cp);
        }
        if let Some(p) = cfg.port {
            a.push("-p".into());
            a.push(p.to_string().into());
        }
        a.push("--".into());
        a.push(cfg.destination.clone().into());
        a
    }

    /// The gate of the FIRST login of a password server (`None` for a key server, and once a login worked in this process). Every way to start `ssh`
    /// for such a server holds it from the moment the password is read until the result is judged, so "exactly one attempt" holds across threads:
    /// the second caller waits, finds "Needs sign-in" when the first one failed, and starts nothing. After a login worked, commands run side by side
    /// (the shared connection carries them); a refusal after that still sets "Needs sign-in" and stops the next ones.
    pub fn first_login_guard(&self, cfg: &ServerCfg) -> Option<LoginGuard> {
        if cfg.auth != AuthMode::Password || self.credentials.is_none() {
            return None;
        }
        let verified = || self.logins.verified.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&cfg.id);
        if verified() {
            return None;
        }
        let gate = Arc::clone(self.logins.gates.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(cfg.id.clone()).or_default());
        let mut busy = gate.busy.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let deadline = Instant::now() + GATE_WAIT;
        while *busy {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            busy = gate.open.wait_timeout(busy, left).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            if verified() {
                return None;
            }
        }
        *busy = true;
        drop(busy);
        Some(LoginGuard(gate))
    }

    /// A login of this server worked (ssh got in; what the remote command did is another matter).
    pub fn note_login_ok(&self, cfg: &ServerCfg) {
        if cfg.auth == AuthMode::Password {
            self.logins.verified.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(cfg.id.clone());
        }
    }

    /// For a caller that started the `Command` of [`Ssh::command`] itself (the sidecar): what its stderr said when it did not come up. A refused
    /// password sets "Needs sign-in" exactly like a one-shot command would, so the next start does not try it again.
    pub fn note_start_failure(&self, cfg: &ServerCfg, stderr: &str) {
        let e = SshError { kind: classify(stderr, 255), detail: tail(stderr), hint: None };
        self.note_failure(cfg, &e);
    }

    /// Asks the server once which password method it offers, without sending any credential, and remembers it for this process. `password` is chosen
    /// when offered (it also covers a PAM server that lists both), else `keyboard-interactive`; anything unclear keeps both. The jail was asked by the
    /// caller. A failure to ask is not remembered and not an error: the login then tries both methods like before.
    fn discover_methods(&self, cfg: &ServerCfg) {
        let key = methods_key(cfg);
        if self.logins.methods.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&key) {
            return;
        }
        let mut c = Command::new(&self.bin);
        c.args(self.args(cfg, Login::Discover)).arg("true").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let Ok(raw) = run(c, Input::Bytes(b""), Duration::from_secs(20), None) else { return };
        let text = String::from_utf8_lossy(&raw.stderr);
        let offered = text.rsplit_once("Permission denied (").and_then(|(_, r)| r.split_once(')')).map(|(m, _)| m.to_string());
        let Some(offered) = offered else { return };
        let has = |m: &str| offered.split(',').any(|x| x.trim() == m);
        let pick = if has("password") {
            "password"
        } else if has("keyboard-interactive") {
            "keyboard-interactive"
        } else {
            return;
        };
        self.logins.methods.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key, pick);
    }

    /// The password of a `password` server, ready for ONE ssh: the askpass session (helper, FIFO, one-shot writer) and the masker. `Ok(None)` for a key
    /// server. A server that needs a sign-in, a missing password and a missing vault all refuse here, before any process starts.
    fn prepare_password(&self, cfg: &ServerCfg) -> Result<Option<Prepared>, SshError> {
        if cfg.auth != AuthMode::Password {
            return Ok(None);
        }
        let creds = self.credentials.as_ref().ok_or_else(|| needs_sign_in_error("no password store is available"))?;
        if creds.needs_sign_in(&cfg.id) {
            return Err(needs_sign_in_error("the last password login failed, so nothing connects to this server until you sign in again"));
        }
        let root = self.askpass_root.as_deref().ok_or_else(|| SshError::other("password sign-in is not available here".into()))?;
        // a shared connection means one login for many commands; without one every command would be another password attempt
        if self.control_dir.as_os_str().is_empty() {
            return Err(SshError::other("password sign-in needs the shared connection folder, which could not be made".into()));
        }
        let password = creds
            .password(&cfg.id)
            .map_err(|_| SshError::other("the saved password could not be read from the vault".into()))?
            .ok_or_else(|| needs_sign_in_error("no password is saved for this server"))?;
        let (user, host) = login_parts(cfg).ok_or_else(|| SshError::invalid("a password server needs user@host".into()))?;
        self.discover_methods(cfg);
        let prompt_host = Self::host_key_alias(cfg).unwrap_or_else(|| host.to_string());
        let session = AskpassSession::start(root, user, &prompt_host, &password, WRITER_DEADLINE)?;
        Ok(Some(Prepared { session, masker: Masker::new(&[password.expose()]) }))
    }

    /// The `Command` of one ssh and what belongs to it (the password session of a `password` server).
    fn command_prepared(&self, cfg: &ServerCfg, remote_command: &str) -> Result<(Command, Option<Prepared>), SshError> {
        self.check_jail()?;
        let prepared = self.prepare_password(cfg)?;
        let mut c = Command::new(&self.bin);
        c.args(self.base_args(cfg))
            .arg(remote_command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(p) = &prepared {
            c.envs(p.session.env().iter().map(|(k, v)| (k, v)));
        }
        Ok((c, prepared))
    }

    /// "Needs sign-in": a failed login of a `password` server stops every further ssh for it until the person signs in.
    fn note_failure(&self, cfg: &ServerCfg, e: &SshError) {
        if cfg.auth == AuthMode::Password && e.kind == SshErrorKind::Auth {
            self.logins.verified.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&cfg.id);
            if let Some(c) = &self.credentials {
                c.set_needs_sign_in(&cfg.id, true);
            }
        }
    }

    /// Ends a one-shot ssh: the password session stops, everything it printed is masked, and the result is judged.
    fn conclude(&self, cfg: &ServerCfg, prepared: Option<Prepared>, mut raw: Raw, timeout: Duration) -> Result<ExecOut, SshError> {
        if let Some(p) = prepared {
            p.session.finish();
            p.masker.mask_in_place(&mut raw.stdout);
            p.masker.mask_in_place(&mut raw.stderr);
        }
        let res = finish(raw, cfg, timeout);
        match &res {
            Ok(_) => self.note_login_ok(cfg),
            Err(e) => self.note_failure(cfg, e),
        }
        res
    }

    /// A ready `Command` with piped stdio for a long-running remote process (the sidecar). The remote command is one
    /// argument and the destination always follows `--`. The caller has validated `cfg`.
    ///
    /// For a `password` server the password session is detached: the one-shot writer ends by itself (when ssh has read the password, or after
    /// [`WRITER_DEADLINE`]). What this process prints is the remote command's own output and cannot be masked here.
    pub fn command(&self, cfg: &ServerCfg, remote_command: &str) -> Result<Command, SshError> {
        let (c, prepared) = self.command_prepared(cfg, remote_command)?;
        if let Some(p) = prepared {
            p.session.detach();
        }
        Ok(c)
    }

    /// Runs `script` with `sh -s` on the server (script on stdin). A non-zero exit of the script is returned in
    /// [`ExecOut`]; ssh's own failures (exit 255), spawn errors and timeouts are errors.
    ///
    /// The script reads stdin itself, so any command in it that might read stdin needs `</dev/null`.
    pub fn exec(&self, cfg: &ServerCfg, script: &str, timeout: Duration) -> Result<ExecOut, SshError> {
        cfg.validate().map_err(|e| SshError::invalid(e.to_string()))?;
        let _first = self.first_login_guard(cfg);
        let (cmd, prepared) = self.command_prepared(cfg, "sh -s")?;
        let raw = run(cmd, Input::Bytes(script.as_bytes()), timeout, None).map_err(|e| SshError::spawn(&self.bin, &e))?;
        self.conclude(cfg, prepared, raw, timeout)
    }

    /// Runs `remote_command` (ONE shell word list the caller has quoted) with `input` on its stdin and at most `cap` bytes of stdout kept.
    /// Used by the read-only view (bigger output) and the patch transfer (the patch is the input). A non-zero exit of the command is
    /// returned in [`ExecOut`]; ssh's own failures, spawn errors and timeouts are errors.
    pub fn exec_with(&self, cfg: &ServerCfg, remote_command: &str, input: &[u8], timeout: Duration, cap: usize) -> Result<ExecOut, SshError> {
        cfg.validate().map_err(|e| SshError::invalid(e.to_string()))?;
        let _first = self.first_login_guard(cfg);
        let (cmd, prepared) = self.command_prepared(cfg, remote_command)?;
        let raw = run_cap(cmd, Input::Bytes(input), timeout, None, cap).map_err(|e| SshError::spawn(&self.bin, &e))?;
        self.conclude(cfg, prepared, raw, timeout)
    }

    /// The ssh of a ONE-TIME password: `BatchMode=no`, no key, no agent, one prompt, one connection attempt, never multiplexed. The password goes to
    /// ssh through the askpass session only (a FIFO that is read once), never an argument or an environment variable, and it is not saved anywhere
    /// by this call. Nothing in this crate retries it: a failed attempt is the caller's result, and the next attempt is the person's decision.
    /// The jail is asked first, like for every other way to start `ssh`. The host key rules are the same as for any connection.
    pub fn bootstrap_command(&self, cfg: &ServerCfg, remote_command: &str, password: &Password) -> Result<Bootstrap, SshError> {
        self.check_jail()?;
        let root = self.askpass_root.as_deref().ok_or_else(|| SshError::other("password sign-in is not available here".into()))?;
        let (user, host) = login_parts(cfg).ok_or_else(|| SshError::invalid("a password login needs user@host".into()))?;
        self.discover_methods(cfg);
        let prompt_host = Self::host_key_alias(cfg).unwrap_or_else(|| host.to_string());
        let session = AskpassSession::start(root, user, &prompt_host, password, WRITER_DEADLINE)?;
        let mut c = Command::new(&self.bin);
        c.args(self.args(cfg, Login::Bootstrap))
            .arg(remote_command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .envs(session.env().iter().map(|(k, v)| (k, v)));
        Ok(Bootstrap { command: c, prepared: Prepared { session, masker: Masker::new(&[password.expose()]) } })
    }

    /// Runs `script` (on stdin of `sh -s`) with a one-time password: [`Ssh::bootstrap_command`], run once, masked. A non-zero exit of the script is
    /// returned in [`ExecOut`]; ssh's own failure (exit 255, for example a wrong password) is an error. The password is never kept.
    pub fn bootstrap_exec(&self, cfg: &ServerCfg, script: &str, password: &Password, timeout: Duration) -> Result<ExecOut, SshError> {
        cfg.validate().map_err(|e| SshError::invalid(e.to_string()))?;
        let b = self.bootstrap_command(cfg, "sh -s", password)?;
        let raw = run(b.command, Input::Bytes(script.as_bytes()), timeout, None).map_err(|e| SshError::spawn(&self.bin, &e))?;
        // (a failed one-time login is the caller's result; it sets no "Needs sign-in", which is the state of a saved password)
        let mut raw = raw;
        b.prepared.session.finish();
        b.prepared.masker.mask_in_place(&mut raw.stdout);
        b.prepared.masker.mask_in_place(&mut raw.stderr);
        finish(raw, cfg, timeout)
    }

    /// Streams `entries` of `local_dir` into `remote_dir` on the server: `tar -cf -` locally piped into
    /// `mkdir -p <dir> && tar -xf -` over ssh. Both exit codes are checked.
    pub fn push_tar(
        &self,
        cfg: &ServerCfg,
        local_dir: &Path,
        entries: &[&str],
        remote_dir: &str,
        timeout: Duration,
    ) -> Result<(), SshError> {
        cfg.validate().map_err(|e| SshError::invalid(e.to_string()))?;
        validate_remote_path("remoteDir", remote_dir).map_err(|e| SshError::invalid(e.to_string()))?;
        if entries.is_empty() || !entries.iter().all(|e| tar_entry_ok(e)) {
            return Err(SshError::invalid("bad tar entry".into()));
        }
        let q = sh_quote_path_for_remote(remote_dir);
        // (built, and the jail asked, before the local tar starts)
        let _first = self.first_login_guard(cfg);
        let (ssh_cmd, prepared) = self.command_prepared(cfg, &format!("mkdir -p {q} && tar -C {q} -xf -"))?;
        let mut tar = Command::new("tar");
        tar.arg("-C")
            .arg(local_dir)
            .args(["-cf", "-", "--"])
            .args(entries)
            .env("COPYFILE_DISABLE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        new_group(&mut tar);
        let mut tar_child = tar.spawn().map_err(|e| SshError::spawn(Path::new("tar"), &e))?;
        let tar_pid = tar_child.id();
        let tar_err = tar_child.stderr.take().map(drain);
        let Some(tar_out) = tar_child.stdout.take() else {
            kill_group(tar_pid);
            let _ = tar_child.wait();
            return Err(SshError::invalid("tar has no stdout".into()));
        };
        let raw = run(ssh_cmd, Input::Pipe(tar_out), timeout, Some(tar_pid));
        let tar_status = wait_until(&mut tar_child, Instant::now() + Duration::from_secs(5), tar_pid);
        let tar_stderr = collect(tar_err, Duration::from_secs(1)).0;
        let mut raw = raw.map_err(|e| SshError::spawn(&self.bin, &e))?;
        if let Some(p) = prepared {
            p.session.finish();
            p.masker.mask_in_place(&mut raw.stdout);
            p.masker.mask_in_place(&mut raw.stderr);
        }
        if raw.timed_out {
            return Err(SshError::timeout(timeout));
        }
        // A signal (None) is tar dying of SIGPIPE because ssh ended first: ssh's own result tells the story then.
        if let Some(c) = tar_status.filter(|c| *c != 0) {
            return Err(SshError::other(format!(
                "local tar failed ({c}): {}",
                tail(&String::from_utf8_lossy(&tar_stderr))
            )));
        }
        if raw.code != Some(0) {
            let e = SshError::from_raw(&raw, cfg);
            self.note_failure(cfg, &e);
            return Err(e);
        }
        self.note_login_ok(cfg);
        Ok(())
    }
}

/// How the arguments are built: for the usual login of the server's `auth`, or for the one-time password login of the key install.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Login {
    Normal,
    Bootstrap,
    /// Asks which methods the server offers (`none` is the only method tried: no credential is sent, nothing is counted as a failed login).
    Discover,
}

/// What belongs to one `ssh` of a password login.
struct Prepared {
    session: AskpassSession,
    masker: Masker,
}

/// A prepared one-time password ssh ([`Ssh::bootstrap_command`]).
pub struct Bootstrap {
    command: Command,
    prepared: Prepared,
}

impl Bootstrap {
    /// The command (not started yet): for a test that wants to look at its arguments and environment.
    pub fn command(&self) -> &Command {
        &self.command
    }
}

fn methods_key(cfg: &ServerCfg) -> String {
    format!("{}|{}|{}", cfg.id, cfg.destination, cfg.port.map(|p| p.to_string()).unwrap_or_default())
}

/// `user` and `host` of a `user@host` destination.
pub(crate) fn login_parts(cfg: &ServerCfg) -> Option<(&str, &str)> {
    let (user, host) = cfg.destination.split_once('@')?;
    (!user.is_empty() && intely_ssh_trust::host_ok(host)).then_some((user, host))
}

fn tar_entry_ok(e: &str) -> bool {
    !e.is_empty()
        && !e.starts_with(['-', '/'])
        && e.split('/').all(|c| c != ".." && !c.is_empty())
        && e.chars().all(|c| c.is_ascii_alphanumeric() || "._/-+".contains(c))
}

/// What a finished remote command produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOut {
    /// Exit code of the remote command (`-1` when it was killed by a signal).
    pub code: i32,
    /// Standard output, capped at 1 MiB.
    pub stdout: Vec<u8>,
    /// Standard error (lossy UTF-8), capped at 1 MiB.
    pub stderr: String,
    /// True when either stream hit the cap.
    pub truncated: bool,
}

impl ExecOut {
    /// Exit code 0.
    pub fn success(&self) -> bool {
        self.code == 0
    }
    /// Standard output as lossy UTF-8.
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// The class of an ssh failure, for a message and a hint in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SshErrorKind {
    /// A host key problem that is neither of the two below (for example no key type in common).
    HostKey,
    /// The server's host key is in neither known_hosts file. Nothing is accepted on first use.
    HostKeyUnknown,
    /// The server's host key differs from the saved one: a changed server, or someone in between. There is no way around it here.
    HostKeyChanged,
    /// No key or agent that logs in without a password.
    Auth,
    /// The connection or the command ran into a time limit.
    Timeout,
    /// The host name does not resolve.
    Dns,
    /// The port is closed.
    Refused,
    /// A jail (`INTELY_READONLY`, `INTELY_E2E`) allows no connection to a server; nothing was started.
    Jailed,
    /// The server's login failed before (or has no saved password), so nothing connects to it until the person signs in; nothing was started.
    NeedsSignIn,
    /// Anything else (including invalid input and spawn errors).
    Other,
}

impl SshErrorKind {
    /// Short stable code for the UI.
    pub fn code(self) -> &'static str {
        match self {
            Self::HostKey => "host_key",
            Self::HostKeyUnknown => "host_key_unknown",
            Self::HostKeyChanged => "host_key_changed",
            Self::Auth => "auth",
            Self::Timeout => "timeout",
            Self::Dns => "dns",
            Self::Refused => "refused",
            Self::Jailed => "jailed",
            Self::NeedsSignIn => "needs_sign_in",
            Self::Other => "other",
        }
    }
    /// One-line description.
    pub fn message(self) -> &'static str {
        match self {
            Self::HostKey => "The server's host key is not trusted",
            Self::HostKeyUnknown => "The server's host key is not known yet",
            Self::HostKeyChanged => "The server's host key has changed",
            Self::Auth => "ssh could not log in",
            Self::Timeout => "The connection timed out",
            Self::Dns => "The host name could not be resolved",
            Self::Refused => "The connection was refused",
            Self::Jailed => "A jail allows no connection to a server",
            Self::NeedsSignIn => "This server needs you to sign in",
            Self::Other => "The ssh command failed",
        }
    }
    /// What the person can do about it. `port` is the server's own port when it is not left to `~/.ssh/config`: the command to type then
    /// carries `-p`, as the Settings > Servers "ssh command" does.
    pub fn hint(self, destination: &str, port: Option<u16>) -> Option<String> {
        let login = match port {
            Some(p) => format!("ssh -p {p} {destination}"),
            None => format!("ssh {destination}"),
        };
        // the entry of a non-default port is written `[host]:port` in known_hosts
        let remove = match port {
            Some(p) if p != 22 => format!("ssh-keygen -R \"[<host>]:{p}\""),
            _ => "ssh-keygen -R <host>".to_string(),
        };
        match self {
            Self::HostKey => Some(format!("connect once from a terminal so the host key is trusted: {login}")),
            Self::HostKeyUnknown => Some(format!(
                "check the fingerprint with whoever runs the server, then connect once from a terminal and accept it: {login}"
            )),
            Self::HostKeyChanged => Some(format!(
                "do not connect until you know why: ask whoever runs the server, and only if the change is expected remove the old line from known_hosts ({remove})"
            )),
            Self::Jailed => Some("start the app without INTELY_READONLY / INTELY_E2E to connect to a server".into()),
            Self::NeedsSignIn => Some("open Settings > Servers and sign in again; nothing connects to this server until you do, so a wrong password is not tried again and again".into()),
            Self::Auth => Some("ssh needs a key or agent that logs in without a password (or, for a password server, the right password)".into()),
            Self::Timeout => Some("check that the server is up and reachable from this machine".into()),
            Self::Dns => Some("check the host name, or use an alias from ~/.ssh/config".into()),
            Self::Refused => Some("check the port and that sshd is running on the server".into()),
            Self::Other => None,
        }
    }
}

/// Maps the stderr and exit code of a failed ssh run to a class. Only exit 255 is ssh's own failure: other exit codes
/// belong to the remote command, whose stderr (for example "Permission denied") says nothing about the login.
pub fn classify(stderr: &str, exit: i32) -> SshErrorKind {
    if exit != 255 {
        return SshErrorKind::Other;
    }
    let s = stderr.to_ascii_lowercase();
    let has = |p: &str| s.contains(p);
    if has("remote host identification has changed") || (has("host key for") && has("has changed")) {
        SshErrorKind::HostKeyChanged
    } else if has("host key is known for") || has("requested strict checking") {
        SshErrorKind::HostKeyUnknown
    } else if has("host key verification failed") || has("no matching host key type") {
        SshErrorKind::HostKey
    } else if has("permission denied")
        || has("too many authentication failures")
        || has("no more authentication methods")
    {
        SshErrorKind::Auth
    } else if has("could not resolve hostname")
        || has("name or service not known")
        || has("nodename nor servname")
        || has("temporary failure in name resolution")
    {
        SshErrorKind::Dns
    } else if has("connection timed out") || has("operation timed out") {
        SshErrorKind::Timeout
    } else if has("connection refused") {
        SshErrorKind::Refused
    } else {
        SshErrorKind::Other
    }
}

/// A failed ssh call: class, a stderr tail (max 2 KiB) and the hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshError {
    /// The class.
    pub kind: SshErrorKind,
    /// Last lines of stderr or a description.
    pub detail: String,
    /// What to do about it.
    pub hint: Option<String>,
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.kind.message())?;
        if !self.detail.is_empty() {
            write!(f, ": {}", self.detail)?;
        }
        Ok(())
    }
}

impl std::error::Error for SshError {}

impl SshError {
    pub(crate) fn other(detail: String) -> Self {
        Self { kind: SshErrorKind::Other, detail: tail(&detail), hint: None }
    }
    pub(crate) fn invalid(detail: String) -> Self {
        Self::other(format!("invalid input: {detail}"))
    }
    fn spawn(bin: &Path, e: &std::io::Error) -> Self {
        Self::other(format!("cannot start {}: {e}", bin.display()))
    }
    fn timeout(d: Duration) -> Self {
        Self {
            kind: SshErrorKind::Timeout,
            detail: format!("no result after {} s", d.as_secs()),
            hint: SshErrorKind::Timeout.hint("", None),
        }
    }
    fn from_raw(raw: &Raw, cfg: &ServerCfg) -> Self {
        let stderr = String::from_utf8_lossy(&raw.stderr);
        let kind = classify(&stderr, raw.code.unwrap_or(-1));
        Self { kind, detail: tail(&stderr), hint: kind.hint(&cfg.destination, cfg.port) }
    }
}

/// The last 2 KiB of `s`, on a char boundary, trimmed.
pub fn tail(s: &str) -> String {
    // what a server printed reaches a screen: no escape sequences, no bidi tricks
    let cleaned = crate::stream::clean_text(s);
    let s = cleaned.trim();
    if s.len() <= TAIL_MAX {
        return s.to_string();
    }
    let mut from = s.len() - TAIL_MAX;
    while !s.is_char_boundary(from) {
        from += 1;
    }
    s[from..].trim_start().to_string()
}

struct Raw {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    truncated: bool,
    timed_out: bool,
}

fn finish(raw: Raw, cfg: &ServerCfg, timeout: Duration) -> Result<ExecOut, SshError> {
    if raw.timed_out {
        return Err(SshError::timeout(timeout));
    }
    if raw.code == Some(255) {
        return Err(SshError::from_raw(&raw, cfg));
    }
    Ok(ExecOut {
        code: raw.code.unwrap_or(-1),
        stdout: raw.stdout,
        stderr: String::from_utf8_lossy(&raw.stderr).into_owned(),
        truncated: raw.truncated,
    })
}

enum Input<'a> {
    Bytes(&'a [u8]),
    Pipe(ChildStdout),
}

/// Reads a stream to EOF, keeping at most [`OUTPUT_CAP`] bytes. Reports `(bytes, truncated)` when done.
fn drain(r: impl Read + Send + 'static) -> Receiver<(Vec<u8>, bool)> {
    drain_cap(r, OUTPUT_CAP)
}

/// [`drain`] with another cap.
fn drain_cap(mut r: impl Read + Send + 'static, cap: usize) -> Receiver<(Vec<u8>, bool)> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut buf, mut cut, mut chunk) = (Vec::new(), false, [0u8; 8192]);
        loop {
            match r.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = cap.saturating_sub(buf.len());
                    if n > room {
                        cut = true;
                    }
                    buf.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
        }
        let _ = tx.send((buf, cut));
    });
    rx
}

fn collect(rx: Option<Receiver<(Vec<u8>, bool)>>, wait: Duration) -> (Vec<u8>, bool) {
    rx.and_then(|r| r.recv_timeout(wait).ok()).unwrap_or_default()
}

/// Kills a whole process group (the child was started with `process_group(0)`, so its pid is the group id).
#[cfg(windows)]
fn kill_group(pid: u32) {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let _ = new_group(&mut cmd).status();
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    let _ = Command::new("sh")
        .arg("-c")
        .arg(format!("kill -KILL -- -{pid} 2>/dev/null"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Waits for `child` until `deadline`, then kills its group. `None` = killed or unknown.
fn wait_until(child: &mut Child, deadline: Instant, pid: u32) -> Option<i32> {
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.code(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) | Err(_) => {
                kill_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Runs `cmd` (stdout and stderr piped) with `input` on stdin and a wall-clock `timeout`. On timeout the process group
/// (and `also_kill`'s group) is killed.
fn run(cmd: Command, input: Input<'_>, timeout: Duration, also_kill: Option<u32>) -> std::io::Result<Raw> {
    run_cap(cmd, input, timeout, also_kill, OUTPUT_CAP)
}

/// [`run`] with a cap per output stream.
fn run_cap(mut cmd: Command, input: Input<'_>, timeout: Duration, also_kill: Option<u32>, cap: usize) -> std::io::Result<Raw> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    new_group(&mut cmd);
    let bytes = match input {
        Input::Bytes(b) => {
            cmd.stdin(Stdio::piped());
            Some(b.to_vec())
        }
        Input::Pipe(p) => {
            cmd.stdin(Stdio::from(p));
            None
        }
    };
    let mut child = cmd.spawn()?;
    let pid = child.id();
    if let (Some(bytes), Some(mut stdin)) = (bytes, child.stdin.take()) {
        thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let out = child.stdout.take().map(|o| drain_cap(o, cap));
    let err = child.stderr.take().map(drain);
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let code = loop {
        match child.try_wait()? {
            Some(st) => break st.code(),
            None if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            None => {
                timed_out = true;
                kill_group(pid);
                if let Some(p) = also_kill {
                    kill_group(p);
                }
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    // A grandchild that kept a pipe open must not hold us: wait a little, then give up on the rest.
    let wait = Duration::from_secs(if timed_out { 1 } else { 3 });
    let (stdout, cut_out) = collect(out, wait);
    let (stderr, cut_err) = collect(err, wait);
    Ok(Raw { code, stdout, stderr, truncated: cut_out || cut_err, timed_out })
}

#[cfg(unix)]
/// Why `meta` is not a private folder of the user `uid`; `None` when it is (a real folder, not a link, owned by that user).
fn why_not_private(meta: &std::fs::Metadata, uid: u32) -> Option<&'static str> {
    use std::os::unix::fs::MetadataExt;
    let t = meta.file_type();
    if t.is_symlink() {
        Some("it is a symbolic link")
    } else if !t.is_dir() {
        Some("it is not a folder")
    } else if meta.uid() != uid {
        Some("it belongs to another user")
    } else {
        None
    }
}

#[cfg(unix)]
/// Makes `dir` a folder of this user that nobody else can enter, or says why it cannot be one.
pub(crate) fn claim_dir(dir: &Path, uid: u32) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    // (`symlink_metadata`: a link planted at this name is looked at, not followed)
    let meta = std::fs::symlink_metadata(dir)?;
    if let Some(why) = why_not_private(&meta, uid) {
        return Err(Error::new(ErrorKind::PermissionDenied, why));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let meta = std::fs::symlink_metadata(dir)?;
    match why_not_private(&meta, uid) {
        Some(why) => Err(Error::new(ErrorKind::PermissionDenied, why)),
        None if meta.mode() & 0o077 != 0 => Err(Error::new(ErrorKind::PermissionDenied, "others can enter it")),
        None => Ok(()),
    }
}

/// The first of `candidates` that is, or can be made, a private folder of this user for the control sockets of `ssh`. The sockets sit in
/// a shared place (`/tmp`, because a socket path must be short) and their names are predictable (`%C` is a hash of the host, port and
/// user), so a folder that another user created first, or a link planted at its name, would let that user into every connection. Such a
/// candidate is skipped; `None` means no sharing of connections (`Ssh::control_dir` empty).
#[cfg(unix)]
pub fn private_control_dir(candidates: &[PathBuf]) -> Option<PathBuf> {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::geteuid() };
    candidates.iter().find(|dir| claim_dir(dir, uid).is_ok()).cloned()
}

/// Windows: OpenSSH for Windows has no `ControlMaster`, so connections are never shared (`Ssh::control_dir` stays empty).
#[cfg(not(unix))]
pub fn private_control_dir(_candidates: &[PathBuf]) -> Option<PathBuf> {
    None
}

/// Where the control sockets go by default: short (`/tmp/intely-ssh-<user>`, the socket path limit is about 100 bytes), once by name and
/// once by number in case the name was taken by somebody else.
#[cfg(not(unix))]
pub fn default_control_dirs() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(unix)]
pub fn default_control_dirs() -> Vec<PathBuf> {
    let user: String = std::env::var("USER").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect();
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::geteuid() };
    let mut v = Vec::new();
    if !user.is_empty() {
        v.push(PathBuf::from(format!("/tmp/intely-ssh-{user}")));
    }
    v.push(PathBuf::from(format!("/tmp/intely-ssh-{uid}")));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::testkit::*;

    #[cfg(unix)]
    fn cfg(port: Option<u16>) -> ServerCfg {
        ServerCfg { port, ..test_cfg() }
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn strs(v: Vec<OsString>) -> Vec<String> {
        v.into_iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[cfg(unix)]
    #[test]
    fn base_args_shape() {
        let ssh = Ssh { bin: "ssh".into(), control_dir: "/tmp/cd".into(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() };
        let a = strs(ssh.base_args(&cfg(None)));
        assert_eq!(a[0], "-T");
        // no forwarding of any kind, whatever the user's ssh config says
        assert!(a[..4].contains(&"-a".to_string()) && a[..4].contains(&"-x".to_string()), "{a:?}");
        for o in [
            "BatchMode=yes",
            "ConnectTimeout=10",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ClearAllForwardings=yes",
            "PermitLocalCommand=no",
            "ControlMaster=auto",
            "ControlPersist=60",
            "ControlPath=/tmp/cd/%C",
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
            "UserKnownHostsFile=~/.ssh/known_hosts",
        ] {
            let i = a.iter().position(|x| x == o).unwrap_or_else(|| panic!("{o}"));
            assert_eq!(a[i - 1], "-o");
        }
        assert!(!a.contains(&"-p".to_string()));
        assert_eq!(a[a.len() - 2], "--");
        assert_eq!(a[a.len() - 1], "big.example.com");
    }

    #[cfg(unix)]
    #[test]
    fn host_key_lookup_options_the_key_and_the_password_options_are_on_the_command_line() {
        let ssh = Ssh::from_bin(None, PathBuf::from("/tmp/cd"));
        let args = |c: &ServerCfg| strs(ssh.base_args(c));
        let has = |a: &[String], o: &str| a.iter().position(|x| x == o).is_some_and(|i| a[i - 1] == "-o");
        // the option that lets a program answer host key questions is switched off, and an old ssh that does not know it is told to ignore it first
        let a = args(&cfg(None));
        let (ign, none) = (a.iter().position(|x| x == "IgnoreUnknown=KnownHostsCommand").unwrap(), a.iter().position(|x| x == "KnownHostsCommand=none").unwrap());
        assert!(ign < none);
        // the lookup name is pinned only for an entry with a port: `host` on 22, `[host]:port` otherwise
        assert!(!a.iter().any(|x| x.starts_with("HostKeyAlias=")));
        assert!(has(&args(&cfg(Some(2222))), "HostKeyAlias=big.example.com") == false && has(&args(&cfg(Some(2222))), "HostKeyAlias=[big.example.com]:2222"));
        assert!(has(&args(&cfg(Some(22))), "HostKeyAlias=big.example.com"));
        assert_eq!(Ssh::host_key_alias(&ServerCfg { destination: "dev@Big.Example.com".into(), port: Some(2222), ..test_cfg() }).as_deref(), Some("[big.example.com]:2222"));
        assert_eq!(Ssh::host_key_alias(&ServerCfg { destination: "dev@[::1]".into(), port: Some(22), ..test_cfg() }), None);
        // a key of its own: only that one, `%` escaped
        let key = ServerCfg { identity_file: Some("/s/a b/%d/id".into()), ..cfg(None) };
        let a = args(&key);
        assert!(has(&a, "IdentitiesOnly=yes") && has(&a, "BatchMode=yes"));
        assert_eq!(a[a.iter().position(|x| x == "-i").unwrap() + 1], "/s/a b/%%d/id");
        // a password server: no key, one prompt, one attempt, BatchMode off
        let pw = ServerCfg { auth: AuthMode::Password, identity_file: Some("/s/id".into()), destination: "dev@big.example.com".into(), port: Some(22), ..test_cfg() };
        let a = args(&pw);
        for o in ["BatchMode=no", "PubkeyAuthentication=no", "NumberOfPasswordPrompts=1", "ConnectionAttempts=1", "PreferredAuthentications=password,keyboard-interactive"] {
            assert!(has(&a, o), "{o} in {a:?}");
        }
        assert!(!a.contains(&"-i".to_string()) && !has(&a, "BatchMode=yes"));
        // and the secret is nowhere: no argument of any entry carries more than names and paths
        assert!(a.iter().all(|x| !x.contains("password=")));
    }

    #[cfg(unix)]
    #[test]
    fn host_keys_come_from_the_app_file_then_the_users_own() {
        let plain = Ssh::from_bin(None, PathBuf::new()).with_known_hosts("/data/servers_known_hosts").unwrap();
        assert_eq!(plain.known_hosts_option(), OsString::from("UserKnownHostsFile=\"/data/servers_known_hosts\" ~/.ssh/known_hosts"));
        let spaced = Ssh::from_bin(None, PathBuf::new()).with_known_hosts("/srv/a b/data/kh").unwrap();
        assert_eq!(spaced.known_hosts_option(), OsString::from("UserKnownHostsFile=\"/srv/a b/data/kh\" ~/.ssh/known_hosts"));
        // `%` is a token character in an ssh option value (`%d` is the home folder, `%h` the host): it is written `%%`
        let pct = Ssh::from_bin(None, PathBuf::new()).with_known_hosts("/d/%d/%x/%h kh").unwrap();
        assert_eq!(pct.known_hosts_option(), OsString::from("UserKnownHostsFile=\"/d/%%d/%%x/%%h kh\" ~/.ssh/known_hosts"));
        // what ssh_config cannot be given safely is refused, and then no app file is used
        for bad in ["/d/a\"b", "/d/a'b", "/d/a\\b", "/d/a\nb", "/d/a\tb", "/d/a\0b", "rel/kh", "~/kh"] {
            assert!(Ssh::from_bin(None, PathBuf::new()).with_known_hosts(bad).is_err(), "{bad:?}");
        }
        let a = strs(spaced.base_args(&cfg(None)));
        let i = a.iter().position(|x| x.starts_with("UserKnownHostsFile=")).unwrap();
        assert_eq!(a[i - 1], "-o");
        // nothing a config file says can loosen it: the options are on the command line, before the destination
        assert!(i < a.len() - 2);
    }

    #[test]
    fn host_key_failures_are_typed() {
        let unknown = "No ED25519 host key is known for h and you have requested strict checking.\nHost key verification failed.";
        assert_eq!(classify(unknown, 255), SshErrorKind::HostKeyUnknown);
        let changed = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nHost key verification failed.";
        assert_eq!(classify(changed, 255), SshErrorKind::HostKeyChanged);
        assert_eq!(classify("Host key for h has changed and you have requested strict checking.\nHost key verification failed.", 255), SshErrorKind::HostKeyChanged);
        assert_eq!(classify("Host key verification failed.", 255), SshErrorKind::HostKey);
        assert_eq!(classify(unknown, 1), SshErrorKind::Other, "only exit 255 is ssh's own");
        assert_eq!(SshErrorKind::HostKeyUnknown.code(), "host_key_unknown");
        assert_eq!(SshErrorKind::HostKeyChanged.code(), "host_key_changed");
        assert!(SshErrorKind::HostKeyUnknown.hint("h", None).unwrap().ends_with("ssh h"));
        assert!(!SshErrorKind::HostKeyChanged.hint("h", None).unwrap().contains("accept"));
        // a server on another port: the command to type, and the known_hosts entry to remove, carry the port
        assert!(SshErrorKind::HostKeyUnknown.hint("u@h", Some(2222)).unwrap().ends_with("ssh -p 2222 u@h"));
        assert!(SshErrorKind::HostKey.hint("h", Some(2222)).unwrap().ends_with("ssh -p 2222 h"));
        assert!(SshErrorKind::HostKeyChanged.hint("h", Some(2222)).unwrap().contains("ssh-keygen -R \"[<host>]:2222\""));
        assert!(SshErrorKind::HostKeyChanged.hint("h", Some(22)).unwrap().contains("ssh-keygen -R <host>"));
    }

    #[cfg(unix)]
    #[test]
    fn an_unknown_or_changed_host_is_a_typed_error_and_never_accepted() {
        let f = Fake::new();
        for (dest, kind) in [("unknownkey.test", SshErrorKind::HostKeyUnknown), ("changedkey.test", SshErrorKind::HostKeyChanged)] {
            let c = ServerCfg { destination: dest.into(), ..f.cfg.clone() };
            let e = f.ssh.exec(&c, "true", Duration::from_secs(20)).unwrap_err();
            assert_eq!(e.kind, kind, "{dest}");
            assert!(e.hint.is_some());
        }
    }

    #[cfg(unix)]
    #[test]
    fn without_a_control_folder_connections_are_not_shared() {
        let ssh = Ssh { bin: "ssh".into(), control_dir: PathBuf::new(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() };
        let a = strs(ssh.base_args(&cfg(None)));
        assert!(a.contains(&"ControlMaster=no".to_string()) && a.contains(&"ControlPath=none".to_string()), "{a:?}");
        assert!(!a.iter().any(|x| x.starts_with("ControlMaster=auto") || x.starts_with("ControlPersist")), "{a:?}");
        assert!(ssh.control_path_fits());
    }

    #[cfg(unix)]
    fn mode_of(p: &Path) -> u32 {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(p).unwrap().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_control_folder_is_made_private() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("cd");
        assert_eq!(private_control_dir(&[d.clone()]), Some(d.clone()));
        assert_eq!(mode_of(&d), 0o700);
        // asking again finds it as it is
        assert_eq!(private_control_dir(&[d.clone()]), Some(d));
    }

    #[cfg(unix)]
    #[test]
    fn an_open_control_folder_of_ours_is_closed() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("cd");
        std::fs::create_dir(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(private_control_dir(&[d.clone()]), Some(d.clone()));
        assert_eq!(mode_of(&d), 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_or_a_file_at_the_name_is_not_used() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = t.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let file = t.path().join("file");
        std::fs::write(&file, "x").unwrap();
        let ours = t.path().join("ours");
        // the first two are skipped, the third is made
        assert_eq!(private_control_dir(&[link, file, ours.clone()]), Some(ours));
        // and with nothing else to take there is no folder at all
        assert_eq!(private_control_dir(&[t.path().join("link"), t.path().join("file")]), None);
        assert_eq!(private_control_dir(&[]), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_of_another_user_is_not_private() {
        let t = tempfile::tempdir().unwrap();
        let meta = std::fs::symlink_metadata(t.path()).unwrap();
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        assert_eq!(why_not_private(&meta, meta.uid()), None);
        assert_eq!(why_not_private(&meta, meta.uid().wrapping_add(1)), Some("it belongs to another user"));
    }

    #[test]
    fn the_default_folders_are_short_enough_for_a_socket() {
        let dirs = default_control_dirs();
        assert!(!dirs.is_empty());
        for d in dirs {
            assert!(Ssh { bin: "ssh".into(), control_dir: d.clone(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() }.control_path_fits(), "{}", d.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn port_comes_before_the_separator() {
        let ssh = Ssh { bin: "ssh".into(), control_dir: "/tmp/cd".into(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() };
        let a = strs(ssh.base_args(&cfg(Some(2222))));
        let p = a.iter().position(|x| x == "-p").unwrap();
        let d = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(a[p + 1], "2222");
        assert!(p < d);
    }

    #[cfg(unix)]
    #[test]
    fn hostile_destination_stays_after_the_separator_as_one_argument() {
        let ssh = Ssh { bin: "ssh".into(), control_dir: "/tmp/cd".into(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() };
        let c = ServerCfg { destination: "-oProxyCommand=touch /tmp/x".into(), ..test_cfg() };
        let a = strs(ssh.base_args(&c));
        let d = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(a.iter().filter(|x| x.as_str() == "--").count(), 1);
        assert_eq!(a[d + 1], "-oProxyCommand=touch /tmp/x");
        assert!(a[..d].iter().all(|x| !x.contains("ProxyCommand")));
    }

    #[cfg(unix)]
    #[test]
    fn command_has_one_remote_argument_and_piped_stdio() {
        let ssh = Ssh { bin: "ssh".into(), control_dir: "/tmp/cd".into(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() };
        let cmd = ssh.command(&cfg(Some(22)), "sh -c 'echo; ls'").unwrap();
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args.last().unwrap(), "sh -c 'echo; ls'");
        let d = args.iter().position(|x| x == "--").unwrap();
        assert_eq!(args.len(), d + 3);
        assert_eq!(cmd.get_program(), "ssh");
    }

    #[test]
    fn from_bin_defaults_to_ssh() {
        assert_eq!(Ssh::from_bin(None, "/c").bin, PathBuf::from("ssh"));
        assert_eq!(Ssh::from_bin(Some("".into()), "/c").bin, PathBuf::from("ssh"));
        assert_eq!(Ssh::from_bin(Some("/x/fake".into()), "/c").bin, PathBuf::from("/x/fake"));
    }

    #[test]
    fn control_path_length_check() {
        assert!(Ssh::from_bin(None, "/tmp/intely-ssh-501").control_path_fits());
        assert!(!Ssh::from_bin(None, format!("/{}", "a".repeat(60))).control_path_fits());
    }

    // Messages copied from real OpenSSH output.
    #[test]
    fn classification_of_real_messages() {
        let cases: &[(&str, SshErrorKind)] = &[
            ("Host key verification failed.\r\n", SshErrorKind::HostKey),
            (
                "@@@@@@@@\r\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n@@@@@@@@\r\nHost key verification failed.",
                SshErrorKind::HostKeyChanged,
            ),
            ("Unable to negotiate with 1.2.3.4 port 22: no matching host key type found. Their offer: ssh-dss", SshErrorKind::HostKey),
            ("dev@big: Permission denied (publickey,password).", SshErrorKind::Auth),
            ("dev@big: Permission denied (publickey).", SshErrorKind::Auth),
            ("Received disconnect from 1.2.3.4 port 22:2: Too many authentication failures", SshErrorKind::Auth),
            ("ssh: Could not resolve hostname nohost: nodename nor servname provided, or not known", SshErrorKind::Dns),
            ("ssh: Could not resolve hostname nohost: Name or service not known", SshErrorKind::Dns),
            ("ssh: connect to host 10.255.255.1 port 22: Operation timed out", SshErrorKind::Timeout),
            ("ssh: connect to host 10.255.255.1 port 22: Connection timed out", SshErrorKind::Timeout),
            ("Connection timed out during banner exchange", SshErrorKind::Timeout),
            ("ssh: connect to host localhost port 22: Connection refused", SshErrorKind::Refused),
            ("kex_exchange_identification: read: Connection reset by peer", SshErrorKind::Other),
            ("", SshErrorKind::Other),
        ];
        for (text, want) in cases {
            assert_eq!(classify(text, 255), *want, "{text}");
        }
    }

    #[test]
    fn only_exit_255_is_classified() {
        assert_eq!(classify("mkdir: cannot create directory: Permission denied", 1), SshErrorKind::Other);
        assert_eq!(classify("Permission denied (publickey).", 0), SshErrorKind::Other);
        assert_eq!(classify("Permission denied (publickey).", 255), SshErrorKind::Auth);
    }

    #[test]
    fn hints() {
        assert_eq!(
            SshErrorKind::HostKey.hint("dev@big", None).unwrap(),
            "connect once from a terminal so the host key is trusted: ssh dev@big"
        );
        assert_eq!(
            SshErrorKind::Auth.hint("x", None).unwrap(),
            "ssh needs a key or agent that logs in without a password (or, for a password server, the right password)"
        );
        assert!(SshErrorKind::Other.hint("x", None).is_none());
        for k in [SshErrorKind::HostKey, SshErrorKind::Auth, SshErrorKind::Timeout, SshErrorKind::Dns, SshErrorKind::Refused] {
            assert!(!k.message().is_empty() && k.hint("h", None).is_some());
        }
    }

    #[test]
    fn tail_is_capped_on_a_char_boundary() {
        let s = "é".repeat(3000);
        let t = tail(&s);
        assert!(t.len() <= TAIL_MAX && t.chars().all(|c| c == 'é'));
        assert_eq!(tail("  short \n"), "short");
    }

    #[cfg(unix)]
    #[test]
    fn exec_runs_the_script_on_the_fake_server() {
        let f = Fake::new();
        let out = f.ssh.exec(&f.cfg, "echo hi; echo \"$HOME\" >&2; exit 3", Duration::from_secs(20)).unwrap();
        assert_eq!(out.code, 3);
        assert_eq!(out.stdout_text(), "hi\n");
        assert_eq!(out.stderr.trim(), f.home.to_string_lossy());
        assert!(!out.success());
    }

    #[cfg(unix)]
    #[test]
    fn exec_rejects_an_invalid_config_before_spawning() {
        let f = Fake::new();
        let c = ServerCfg { destination: "-oProxyCommand=x".into(), ..f.cfg.clone() };
        let e = f.ssh.exec(&c, "true", Duration::from_secs(5)).unwrap_err();
        assert_eq!(e.kind, SshErrorKind::Other);
        assert!(e.detail.contains("destination"));
    }

    #[cfg(unix)]
    #[test]
    fn exec_turns_exit_255_into_a_classified_error() {
        let f = Fake::new();
        let c = ServerCfg { destination: "refused.test".into(), ..f.cfg.clone() };
        let e = f.ssh.exec(&c, "true", Duration::from_secs(20)).unwrap_err();
        assert_eq!(e.kind, SshErrorKind::Refused);
        assert!(e.detail.contains("Connection refused"));
        let c = ServerCfg { destination: "badkey.test".into(), ..f.cfg.clone() };
        let e = f.ssh.exec(&c, "true", Duration::from_secs(20)).unwrap_err();
        assert_eq!(e.kind, SshErrorKind::HostKey);
        assert!(e.hint.unwrap().ends_with("ssh badkey.test"));
    }

    #[cfg(unix)]
    #[test]
    fn exec_times_out_and_kills_the_process_group() {
        let f = Fake::new();
        let marker = f.dir.path().join("late");
        let script = format!("sleep 30 && touch {}", marker.display());
        let t = Instant::now();
        let e = f.ssh.exec(&f.cfg, &script, Duration::from_millis(400)).unwrap_err();
        assert_eq!(e.kind, SshErrorKind::Timeout);
        assert!(t.elapsed() < Duration::from_secs(10));
        assert!(!marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn exec_caps_output() {
        let f = Fake::new();
        let out = f.ssh.exec(&f.cfg, "head -c 3000000 /dev/zero", Duration::from_secs(30)).unwrap();
        assert_eq!(out.stdout.len(), OUTPUT_CAP);
        assert!(out.truncated);
        assert!(out.success());
    }

    #[cfg(unix)]
    #[test]
    fn exec_with_a_missing_ssh_binary_is_an_error_not_a_panic() {
        let f = Fake::new();
        let ssh = Ssh { bin: "/nonexistent/ssh-binary".into(), control_dir: f.ssh.control_dir.clone(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() };
        let e = ssh.exec(&f.cfg, "true", Duration::from_secs(5)).unwrap_err();
        assert!(e.detail.contains("cannot start"));
    }

    #[cfg(unix)]
    #[test]
    fn script_commands_that_read_stdin_need_dev_null() {
        // Documents why: `cat` would eat the rest of the script.
        let f = Fake::new();
        let out = f.ssh.exec(&f.cfg, "cat </dev/null; echo after", Duration::from_secs(10)).unwrap();
        assert_eq!(out.stdout_text(), "after\n");
    }

    #[cfg(unix)]
    #[test]
    fn push_tar_copies_files_with_modes_into_the_server_home() {
        let f = Fake::new();
        let src = f.dir.path().join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.txt"), "A").unwrap();
        std::fs::write(src.join("sub/b.sh"), "#!/bin/sh\n").unwrap();
        make_exec(&src.join("sub/b.sh"));
        f.ssh
            .push_tar(&f.cfg, &src, &["a.txt", "sub"], "~/up/it's here", Duration::from_secs(30))
            .unwrap();
        let dst = f.home.join("up/it's here");
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "A");
        assert!(is_exec(&dst.join("sub/b.sh")));
        assert!(!dst.join("._a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn push_tar_reports_a_failing_local_tar() {
        let f = Fake::new();
        let src = f.dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let e = f.ssh.push_tar(&f.cfg, &src, &["missing"], "~/x", Duration::from_secs(20)).unwrap_err();
        assert!(e.detail.contains("tar"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn push_tar_reports_a_failing_remote() {
        let f = Fake::new();
        let src = f.dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a"), "x").unwrap();
        std::fs::write(f.home.join("blocker"), "file").unwrap();
        // mkdir -p under a regular file fails.
        let e = f.ssh.push_tar(&f.cfg, &src, &["a"], "~/blocker/dir", Duration::from_secs(20)).unwrap_err();
        assert_eq!(e.kind, SshErrorKind::Other);
        assert!(!e.detail.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn push_tar_rejects_bad_entries_and_dirs() {
        let f = Fake::new();
        let src = f.dir.path();
        for bad in ["", "-x", "/abs", "../up", "a/../b", "a b", "a;b", "a//b"] {
            let e = f.ssh.push_tar(&f.cfg, src, &[bad], "~/x", Duration::from_secs(5)).unwrap_err();
            assert!(e.detail.contains("bad tar entry"), "{bad:?}");
        }
        assert!(f.ssh.push_tar(&f.cfg, src, &[], "~/x", Duration::from_secs(5)).is_err());
        for dir in ["rel", "/a/../b", "~/a\nb", ""] {
            assert!(f.ssh.push_tar(&f.cfg, src, &["a"], dir, Duration::from_secs(5)).is_err(), "{dir:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn push_tar_times_out() {
        let f = Fake::new();
        let slow = f.dir.path().join("slow-ssh");
        write_exec(&slow, "#!/bin/sh\nsleep 30\n");
        let ssh = Ssh { bin: slow, control_dir: f.ssh.control_dir.clone(), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() };
        let src = f.dir.path().join("s");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a"), "x").unwrap();
        let t = Instant::now();
        let e = ssh.push_tar(&f.cfg, &src, &["a"], "~/x", Duration::from_millis(400)).unwrap_err();
        assert_eq!(e.kind, SshErrorKind::Timeout);
        assert!(t.elapsed() < Duration::from_secs(10));
    }
}
