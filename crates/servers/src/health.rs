//! Machine health of a server: one bounded, READ-ONLY script over `ssh` (`/proc`, `df`, `uname`; no `sudo`, nothing is written, 8 s limit),
//! a strict parser for what comes back (the output of a server is data from outside: it is length-capped, range-checked and never trusted),
//! a ring of the last 60 samples, and the polling rules.
//!
//! The polling rules ([`Poller`]) are the part that protects the server and the person: a server is only asked while its card is visible,
//! about every 30 s with jitter, with a growing pause after a failure, and **not at all** once it needs a person - ssh refused the login
//! ("Needs sign-in"), the host key is unknown or has changed, or it stayed unreachable. Asking again would only repeat failed logins (a lockout
//! storm on a server with fail2ban) or hide the real problem. A stopped poller starts again only on [`Poller::resume`], which is a click.

use crate::cfg::{valid_version, ServerCfg};
use crate::probe::ServerStatus;
use crate::ssh::{tail, Ssh, SshError, SshErrorKind};
use crate::stream::clean_line;
use serde::Serialize;
use std::collections::VecDeque;
use std::time::Duration;

/// Wall-clock limit of one health read.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(8);
/// Samples kept in memory per server (30 minutes at the normal pace).
pub const RING_LEN: usize = 60;
/// Normal pause between two reads, in ms.
pub const BASE_INTERVAL_MS: u64 = 30_000;
/// Longest pause after failures, in ms.
pub const MAX_BACKOFF_MS: u64 = 300_000;
/// Consecutive failures of a kind that might pass before the poller stops and waits for a click.
pub const MAX_FAILURES: u32 = 4;
/// Showing a card never reads sooner than this after the last read (a card that flips on and off must not become a poll loop).
pub const MIN_REVISIT_MS: u64 = 15_000;

/// Only what is needed to read the machine; every command is a read. `sleep 1` separates the two CPU samples.
pub fn health_script() -> String {
    r#"LC_ALL=C; export LC_ALL
kv() { printf '%s=%s\n' "$1" "$(printf %s "$2" | head -n 1 | head -c 400 | tr -d '\r')"; }
kv os "$(uname -s 2>/dev/null)"
kv arch "$(uname -m 2>/dev/null)"
kv kernel "$(uname -r 2>/dev/null)"
if [ -r /proc/stat ]; then
  kv cpu1 "$(head -n 1 /proc/stat 2>/dev/null)"
  sleep 1
  kv cpu2 "$(head -n 1 /proc/stat 2>/dev/null)"
  kv load "$(head -n 1 /proc/loadavg 2>/dev/null)"
  kv ncpu "$(grep -c '^processor' /proc/cpuinfo 2>/dev/null)"
  kv mem_total_kb "$(awk '/^MemTotal:/{print $2; exit}' /proc/meminfo 2>/dev/null)"
  kv mem_avail_kb "$(awk '/^MemAvailable:/{print $2; exit}' /proc/meminfo 2>/dev/null)"
  kv swap_total_kb "$(awk '/^SwapTotal:/{print $2; exit}' /proc/meminfo 2>/dev/null)"
  kv swap_free_kb "$(awk '/^SwapFree:/{print $2; exit}' /proc/meminfo 2>/dev/null)"
  kv uptime "$(awk '{print $1}' /proc/uptime 2>/dev/null)"
fi
kv disk "$(df -Pk "$HOME" 2>/dev/null | awk 'NR==2{print $2, $3, $4}')"
kv os_name "$(grep '^PRETTY_NAME=' /etc/os-release 2>/dev/null | head -n 1 | cut -d= -f2- | tr -d '"')"
kv agent_current "$(readlink "$HOME/.intely/current" 2>/dev/null)"
for f in "$HOME"/.intely/*/resources/sidecar/index.js; do
  [ -f "$f" ] || continue
  v=${f#"$HOME"/.intely/}; v=${v%%/*}; kv bundle "$v"
done
exit 0
"#
    .to_string()
}

/// What does not change from one sample to the next.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    pub os: Option<String>,
    pub os_name: Option<String>,
    pub kernel: Option<String>,
    pub arch: Option<String>,
    pub ncpu: Option<u32>,
    /// The version `~/.intely/current` points at (the agent files in use), when there is a `current`.
    pub agent_current: Option<String>,
    /// Versions of the agent files on the server, sorted.
    pub bundles: Vec<String>,
}

/// One reading. Every metric is optional: a server without `/proc` (a Mac) still answers `df`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Milliseconds since the epoch, set by the caller.
    pub ts_ms: u64,
    /// 0..=100, from two samples of `/proc/stat` one second apart.
    pub cpu_pct: Option<f32>,
    pub load1: Option<f32>,
    pub load5: Option<f32>,
    pub load15: Option<f32>,
    pub mem_total_kb: Option<u64>,
    pub mem_used_kb: Option<u64>,
    pub swap_total_kb: Option<u64>,
    pub swap_used_kb: Option<u64>,
    pub disk_total_kb: Option<u64>,
    pub disk_used_kb: Option<u64>,
    pub uptime_s: Option<u64>,
}

impl Sample {
    /// Memory in use as a percentage, 0..=100.
    pub fn mem_pct(&self) -> Option<f32> {
        pct(self.mem_used_kb?, self.mem_total_kb?)
    }
    /// Disk in use as a percentage, 0..=100.
    pub fn disk_pct(&self) -> Option<f32> {
        pct(self.disk_used_kb?, self.disk_total_kb?)
    }
    fn has_metric(&self) -> bool {
        self.cpu_pct.is_some()
            || self.load1.is_some()
            || self.mem_total_kb.is_some()
            || self.disk_total_kb.is_some()
            || self.uptime_s.is_some()
    }
}

fn pct(used: u64, total: u64) -> Option<f32> {
    (total > 0 && used <= total).then(|| (used as f64 * 100.0 / total as f64) as f32)
}

/// What one read gives.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reading {
    pub info: HostInfo,
    pub sample: Sample,
}

/// Why a read did not give a sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthFailure {
    /// `ssh` itself failed (class and hint inside).
    Ssh(SshError),
    /// The script exited non-zero.
    Script { code: i32, tail: String },
    /// The output held no metric at all.
    NoMetrics,
}

impl HealthFailure {
    /// The class the poller decides on.
    pub fn kind(&self) -> SshErrorKind {
        match self {
            Self::Ssh(e) => e.kind,
            _ => SshErrorKind::Other,
        }
    }
}

impl std::fmt::Display for HealthFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ssh(e) => write!(f, "{e}"),
            Self::Script { code, tail } => {
                write!(f, "the health script exited with {code}: {tail}")
            }
            Self::NoMetrics => f.write_str(
                "the server answered, but with nothing that can be read as a measurement",
            ),
        }
    }
}

const MAX_PARSE_BYTES: usize = 64 * 1024;
const MAX_PARSE_LINES: usize = 200;
const MAX_TEXT: usize = 80;

fn text(v: &str) -> Option<String> {
    let t = clean_line(v.as_bytes(), MAX_TEXT);
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

fn uint(v: &str) -> Option<u64> {
    let v = v.trim();
    (!v.is_empty() && v.len() <= 16 && v.bytes().all(|b| b.is_ascii_digit()))
        .then(|| v.parse().ok())
        .flatten()
}

fn float(v: &str, max: f64) -> Option<f32> {
    let v = v.trim();
    if v.is_empty() || v.len() > 12 || !v.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let f: f64 = v.parse().ok()?;
    (f.is_finite() && (0.0..=max).contains(&f)).then_some(f as f32)
}

/// `(total, idle)` of a `cpu  user nice system idle iowait irq softirq steal ...` line.
fn cpu_counters(line: &str) -> Option<(u64, u64)> {
    let mut it = line.split_whitespace();
    if it.next()? != "cpu" {
        return None;
    }
    let nums: Vec<u64> = it.map(uint).collect::<Option<_>>()?;
    if nums.len() < 4 || nums.len() > 12 {
        return None;
    }
    // user nice system idle iowait irq softirq steal; guest is already part of user
    let busy_and_idle: u64 = nums
        .iter()
        .take(8)
        .try_fold(0u64, |a, n| a.checked_add(*n))?;
    let idle = nums[3].checked_add(nums.get(4).copied().unwrap_or(0))?;
    (idle <= busy_and_idle).then_some((busy_and_idle, idle))
}

/// CPU use between two readings; `None` when the counters went backwards, did not move, or are not what `/proc/stat` gives.
pub fn cpu_percent(first: &str, second: &str) -> Option<f32> {
    let (t1, i1) = cpu_counters(first)?;
    let (t2, i2) = cpu_counters(second)?;
    let (dt, di) = (t2.checked_sub(t1)?, i2.checked_sub(i1)?);
    if dt == 0 || di > dt {
        return None;
    }
    Some(((dt - di) as f64 * 100.0 / dt as f64) as f32)
}

/// Reads the output of [`health_script`]. Unknown keys, noise lines, a missing key and a value that does not fit its range are
/// ignored one by one (the first value of a key counts); a reading with no metric at all is an error.
pub fn parse_health(output: &str, ts_ms: u64) -> Result<Reading, HealthFailure> {
    let mut out = String::new();
    for (i, c) in output.chars().enumerate() {
        if i >= MAX_PARSE_BYTES {
            break;
        }
        out.push(c);
    }
    let (mut info, mut s) = (
        HostInfo::default(),
        Sample {
            ts_ms,
            ..Sample::default()
        },
    );
    let (mut cpu1, mut cpu2): (Option<String>, Option<String>) = (None, None);
    let (mut mem_avail, mut swap_free) = (None, None);
    let mut seen: Vec<&str> = Vec::new();
    for line in out.lines().take(MAX_PARSE_LINES) {
        let Some((k, v)) = line.trim_end_matches('\r').split_once('=') else {
            continue;
        };
        if k.is_empty()
            || k.len() > 24
            || !k
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            continue;
        }
        if k != "bundle" {
            if seen.contains(&k) {
                continue;
            }
            seen.push(match k {
                "os" => "os",
                "arch" => "arch",
                "kernel" => "kernel",
                "cpu1" => "cpu1",
                "cpu2" => "cpu2",
                "load" => "load",
                "ncpu" => "ncpu",
                "mem_total_kb" => "mem_total_kb",
                "mem_avail_kb" => "mem_avail_kb",
                "swap_total_kb" => "swap_total_kb",
                "swap_free_kb" => "swap_free_kb",
                "uptime" => "uptime",
                "disk" => "disk",
                "os_name" => "os_name",
                "agent_current" => "agent_current",
                _ => continue,
            });
        }
        let v = v.trim();
        match k {
            "os" => info.os = text(v),
            "arch" => info.arch = text(v),
            "kernel" => info.kernel = text(v),
            "os_name" => info.os_name = text(v),
            "cpu1" => cpu1 = Some(v.to_string()),
            "cpu2" => cpu2 = Some(v.to_string()),
            "load" => {
                let mut it = v.split_whitespace();
                let l =
                    [it.next(), it.next(), it.next()].map(|x| x.and_then(|x| float(x, 100_000.0)));
                if let [Some(a), Some(b), Some(c)] = l {
                    (s.load1, s.load5, s.load15) = (Some(a), Some(b), Some(c));
                }
            }
            "ncpu" => info.ncpu = uint(v).filter(|n| (1..=4096).contains(n)).map(|n| n as u32),
            "mem_total_kb" => s.mem_total_kb = uint(v).filter(|n| *n > 0),
            "mem_avail_kb" => mem_avail = uint(v),
            "swap_total_kb" => s.swap_total_kb = uint(v),
            "swap_free_kb" => swap_free = uint(v),
            "uptime" => {
                s.uptime_s = float(v, 1e10).map(|f| f as u64);
            }
            "disk" => {
                let n: Vec<Option<u64>> = v.split_whitespace().map(uint).collect();
                if let [Some(total), Some(used), Some(_)] = n[..] {
                    if total > 0 && used <= total {
                        (s.disk_total_kb, s.disk_used_kb) = (Some(total), Some(used));
                    }
                }
            }
            "agent_current" => {
                // the target of the link: a version, or a path whose last part is one
                info.agent_current = v
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .filter(|x| valid_version(x))
                    .map(str::to_string);
            }
            "bundle" if valid_version(v) && info.bundles.len() < 32 && !info.bundles.iter().any(|b| b == v) => {
                info.bundles.push(v.to_string());
            }
            _ => {}
        }
    }
    if let (Some(a), Some(b)) = (&cpu1, &cpu2) {
        s.cpu_pct = cpu_percent(a, b);
    }
    if let (Some(total), Some(avail)) = (s.mem_total_kb, mem_avail) {
        if avail <= total {
            s.mem_used_kb = Some(total - avail);
        }
    }
    if let (Some(total), Some(free)) = (s.swap_total_kb, swap_free) {
        if free <= total {
            s.swap_used_kb = Some(total - free);
        } else {
            s.swap_total_kb = None;
        }
    }
    info.bundles.sort();
    // `current` only counts when it names a version that is really there
    if info
        .agent_current
        .as_ref()
        .is_some_and(|c| !info.bundles.contains(c))
    {
        info.agent_current = None;
    }
    if !s.has_metric() {
        return Err(HealthFailure::NoMetrics);
    }
    Ok(Reading { info, sample: s })
}

/// One read-only look at the server. The jail, the host key rules and the quoting are those of every other ssh call.
pub fn read_health(ssh: &Ssh, cfg: &ServerCfg, ts_ms: u64) -> Result<Reading, HealthFailure> {
    let out = ssh
        .exec(cfg, &health_script(), HEALTH_TIMEOUT)
        .map_err(HealthFailure::Ssh)?;
    if !out.success() {
        return Err(HealthFailure::Script {
            code: out.code,
            tail: tail(&out.stderr),
        });
    }
    parse_health(&out.stdout_text(), ts_ms)
}

/// The last [`RING_LEN`] samples, in memory only (nothing is written to disk).
#[derive(Debug, Clone, Default)]
pub struct HealthRing {
    samples: VecDeque<Sample>,
}

impl HealthRing {
    pub fn push(&mut self, s: Sample) {
        if self.samples.len() >= RING_LEN {
            self.samples.pop_front();
        }
        self.samples.push_back(s);
    }
    pub fn to_vec(&self) -> Vec<Sample> {
        self.samples.iter().cloned().collect()
    }
    pub fn latest(&self) -> Option<&Sample> {
        self.samples.back()
    }
    pub fn len(&self) -> usize {
        self.samples.len()
    }
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

/// Why the poller does not ask any more. All of them need a person (or a click on Retry).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// ssh could not log in: the key or agent is missing or was refused.
    NeedsSignIn,
    HostKeyUnknown,
    HostKeyChanged,
    /// The host key is not trusted for another reason.
    HostKey,
    /// Refused, no route or unresolvable, several times in a row.
    Unreachable,
    /// Time-outs or other failures, several times in a row.
    Failing,
    /// A jail allows no connection to a server.
    Jailed,
}

impl StopReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::NeedsSignIn => "needs_sign_in",
            Self::HostKeyUnknown => "host_key_unknown",
            Self::HostKeyChanged => "host_key_changed",
            Self::HostKey => "host_key",
            Self::Unreachable => "unreachable",
            Self::Failing => "failing",
            Self::Jailed => "jailed",
        }
    }

    /// The stop that a failed ssh call earns at once (`None` = one failure of a kind that may pass).
    pub fn immediate(kind: SshErrorKind) -> Option<Self> {
        match kind {
            SshErrorKind::Auth | SshErrorKind::NeedsSignIn => Some(Self::NeedsSignIn),
            SshErrorKind::HostKeyUnknown => Some(Self::HostKeyUnknown),
            SshErrorKind::HostKeyChanged => Some(Self::HostKeyChanged),
            SshErrorKind::HostKey => Some(Self::HostKey),
            SshErrorKind::Jailed => Some(Self::Jailed),
            _ => None,
        }
    }

    /// The stop a cached probe result already implies: do not even start polling a server that is known to need a person.
    pub fn from_status(st: &ServerStatus) -> Option<Self> {
        if st.reachable {
            return None;
        }
        let code = st.error.as_ref()?.code.as_str();
        Some(match code {
            "auth" | "needs_sign_in" => Self::NeedsSignIn,
            "host_key_unknown" => Self::HostKeyUnknown,
            "host_key_changed" => Self::HostKeyChanged,
            "host_key" => Self::HostKey,
            "jailed" => Self::Jailed,
            "refused" | "dns" | "timeout" => Self::Unreachable,
            _ => return None,
        })
    }
}

/// What the owner of a [`Poller`] does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Read now.
    Poll,
    /// Nothing visible shows this server: do not read, and do not keep a timer.
    Hidden,
    /// Read after this many ms.
    Wait(u64),
    /// Do not read until [`Poller::resume`].
    Stopped(StopReason),
}

/// The polling rules as a small state machine without a clock or a thread: the caller passes the time in. The owner sleeps, reads and
/// records; this decides.
#[derive(Debug, Clone)]
pub struct Poller {
    visible: bool,
    stopped: Option<StopReason>,
    failures: u32,
    next_at: u64,
    /// When the last read finished (well or badly), if one did.
    last_read: Option<u64>,
    rng: u64,
}

impl Poller {
    pub fn new(seed: u64) -> Self {
        Self {
            visible: false,
            stopped: None,
            failures: 0,
            next_at: 0,
            last_read: None,
            rng: seed | 1,
        }
    }

    fn jitter(&mut self, base: u64) -> u64 {
        // xorshift64: +-20 % so many servers do not tick together
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        let span = base / 5;
        base - span + self.rng % (2 * span + 1)
    }

    /// The card is shown (`true`) or hidden. Showing it reads at once, unless a read is due later anyway and the last one is recent.
    pub fn set_visible(&mut self, visible: bool, now_ms: u64) {
        if visible && !self.visible {
            let soon = self.next_at.min(now_ms + 2_000);
            // ... but not within MIN_REVISIT_MS of the last read, however often the card is shown
            self.next_at = self.last_read.map_or(soon, |t| soon.max(t.saturating_add(MIN_REVISIT_MS)));
        }
        self.visible = visible;
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn stopped(&self) -> Option<StopReason> {
        self.stopped
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// A cached probe result that says the server needs a person stops the poller without a single read.
    pub fn block(&mut self, why: StopReason) {
        self.stopped = Some(why);
    }

    pub fn decide(&mut self, now_ms: u64) -> Decision {
        if let Some(why) = self.stopped {
            return Decision::Stopped(why);
        }
        if !self.visible {
            return Decision::Hidden;
        }
        if now_ms >= self.next_at {
            Decision::Poll
        } else {
            Decision::Wait(self.next_at - now_ms)
        }
    }

    pub fn record_ok(&mut self, now_ms: u64) {
        self.last_read = Some(now_ms);
        self.failures = 0;
        self.next_at = now_ms + self.jitter(BASE_INTERVAL_MS);
    }

    /// Records a failed read; the return value is the stop it caused, if any.
    pub fn record_err(&mut self, kind: SshErrorKind, now_ms: u64) -> Option<StopReason> {
        self.last_read = Some(now_ms);
        self.failures = self.failures.saturating_add(1);
        if let Some(why) = StopReason::immediate(kind) {
            self.stopped = Some(why);
            return Some(why);
        }
        if self.failures >= MAX_FAILURES {
            let why = if matches!(
                kind,
                SshErrorKind::Refused | SshErrorKind::Dns | SshErrorKind::Timeout
            ) {
                StopReason::Unreachable
            } else {
                StopReason::Failing
            };
            self.stopped = Some(why);
            return Some(why);
        }
        let pause = (BASE_INTERVAL_MS << self.failures.min(8)).min(MAX_BACKOFF_MS);
        self.next_at = now_ms + self.jitter(pause);
        None
    }

    /// The person pressed Retry (or fixed the cause and probed again): start over.
    pub fn resume(&mut self, now_ms: u64) {
        self.stopped = None;
        self.failures = 0;
        self.next_at = now_ms;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "os=Linux\narch=x86_64\nkernel=6.8.0-1\ncpu1=cpu  100 0 50 800 50 0 0 0 0 0\ncpu2=cpu  150 0 70 880 50 0 0 0 0 0\nload=0.52 0.58 0.59 1/345 12345\nncpu=8\nmem_total_kb=16000000\nmem_avail_kb=4000000\nswap_total_kb=2000000\nswap_free_kb=1500000\nuptime=93784.12\ndisk=100000000 40000000 60000000\nos_name=Ubuntu 24.04 LTS\nagent_current=1.2.0\nbundle=1.1.0\nbundle=1.2.0\n";

    #[test]
    fn the_script_only_reads() {
        let s = health_script();
        for bad in [
            "sudo", " rm ", "> /", ">>", "mkdir", "chmod", "curl", "wget", "kill", "eval", "ssh ",
        ] {
            assert!(!s.contains(bad), "{bad}");
        }
        assert!(s.contains("/proc/stat") && s.contains("df -Pk") && s.contains("exit 0"));
    }

    #[test]
    fn a_good_reading_parses() {
        let r = parse_health(GOOD, 5).unwrap();
        let s = &r.sample;
        assert_eq!(s.ts_ms, 5);
        // total moved by 150, idle by 80: 70 of 150 was busy
        assert!((s.cpu_pct.unwrap() - 100.0 * 70.0 / 150.0).abs() < 0.01);
        assert_eq!(
            (s.load1, s.load5, s.load15),
            (Some(0.52), Some(0.58), Some(0.59))
        );
        assert_eq!(
            (s.mem_total_kb, s.mem_used_kb),
            (Some(16_000_000), Some(12_000_000))
        );
        assert!((s.mem_pct().unwrap() - 75.0).abs() < 0.01);
        assert_eq!(
            (s.swap_total_kb, s.swap_used_kb),
            (Some(2_000_000), Some(500_000))
        );
        assert!((s.disk_pct().unwrap() - 40.0).abs() < 0.01);
        assert_eq!(s.uptime_s, Some(93784));
        assert_eq!(r.info.os.as_deref(), Some("Linux"));
        assert_eq!(r.info.os_name.as_deref(), Some("Ubuntu 24.04 LTS"));
        assert_eq!(r.info.ncpu, Some(8));
        assert_eq!(r.info.agent_current.as_deref(), Some("1.2.0"));
        assert_eq!(r.info.bundles, ["1.1.0", "1.2.0"]);
    }

    #[test]
    fn a_mac_without_proc_still_gives_the_disk() {
        let r = parse_health("os=Darwin\narch=arm64\ndisk=500 100 400\n", 1).unwrap();
        assert_eq!(r.sample.cpu_pct, None);
        assert_eq!(r.sample.disk_total_kb, Some(500));
    }

    #[test]
    fn noise_and_nothing_are_not_a_reading() {
        for t in [
            "",
            "Welcome to the server\nlast login: today\n",
            "os=Linux\n",
            "disk=oops\n",
            "disk=0 0 0\n",
            "disk=10 20 5\n",
        ] {
            assert_eq!(parse_health(t, 0), Err(HealthFailure::NoMetrics), "{t:?}");
        }
    }

    #[test]
    fn hostile_values_are_dropped_one_by_one() {
        let hostile = [
            // counters that go backwards, do not move, overflow, or are not numbers
            ("cpu1=cpu  100 0 50 800 50\ncpu2=cpu  90 0 50 800 50\ndisk=10 1 9\n", None),
            ("cpu1=cpu  100 0 50 800 50\ncpu2=cpu  100 0 50 800 50\ndisk=10 1 9\n", None),
            ("cpu1=cpu  18446744073709551615 1 1 1\ncpu2=cpu  18446744073709551615 1 1 1\ndisk=10 1 9\n", None),
            ("cpu1=cpu  a b c d\ncpu2=cpu  1 2 3 4\ndisk=10 1 9\n", None),
            ("cpu1=cpu0 1 2 3 4\ncpu2=cpu0 2 3 4 5\ndisk=10 1 9\n", None),
            // everything that moved was idle
            ("cpu1=cpu  1 0 0 5 0\ncpu2=cpu  1 0 0 9 0\ndisk=10 1 9\n", Some(0.0)),
        ];
        for (t, want) in hostile {
            let r = parse_health(t, 0).unwrap();
            assert_eq!(r.sample.cpu_pct, want, "{t:?}");
        }
        let r = parse_health("load=-1 nan inf\nmem_total_kb=-5\nmem_avail_kb=99\nuptime=1e9999\ndisk=1 2 3\nncpu=99999999\nswap_total_kb=1\nswap_free_kb=9\n", 0);
        // only the (invalid) disk was given, so there is no metric
        assert_eq!(r, Err(HealthFailure::NoMetrics));
        let r = parse_health("load=1 2 3\nmem_total_kb=100\nmem_avail_kb=200\nswap_total_kb=1\nswap_free_kb=9\nncpu=99999999\nuptime=NaN\n", 0).unwrap();
        assert_eq!(
            (r.sample.mem_total_kb, r.sample.mem_used_kb),
            (Some(100), None)
        );
        assert_eq!(
            (r.sample.swap_total_kb, r.sample.swap_used_kb),
            (None, None)
        );
        assert_eq!((r.info.ncpu, r.sample.uptime_s), (None, None));
    }

    #[test]
    fn text_fields_are_stripped_capped_and_a_repeated_key_cannot_override() {
        let evil = format!("os_name=\x1b[2J\x07Evil\u{202E}OS {}\nos_name=second\nos=\narch=x86_64\ndisk=1 1 0\nbundle=../../etc\nbundle=ok-1\nagent_current=/etc/passwd\nunknown=1\nBAD KEY=2\n", "x".repeat(500));
        let r = parse_health(&evil, 0).unwrap();
        let n = r.info.os_name.unwrap();
        assert!(
            n.starts_with("[2JEvilOS ")
                && n.chars().count() <= 80
                && !n.contains('\u{1b}')
                && !n.contains('\u{202E}'),
            "{n}"
        );
        assert_eq!(r.info.os, None);
        assert_eq!(r.info.bundles, ["ok-1"]);
        assert_eq!(r.info.agent_current, None);
    }

    #[test]
    fn a_huge_or_endless_output_is_bounded() {
        let mut big = String::from("disk=10 1 9\n");
        for i in 0..100_000 {
            big.push_str(&format!("bundle=v{i}\n"));
        }
        let r = parse_health(&big, 0).unwrap();
        assert!(r.info.bundles.len() <= 32);
        // a metric after the cap is not read
        let mut late = "noise\n".repeat(MAX_PARSE_LINES + 5);
        late.push_str("disk=10 1 9\n");
        assert_eq!(parse_health(&late, 0), Err(HealthFailure::NoMetrics));
    }

    #[test]
    fn the_ring_keeps_sixty() {
        let mut r = HealthRing::default();
        for i in 0..75 {
            r.push(Sample {
                ts_ms: i,
                ..Sample::default()
            });
        }
        assert_eq!(r.len(), RING_LEN);
        assert_eq!(r.to_vec().first().unwrap().ts_ms, 15);
        assert_eq!(r.latest().unwrap().ts_ms, 74);
        r.clear();
        assert!(r.is_empty());
    }

    #[test]
    fn it_polls_only_while_visible_and_with_jitter() {
        let mut p = Poller::new(42);
        assert_eq!(p.decide(0), Decision::Hidden);
        p.set_visible(true, 1_000);
        assert_eq!(p.decide(1_000), Decision::Poll);
        p.record_ok(1_000);
        let Decision::Wait(w) = p.decide(1_000) else {
            panic!()
        };
        assert!((24_000..=36_000).contains(&w), "{w}");
        p.set_visible(false, 2_000);
        assert_eq!(p.decide(100_000), Decision::Hidden);
        // different seeds do not tick together
        let waits: std::collections::BTreeSet<u64> = (1..20u64)
            .map(|s| {
                let mut q = Poller::new(s * 7919);
                q.set_visible(true, 0);
                q.record_ok(0);
                match q.decide(0) {
                    Decision::Wait(w) => w,
                    d => panic!("{d:?}"),
                }
            })
            .collect();
        assert!(waits.len() > 10);
    }

    #[test]
    fn showing_the_card_reads_soon_but_not_in_a_storm() {
        let mut p = Poller::new(1);
        p.set_visible(true, 0);
        p.record_ok(0);
        p.set_visible(false, 5_000);
        p.set_visible(true, 6_000);
        // the next read was due at ~30 s: showing the card pulls it forward, but not to within MIN_REVISIT_MS of the last read
        let Decision::Wait(w) = p.decide(6_000) else {
            panic!()
        };
        assert_eq!(w, MIN_REVISIT_MS - 6_000, "{w}");
        // shown long after the last read, with the read due: it reads at once
        p.set_visible(false, 7_000);
        p.set_visible(true, 40_000);
        assert_eq!(p.decide(40_000), Decision::Poll);
    }

    #[test]
    fn a_login_or_host_key_failure_stops_at_once_and_only_resume_restarts() {
        for (kind, why) in [
            (SshErrorKind::Auth, StopReason::NeedsSignIn),
            (SshErrorKind::HostKeyChanged, StopReason::HostKeyChanged),
            (SshErrorKind::HostKeyUnknown, StopReason::HostKeyUnknown),
            (SshErrorKind::HostKey, StopReason::HostKey),
            (SshErrorKind::Jailed, StopReason::Jailed),
        ] {
            let mut p = Poller::new(3);
            p.set_visible(true, 0);
            assert_eq!(p.record_err(kind, 0), Some(why));
            assert_eq!(p.decide(10_000_000), Decision::Stopped(why));
            p.set_visible(false, 1);
            p.set_visible(true, 2);
            assert_eq!(
                p.decide(10_000_000),
                Decision::Stopped(why),
                "showing the card again must not retry"
            );
            p.resume(20_000_000);
            assert_eq!(p.decide(20_000_000), Decision::Poll);
        }
    }

    #[test]
    fn unreachable_backs_off_then_stops() {
        let mut p = Poller::new(9);
        p.set_visible(true, 0);
        let mut now = 0;
        let mut waits = Vec::new();
        for i in 1..=MAX_FAILURES {
            let r = p.record_err(SshErrorKind::Refused, now);
            if i < MAX_FAILURES {
                assert_eq!(r, None);
                let Decision::Wait(w) = p.decide(now) else {
                    panic!()
                };
                waits.push(w);
                now += w;
            } else {
                assert_eq!(r, Some(StopReason::Unreachable));
            }
        }
        assert!(
            waits.windows(2).all(|w| w[1] > w[0]),
            "growing pauses: {waits:?}"
        );
        assert!(waits.iter().all(|w| *w <= MAX_BACKOFF_MS * 6 / 5));
        assert_eq!(
            p.decide(now + 1_000_000_000),
            Decision::Stopped(StopReason::Unreachable)
        );
        // a success in between resets the count
        let mut q = Poller::new(9);
        q.set_visible(true, 0);
        q.record_err(SshErrorKind::Timeout, 0);
        q.record_ok(0);
        assert_eq!(q.failures(), 0);
    }

    #[test]
    fn an_other_failure_ends_as_failing_not_unreachable() {
        let mut p = Poller::new(5);
        p.set_visible(true, 0);
        let mut last = None;
        for _ in 0..MAX_FAILURES {
            last = p.record_err(SshErrorKind::Other, 0);
        }
        assert_eq!(last, Some(StopReason::Failing));
    }

    #[test]
    fn a_cached_probe_that_needs_a_person_blocks_the_poller() {
        let mut st = ServerStatus::default();
        assert_eq!(StopReason::from_status(&st), None);
        for (code, why) in [
            ("auth", StopReason::NeedsSignIn),
            ("host_key_changed", StopReason::HostKeyChanged),
            ("refused", StopReason::Unreachable),
        ] {
            st.error = Some(crate::probe::StatusError {
                code: code.into(),
                message: String::new(),
                hint: None,
            });
            assert_eq!(StopReason::from_status(&st), Some(why));
        }
        st.reachable = true;
        assert_eq!(StopReason::from_status(&st), None);
        let mut p = Poller::new(1);
        p.set_visible(true, 0);
        p.block(StopReason::NeedsSignIn);
        assert_eq!(p.decide(0), Decision::Stopped(StopReason::NeedsSignIn));
    }

    #[cfg(unix)]
    mod over_ssh {
        use super::*;
        use crate::testkit::*;

        #[test]
        fn the_script_runs_through_the_fake_ssh_and_reads_this_machine() {
            let f = Fake::new();
            let r = read_health(&f.ssh, &f.cfg, 7);
            // CI runners and dev machines have /proc or at least df
            let r = r.expect("a reading");
            assert_eq!(r.sample.ts_ms, 7);
            assert!(r.sample.disk_total_kb.is_some());
            // nothing was written under the fake HOME
            assert_eq!(std::fs::read_dir(&f.home).unwrap().count(), 0);
        }

        #[test]
        fn a_failing_ssh_is_classified() {
            let f = Fake::new();
            let mut cfg = f.cfg.clone();
            cfg.destination = "denied.test".into();
            let e = read_health(&f.ssh, &cfg, 0).unwrap_err();
            assert_eq!(e.kind(), SshErrorKind::Auth);
            cfg.destination = "changedkey.test".into();
            assert_eq!(
                read_health(&f.ssh, &cfg, 0).unwrap_err().kind(),
                SshErrorKind::HostKeyChanged
            );
            cfg.destination = "refused.test".into();
            assert_eq!(
                read_health(&f.ssh, &cfg, 0).unwrap_err().kind(),
                SshErrorKind::Refused
            );
        }
    }
    #[test]
    fn a_card_shown_and_hidden_over_and_over_does_not_become_a_poll_loop() {
        let mut p = Poller::new(7);
        let (mut reads, mut now) = (0u32, 1_000_000u64);
        // every 3 s the card is shown, asked, hidden: for 10 minutes
        while now < 1_000_000 + 600_000 {
            p.set_visible(true, now);
            if p.decide(now) == Decision::Poll {
                reads += 1;
                p.record_ok(now);
            }
            p.set_visible(false, now);
            now += 3_000;
        }
        // one read per MIN_REVISIT_MS at most (the first one is free): 40 plus that one, where it was 200
        assert!(reads <= 41, "{reads} reads");
        assert!(reads >= 10, "{reads} reads: the minimum must not stop polling");
        // after a failure the same holds
        let mut q = Poller::new(7);
        q.set_visible(true, 0);
        q.record_err(SshErrorKind::Timeout, 1_000);
        q.set_visible(false, 1_500);
        q.set_visible(true, 2_000);
        assert!(matches!(q.decide(3_000), Decision::Wait(_)), "2 s after a failed read is not the time to ask again");
    }

    #[test]
    fn a_first_show_still_reads_soon() {
        let mut p = Poller::new(1);
        p.set_visible(true, 5_000);
        assert_eq!(p.decide(5_000 + 2_000), Decision::Poll);
        // and a card shown long after the last read reads at once
        p.record_ok(10_000);
        p.set_visible(false, 11_000);
        p.set_visible(true, 100_000);
        assert_eq!(p.decide(102_000), Decision::Poll);
    }
    #[test]
    fn the_error_text_of_a_server_is_cleaned_for_the_screen() {
        let f = HealthFailure::Script { code: 1, tail: tail("boom\u{1b}[31m red \u{202e}evil\u{0007}\nsecond line") };
        let text = f.to_string();
        assert!(!text.contains('\u{1b}') && !text.contains('\u{202e}') && !text.contains('\u{7}'), "{text:?}");
        assert!(text.contains("boom[31m red evil\nsecond line"), "{text:?}");
    }
}
