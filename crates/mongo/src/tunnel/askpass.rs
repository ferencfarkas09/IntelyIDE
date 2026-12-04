//! The askpass helper and the secret FIFO (T4a). The helper script, the prompts and the FIFO writer live in `intely-ssh-trust`
//! (`crates/ssh_trust`) and are re-exported here unchanged; this module adds the jail gate, the [`Secret`] type and the tunnel's own
//! auth rule.

use std::path::{Path, PathBuf};
use std::time::Duration;

use intely_settings::Secret;

pub use intely_ssh_trust::askpass::{
    key_passphrase_prompt, password_prompt, remove, AskpassKind, AskpassSetup, FifoOutcome,
    KBDINT_PROMPT, MAX_SECRET_BYTES, SCRIPT,
};

use super::CancelFlag;
use crate::connspec::TunnelAuth;
use crate::error::Result;
use crate::jail::Jail;

/// Whether the master needs the askpass machinery at all.
pub fn needs_askpass(auth: TunnelAuth, has_secret: bool) -> bool {
    match auth {
        TunnelAuth::Agent => false,
        TunnelAuth::KeyFile => has_secret,
        TunnelAuth::Password => true,
    }
}

/// A secret ssh can be handed through the FIFO: 1 to 1000 bytes, no newline, carriage return or NUL.
pub fn check_secret(secret: &Secret) -> Result<()> {
    Ok(intely_ssh_trust::askpass::check_secret(secret.expose())?)
}

/// Writes the helper script (0700, `create_new`) and creates the one FIFO (0600) in `dir`, which the tunnel directory
/// owner created 0700. A second call in the same directory fails: there is at most one FIFO. Writes are jail-gated.
pub fn install(jail: &Jail, dir: &Path, kind: &AskpassKind) -> Result<AskpassSetup> {
    jail.check_write(&intely_ssh_trust::askpass::script_path(dir))?;
    jail.check_write(&intely_ssh_trust::askpass::fifo_path(dir))?;
    Ok(intely_ssh_trust::askpass::install(dir, kind)?)
}

/// Starts the one-shot FIFO writer: it opens the FIFO `O_WRONLY|O_NONBLOCK` in a loop (that fails with ENXIO until
/// the helper has opened the read end), stops at `deadline` or when `cancel` is set, writes the secret once, closes,
/// unlinks the FIFO and zeroes its copy of the secret. The thread never outlives the deadline.
pub fn spawn_writer(
    fifo: PathBuf,
    secret: &Secret,
    deadline: Duration,
    cancel: CancelFlag,
) -> Result<std::thread::JoinHandle<FifoOutcome>> {
    Ok(intely_ssh_trust::askpass::spawn_writer(
        fifo,
        secret.expose(),
        deadline,
        cancel,
    )?)
}
