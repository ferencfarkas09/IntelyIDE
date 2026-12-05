//! Runs `ssh-keyscan` and `ssh-keygen` for [`intely_ssh_trust`]: environment cleared (no agent socket, no secret), output capped, killed at the
//! timeout. The jail is asked by [`super::Ctx::check_process`] before a step starts one.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use intely_ssh_trust::{ToolOutput, ToolRunner};

const STDOUT_CAP: usize = 256 * 1024;
const STDERR_CAP: usize = 8 * 1024;

fn read_capped<R: Read>(mut r: R, cap: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                // keep draining so the child never blocks on a full pipe
                let room = cap.saturating_sub(out.len());
                out.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
    out
}

/// The real process runner.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemRunner;

impl ToolRunner for SystemRunner {
    fn run(&self, program: &Path, args: &[String], timeout: Duration) -> std::io::Result<ToolOutput> {
        let mut cmd = Command::new(program);
        cmd.args(args);
        // (Windows needs its own variables to start anything)
        #[cfg(unix)]
        cmd.env_clear().env("PATH", "/usr/bin:/bin").env("LC_ALL", "C");
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
        let mut child = cmd.spawn()?;
        let so = child.stdout.take().map(|s| std::thread::spawn(move || read_capped(s, STDOUT_CAP)));
        let se = child.stderr.take().map(|s| std::thread::spawn(move || read_capped(s, STDERR_CAP)));
        let start = Instant::now();
        let (status, timed_out) = loop {
            if let Some(st) = child.try_wait()? {
                break (Some(st), false);
            }
            if start.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                break (None, true);
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let stdout = so.and_then(|h| h.join().ok()).unwrap_or_default();
        let stderr = se.and_then(|h| h.join().ok()).unwrap_or_default();
        Ok(ToolOutput { code: status.and_then(|s| s.code()), stdout, stderr, timed_out })
    }
}
