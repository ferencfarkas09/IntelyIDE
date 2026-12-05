//! Update of the IDE's agent files on a server: idle only, versioned, atomic, verified, with a way back.
//!
//! What is on a server: `~/.intely/<app version>/resources/{sidecar,sdk-pin,claude-pin}` (one folder per version, side by side), and the
//! symlinks `~/.intely/current` (the version in use) and `~/.intely/previous` (the one before, the rollback copy). An update
//!
//! 1. refuses unless the server is idle (no run of this IDE uses it, and no `sidecar/index.js` process of any IDE runs there),
//! 2. refuses a downgrade (a version lower than `current`, or than the newest folder there; going back is [`update_rollback`] only),
//! 3. hashes the IDE's own bundled files (never anything read back from the server) into a manifest, uploads them to `<version>.tmp`,
//!    and lets the server check every file against that manifest and that nothing else is in the tree,
//! 4. looks at idleness once more, then moves the folder into place and switches `current` with one `rename`,
//! 5. checks that the new sidecar starts (`--probe`); if not, `current` goes back to the previous version at once.
//!
//! The plan (what would change, how many files and bytes, and a `plan_id`) is read-only; the apply takes the `plan_id` the person
//! confirmed and refuses when the files or the server changed since. Nothing here is reachable by an agent: the functions live in
//! [`crate::manage`], which a static test (`tests/manage_guard.rs`) keeps out of the agent host, the sidecar and the MCP server.

use crate::cfg::{valid_version, ServerCfg};
use crate::claudepin;
use crate::probe::{parse_probe, probe_facts};
use crate::quote::sh_quote;
use crate::setup::{parse_sdk_lines, sdk_script, StepState};
use crate::ssh::{tail, Ssh, SshError};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

const T_SHORT: Duration = Duration::from_secs(60);
const T_UPLOAD: Duration = Duration::from_secs(300);
const T_LONG: Duration = Duration::from_secs(600);
/// What an update may upload, at most.
pub const MAX_FILES: usize = 4000;
pub const MAX_BYTES: u64 = 200 * 1024 * 1024;
const TOP_DIRS: [&str; 3] = ["sidecar", "sdk-pin", claudepin::PIN_DIR];

// ---- versions ---------------------------------------------------------------------------------------------------------------------------

/// `1.14.0`, `1.14.0-beta.2`: numbers and an optional pre-release (which sorts before the release). `None` for anything else.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    fn parse(v: &str) -> Option<(Vec<u64>, Option<String>)> {
        let v = v.split('+').next()?;
        let (nums, pre) = match v.split_once('-') {
            Some((n, p)) => (n, Some(p.to_string())),
            None => (v, None),
        };
        let nums: Vec<u64> = nums
            .split('.')
            .map(|p| {
                (!p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| p.parse().ok())
                    .flatten()
            })
            .collect::<Option<_>>()?;
        (!nums.is_empty() && nums.len() <= 4 && pre.as_deref().map_or(true, |p| !p.is_empty()))
            .then_some((nums, pre))
    }
    let ((na, pa), (nb, pb)) = (parse(a)?, parse(b)?);
    let len = na.len().max(nb.len());
    for i in 0..len {
        let (x, y) = (
            na.get(i).copied().unwrap_or(0),
            nb.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return Some(x.cmp(&y));
        }
    }
    Some(match (pa, pb) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(x), Some(y)) => cmp_pre(&x, &y),
    })
}

/// Semver 2.0 pre-release precedence: dot-separated identifiers; numeric ones compare as numbers and sort before alphanumeric ones; a
/// longer list wins when all the shared identifiers are equal. (`beta.2` < `beta.10`.)
fn cmp_pre(a: &str, b: &str) -> Ordering {
    fn num(s: &str) -> Option<&str> {
        (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.trim_start_matches('0'))
    }
    let (mut xa, mut xb) = (a.split('.'), b.split('.'));
    loop {
        match (xa.next(), xb.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let o = match (num(x), num(y)) {
                    // equal-length digit strings compare bytewise, a longer one is the larger number
                    (Some(nx), Some(ny)) => nx.len().cmp(&ny.len()).then_with(|| nx.cmp(ny)),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => x.cmp(y),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

// ---- the manifest of the IDE's own files ---------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFile {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// `sha256  path` for every file of the bundled `sidecar`, `sdk-pin` and `claude-pin` folders, sorted bytewise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub files: Vec<ManifestFile>,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn name_ok(rel: &str) -> bool {
    !rel.is_empty()
        && rel.len() <= 200
        && !rel.starts_with(['-', '/'])
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
        && rel
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/-+@".contains(c))
}

fn walk(
    base: &Path,
    rel: &str,
    out: &mut Vec<ManifestFile>,
    bytes: &mut u64,
) -> Result<(), String> {
    let dir = base.join(rel);
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{rel}: {e}"))?
        .flatten()
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let r = format!("{rel}/{name}");
        let meta = std::fs::symlink_metadata(e.path()).map_err(|e| format!("{r}: {e}"))?;
        if !name_ok(&r) {
            return Err(format!("{r}: the name is not one that may be uploaded"));
        }
        if meta.is_dir() {
            walk(base, &r, out, bytes)?;
        } else if meta.is_file() {
            *bytes += meta.len();
            if out.len() >= MAX_FILES || *bytes > MAX_BYTES {
                return Err(
                    "the files to upload are more than an update takes (4000 files, 200 MB)".into(),
                );
            }
            let data = std::fs::read(e.path()).map_err(|e| format!("{r}: {e}"))?;
            out.push(ManifestFile {
                path: r,
                sha256: hex(&Sha256::digest(&data)),
                size: meta.len(),
            });
        } else {
            return Err(format!("{r}: a link or special file is never uploaded"));
        }
    }
    Ok(())
}

/// Hashes what the IDE would upload. The hashes come from the files of the IDE itself, here, now.
pub fn local_manifest(resources_dir: &Path) -> Result<Manifest, String> {
    for f in [
        "sidecar/index.js",
        "sidecar/sdk-install.js",
        "sdk-pin/tree.sha256",
    ] {
        if !resources_dir.join(f).is_file() {
            return Err(format!("{f} is missing in the IDE's files"));
        }
    }
    let (mut files, mut bytes) = (Vec::new(), 0u64);
    for top in TOP_DIRS {
        if resources_dir.join(top).is_dir() {
            walk(resources_dir, top, &mut files, &mut bytes)?;
        }
    }
    files.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    Ok(Manifest { files })
}

impl Manifest {
    /// The text `sha256sum -c` reads.
    pub fn text(&self) -> String {
        self.files
            .iter()
            .map(|f| format!("{}  {}\n", f.sha256, f.path))
            .collect()
    }
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
    /// The hash of the manifest: names the exact set of files the person confirmed.
    pub fn id(&self) -> String {
        hex(&Sha256::digest(self.text().as_bytes()))
    }
    fn entries(&self) -> Vec<&'static str> {
        TOP_DIRS
            .iter()
            .copied()
            .filter(|t| {
                self.files
                    .iter()
                    .any(|f| f.path.starts_with(&format!("{t}/")))
            })
            .collect()
    }
}

// ---- what is on the server -----------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Remote {
    current: Option<String>,
    previous: Option<String>,
    bundles: Vec<String>,
    /// Processes of any IDE that run a `sidecar/index.js` from `~/.intely`.
    sidecars: u32,
    /// The process list could not be read (or was not reported): idleness is unknown, so the server counts as busy.
    ps_unknown: bool,
}

/// The shell lines that count the agent processes (`kv` must exist). A `ps` that is missing, fails or prints nothing says `unknown`, never `0`:
/// "I could not look" is not "nobody runs".
pub(crate) const SIDECAR_COUNT: &str = r#"if o=$(ps -eo args= 2>/dev/null) && [ -n "$o" ]; then kv sidecars "$(printf '%s\n' "$o" | grep -F "$HOME/.intely/" | grep -F 'sidecar/index.js' | grep -vc 'grep -F')"; else kv sidecars unknown; fi
"#;

/// `Some(n)` for a count the server printed, `None` for anything else (including `unknown`): the caller treats that as not idle.
pub(crate) fn parse_sidecars(v: &str) -> Option<u32> {
    v.trim().parse().ok().filter(|n| *n < 100_000)
}

/// Shell lines that stop a destructive script (exit 55 / 56) when an agent process runs, or the process list cannot be read, at the moment
/// they run: the last look before the step, on the server itself, not a look from a minute ago.
pub(crate) const IDLE_OR_EXIT: &str = r#"if o=$(ps -eo args= 2>/dev/null) && [ -n "$o" ]; then n=$(printf '%s\n' "$o" | grep -F "$HOME/.intely/" | grep -F 'sidecar/index.js' | grep -vc 'grep -F') || true; [ "$n" = 0 ] || { echo "an agent process started on the server; nothing was changed" >&2; exit 55; }; else echo "the process list cannot be read; nothing was changed" >&2; exit 56; fi
"#;
/// The exit codes of [`IDLE_OR_EXIT`].
pub(crate) fn exit_busy(code: i32) -> bool {
    code == 55 || code == 56
}

pub(crate) const PS_UNKNOWN_MSG: &str = "the server's process list could not be read (ps is missing or failed), so it cannot be told whether an agent runs there";

fn state_script() -> String {
    r#"LC_ALL=C; export LC_ALL
kv() { printf '%s=%s\n' "$1" "$(printf %s "$2" | head -n 1 | head -c 200 | tr -d '\r')"; }
kv current "$(readlink "$HOME/.intely/current" 2>/dev/null)"
kv previous "$(readlink "$HOME/.intely/previous" 2>/dev/null)"
@SIDECAR_COUNT@for f in "$HOME"/.intely/*/resources/sidecar/index.js; do
  [ -f "$f" ] || continue
  v=${f#"$HOME"/.intely/}; v=${v%%/*}
  case $v in current|previous) continue;; esac  # the links point at folders that are listed under their own names
  kv bundle "$v"
done
exit 0
"#
    .replace("@SIDECAR_COUNT@", SIDECAR_COUNT)
}

fn link_version(v: &str) -> Option<String> {
    let last = v.trim().trim_end_matches('/').rsplit('/').next()?;
    valid_version(last).then(|| last.to_string())
}

fn parse_state(text: &str) -> Remote {
    let mut r = Remote { ps_unknown: true, ..Remote::default() };
    for line in text.lines().take(200) {
        let Some((k, v)) = line.trim_end_matches('\r').split_once('=') else {
            continue;
        };
        match k {
            "current" if r.current.is_none() => r.current = link_version(v),
            "previous" if r.previous.is_none() => r.previous = link_version(v),
            "sidecars" => match parse_sidecars(v) {
                Some(n) => (r.sidecars, r.ps_unknown) = (n, false),
                None => r.ps_unknown = true,
            },
            "bundle"
                if valid_version(v.trim())
                    && !matches!(v.trim(), "current" | "previous")
                    && r.bundles.len() < 64
                    && !r.bundles.iter().any(|b| b == v.trim()) =>
            {
                r.bundles.push(v.trim().to_string())
            }
            _ => {}
        }
    }
    r.bundles.sort();
    // a link only counts when its folder is really there
    if r.current.as_ref().is_some_and(|c| !r.bundles.contains(c)) {
        r.current = None;
    }
    if r.previous.as_ref().is_some_and(|c| !r.bundles.contains(c)) {
        r.previous = None;
    }
    r
}

fn read_remote(ssh: &Ssh, cfg: &ServerCfg) -> Result<Remote, SshError> {
    let out = ssh.exec(cfg, &state_script(), T_SHORT)?;
    Ok(parse_state(&out.stdout_text()))
}

// ---- plan ----------------------------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// `current` already is this version.
    UpToDate,
    /// There is something to install and nothing in the way.
    Update,
    /// The server has a newer version than this IDE: never installed over it.
    Downgrade,
    /// Nothing of ours is on the server yet: this is Set up, not an update.
    NeedsSetup,
    /// A version name that cannot be compared.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePlan {
    pub app_version: String,
    pub current: Option<String>,
    pub previous: Option<String>,
    pub installed: Vec<String>,
    pub verdict: Verdict,
    pub files: usize,
    pub bytes: u64,
    /// The hash of what would be uploaded, with the server and the versions: the confirmation names it.
    pub plan_id: String,
    /// Runs of this IDE that use the server now.
    pub running: u32,
    /// Agent processes on the server from any IDE.
    pub remote_sidecars: u32,
    /// The Claude CLI the pin names, and whether the IDE-managed one on the server is another version.
    pub claude_pin: Option<String>,
    pub claude_managed: bool,
    pub claude_will_change: bool,
    /// `None` = the update can be applied now; otherwise the reason in one line.
    pub blocked: Option<String>,
}

/// What an update needs to know.
#[derive(Debug, Clone)]
pub struct UpdateOptions {
    /// The IDE's bundled files (`sidecar/`, `sdk-pin/`, `claude-pin/`).
    pub resources_dir: PathBuf,
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStep {
    Check,
    Upload,
    Verify,
    Switch,
    Sdk,
    Claude,
    Finish,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateEvent {
    pub step: UpdateStep,
    pub state: StepState,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateError {
    pub step: UpdateStep,
    /// `busy`, `stale_plan`, `no_downgrade`, `not_set_up`, `files`, `upload`, `verify`, `switch`, `sdk`, `ssh`.
    pub code: &'static str,
    pub message: String,
    pub tail: String,
    /// The switch had happened and was undone: the server runs the version it ran before.
    pub rolled_back: bool,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "update step {:?} failed: {}", self.step, self.message)
    }
}
impl std::error::Error for UpdateError {}

fn fail(step: UpdateStep, code: &'static str, message: impl Into<String>, t: &str) -> UpdateError {
    UpdateError {
        step,
        code,
        message: message.into(),
        tail: tail(t),
        rolled_back: false,
    }
}

fn ssh_fail(step: UpdateStep, e: SshError) -> UpdateError {
    fail(step, "ssh", e.to_string(), &e.detail)
}

fn verdict(app: &str, r: &Remote) -> Verdict {
    if r.current.is_none() && r.bundles.is_empty() {
        return Verdict::NeedsSetup;
    }
    if r.current.as_deref() == Some(app) {
        return Verdict::UpToDate;
    }
    // the references: what is in use AND the newest folder there; an update never goes below either (a rollback is the way to an older one)
    let mut newest: Option<&String> = None;
    for b in &r.bundles {
        match newest.map(|x| compare_versions(b, x)) {
            None | Some(Some(Ordering::Greater)) => newest = Some(b),
            Some(None) => return Verdict::Unknown,
            _ => {}
        }
    }
    let mut verdict = Verdict::Update;
    for reference in r.current.iter().chain(newest) {
        match compare_versions(app, reference) {
            Some(Ordering::Greater) => {}
            // the same version as a folder there, but not in use: switching is not a downgrade
            Some(Ordering::Equal) => {}
            Some(Ordering::Less) => return Verdict::Downgrade,
            None => verdict = Verdict::Unknown,
        }
    }
    verdict
}

fn pin_status(ssh: &Ssh, cfg: &ServerCfg, resources: &Path) -> (Option<String>, bool, bool) {
    let pin = claudepin::read_pin(resources).ok();
    let out = ssh.exec(cfg, "[ -x \"$HOME/.intely/claude/bin/claude\" ] && readlink \"$HOME/.intely/claude\" 2>/dev/null; true\n", T_SHORT).ok();
    let link = out
        .map(|o| o.stdout_text().trim().to_string())
        .unwrap_or_default();
    // managed = the IDE installed it (a `claude-<version>` folder, or the older unpinned folder named `claude`)
    let managed = ssh
        .exec(
            cfg,
            "[ -x \"$HOME/.intely/claude/bin/claude\" ] && echo yes; true\n",
            T_SHORT,
        )
        .ok()
        .is_some_and(|o| o.stdout_text().trim() == "yes");
    let will_change = managed
        && pin.as_ref().is_some_and(|p| {
            link.trim_end_matches('/').rsplit('/').next() != Some(format!("claude-{p}").as_str())
        });
    (pin, managed, will_change)
}

fn plan_id(server: &str, app: &str, remote: &Remote, manifest: &Manifest) -> String {
    let mut h = Sha256::new();
    for part in [
        server,
        app,
        remote.current.as_deref().unwrap_or(""),
        &remote.bundles.join(","),
        &manifest.id(),
    ] {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    }
    hex(&h.finalize())[..32].to_string()
}

/// Read-only: what an update would do. `running` = runs of this IDE that use the server now.
pub fn update_plan(
    ssh: &Ssh,
    cfg: &ServerCfg,
    opts: &UpdateOptions,
    running: u32,
) -> Result<UpdatePlan, UpdateError> {
    use UpdateStep as S;
    if !valid_version(&opts.app_version) {
        return Err(fail(
            S::Check,
            "files",
            "the app version is not usable as a folder name",
            &opts.app_version,
        ));
    }
    let manifest =
        local_manifest(&opts.resources_dir).map_err(|m| fail(S::Check, "files", m, ""))?;
    let remote = read_remote(ssh, cfg).map_err(|e| ssh_fail(S::Check, e))?;
    let v = verdict(&opts.app_version, &remote);
    let (claude_pin, claude_managed, claude_will_change) =
        pin_status(ssh, cfg, &opts.resources_dir);
    let blocked = match (&v, running, remote.sidecars) {
        (Verdict::Update, _, _) if remote.ps_unknown => Some(format!("{PS_UNKNOWN_MSG}; the update waits until it can be told")),
        (Verdict::Update, r, _) if r > 0 => Some(format!("{r} run(s) of this IDE use the server; the update waits until they are finished")),
        (Verdict::Update, _, s) if s > 0 => Some(format!("{s} agent process(es) run on the server (from this or another IDE); the update waits until they end")),
        (Verdict::Downgrade, ..) => Some("the server has newer agent files than this IDE; an update never installs an older version over them".into()),
        (Verdict::NeedsSetup, ..) => Some("nothing of the IDE is on the server yet: use Set up".into()),
        (Verdict::Unknown, ..) => Some("the version names cannot be compared".into()),
        (Verdict::UpToDate, ..) => Some("the server already runs this version".into()),
        _ => None,
    };
    Ok(UpdatePlan {
        app_version: opts.app_version.clone(),
        current: remote.current.clone(),
        previous: remote.previous.clone(),
        installed: remote.bundles.clone(),
        verdict: v,
        files: manifest.files.len(),
        bytes: manifest.bytes(),
        plan_id: plan_id(&cfg.id, &opts.app_version, &remote, &manifest),
        running,
        remote_sidecars: remote.sidecars,
        claude_pin,
        claude_managed,
        claude_will_change,
        blocked,
    })
}

// ---- apply ---------------------------------------------------------------------------------------------------------------------------------

/// Removes the staging folder of a version that did not make it.
fn rm_tmp_script(v: &str) -> String {
    format!(
        "{}rmrf \"$HOME/.intely/\"{}.tmp\n",
        claudepin::RMRF,
        sh_quote(v)
    )
}

fn tmp_prep_script(v: &str) -> String {
    let (v, rmrf) = (sh_quote(v), claudepin::RMRF);
    format!("set -eu\n{rmrf}d=\"$HOME/.intely\"; v={v}\nmkdir -p \"$d\" && chmod 700 \"$d\"\nrmrf \"$d/$v.tmp\"\nmkdir -p \"$d/$v.tmp/resources\"\n")
}

fn verify_script(v: &str) -> String {
    let v = sh_quote(v);
    format!(
        r#"set -eu
d="$HOME/.intely"; v={v}
cd "$d/$v.tmp/resources"
[ -z "$(find . -type l | head -n 1)" ] || {{ echo "the upload holds a symbolic link" >&2; exit 22; }}
find . -type f | sed 's|^\./||' | LC_ALL=C sort > ../files.list
awk '{{print $2}}' ../MANIFEST.sha256 | LC_ALL=C sort > ../expected.list
cmp -s ../files.list ../expected.list || {{ echo "the uploaded files are not exactly the ones of the manifest" >&2; diff ../expected.list ../files.list | head -n 20 >&2; exit 21; }}
# `sha256sum -c` skips a line it cannot read: every line must be a hash and a plain name before it is run, and `--strict` where it exists
bad=$(grep -Evc '^[0-9a-f]{{64}}  [A-Za-z0-9._/+@-]+$' ../MANIFEST.sha256 || true)
[ "$bad" = 0 ] || {{ echo "the manifest holds a line that is not a hash and a name" >&2; exit 24; }}
strict=""; if command -v sha256sum >/dev/null 2>&1 && sha256sum --help 2>&1 | grep -q -- --strict; then strict="--strict"; fi
if command -v sha256sum >/dev/null 2>&1; then sha256sum -c $strict ../MANIFEST.sha256 >/dev/null </dev/null
else shasum -a 256 -c $strict ../MANIFEST.sha256 >/dev/null </dev/null; fi
echo verified
"#
    )
}

fn switch_script(v: &str) -> String {
    let v = sh_quote(v);
    let (swap, rmrf, idle) = (claudepin::SWAP_LINK, claudepin::RMRF, IDLE_OR_EXIT);
    format!(
        r#"set -eu
{swap}{rmrf}d="$HOME/.intely"; v={v}
{idle}[ -f "$d/$v.tmp/resources/sidecar/index.js" ] || {{ echo "the staged files are gone" >&2; exit 23; }}
chmod 600 "$d/$v.tmp/resources/sidecar/index.js" "$d/$v.tmp/resources/sidecar/sdk-install.js"
rm -f "$d/$v.tmp/files.list" "$d/$v.tmp/expected.list"
prev=$(readlink "$d/current" 2>/dev/null || true); prev=${{prev##*/}}
rmrf "$d/$v.old"
if [ -d "$d/$v" ]; then mv "$d/$v" "$d/$v.old"; fi
mv "$d/$v.tmp" "$d/$v"
swap_link "$v" "$d/current"
case "$prev" in ""|"$v"|*[!A-Za-z0-9._+-]*) ;; *) if [ -d "$d/$prev" ]; then swap_link "$prev" "$d/previous"; fi;; esac
rmrf "$d/$v.old"
cur=$(readlink "$d/current" 2>/dev/null || true); prv=$(readlink "$d/previous" 2>/dev/null || true); n=0
for p in $(ls -1t "$d" 2>/dev/null); do
  case $p in *[!A-Za-z0-9._+-]*|*.tmp|*.old|current|previous|claude*|node*|downloads|shims) continue;; esac
  [ -f "$d/$p/resources/sidecar/index.js" ] || continue
  if [ "$p" = "${{cur##*/}}" ] || [ "$p" = "${{prv##*/}}" ]; then continue; fi
  n=$((n+1)); if [ "$n" -gt 2 ]; then rmrf "$d/$p"; fi
done
echo switched
"#
    )
}

/// The way back that undoes a failed update (no idleness check: it puts the server back as it was).
fn rollback_script() -> String {
    rollback_script_with("")
}

/// The person's rollback: the server itself looks once more, right before the switch.
fn rollback_script_checked() -> String {
    rollback_script_with(IDLE_OR_EXIT)
}

fn rollback_script_with(idle: &str) -> String {
    let swap = claudepin::SWAP_LINK;
    format!(
        r#"set -eu
{swap}d="$HOME/.intely"
{idle}prv=$(readlink "$d/previous" 2>/dev/null || true); prv=${{prv##*/}}
cur=$(readlink "$d/current" 2>/dev/null || true); cur=${{cur##*/}}
case "$prv" in ""|*[!A-Za-z0-9._+-]*) echo "there is no previous version to go back to" >&2; exit 41;; esac
[ -f "$d/$prv/resources/sidecar/index.js" ] || {{ echo "the previous version's files are gone" >&2; exit 42; }}
swap_link "$prv" "$d/current"
case "$cur" in ""|"$prv"|*[!A-Za-z0-9._+-]*) ;; *) swap_link "$cur" "$d/previous";; esac
echo "$prv"
"#
    )
}

fn check_script(node: &str, v: &str) -> String {
    let (n, v) = (sh_quote(node), sh_quote(v));
    format!(
        r#"d="$HOME/.intely"; v={v}
c=$(readlink "$d/current" 2>/dev/null || true)
[ "${{c##*/}}" = "$v" ] || {{ echo "current does not point at $v" >&2; exit 31; }}
[ -f "$d/current/resources/sidecar/index.js" ] || {{ echo "current has no sidecar" >&2; exit 32; }}
out=$({n} "$d/current/resources/sidecar/index.js" --probe </dev/null 2>/dev/null | head -n 1)
printf 'sidecar_probe=%s\n' "$out"
"#
    )
}

/// The outcome of a finished update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateOutcome {
    pub from: Option<String>,
    pub to: String,
    pub sdk_installed: bool,
    /// The pinned Claude CLI was (re)installed.
    pub claude_installed: bool,
    /// The Claude step failed; the old CLI is still in place and the update itself stands.
    pub claude_error: Option<String>,
}

fn ev(on: &dyn Fn(UpdateEvent), step: UpdateStep, state: StepState, m: impl Into<String>) {
    on(UpdateEvent {
        step,
        state,
        message: m.into(),
    });
}

fn idle(
    ssh: &Ssh,
    cfg: &ServerCfg,
    busy: &dyn Fn() -> u32,
    step: UpdateStep,
) -> Result<Remote, UpdateError> {
    let n = busy();
    if n > 0 {
        return Err(fail(
            step,
            "busy",
            format!("{n} run(s) of this IDE use the server; the update only runs when it is idle"),
            "",
        ));
    }
    let r = read_remote(ssh, cfg).map_err(|e| ssh_fail(step.clone(), e))?;
    if r.ps_unknown {
        return Err(fail(step, "busy", format!("{PS_UNKNOWN_MSG}; the update only runs when it is known to be idle"), ""));
    }
    if r.sidecars > 0 {
        return Err(fail(
            step,
            "busy",
            format!(
                "{} agent process(es) run on the server; the update only runs when it is idle",
                r.sidecars
            ),
            "",
        ));
    }
    Ok(r)
}

fn run(
    ssh: &Ssh,
    cfg: &ServerCfg,
    step: UpdateStep,
    code: &'static str,
    script: &str,
    timeout: Duration,
    what: &str,
) -> Result<String, UpdateError> {
    let out = ssh
        .exec(cfg, script, timeout)
        .map_err(|e| ssh_fail(step.clone(), e))?;
    if out.success() {
        return Ok(out.stdout_text());
    }
    let both = format!("{}\n{}", out.stderr, out.stdout_text());
    // the server's own last look found an agent (or could not look): the same "busy" as the looks before
    let code = if exit_busy(out.code) { "busy" } else { code };
    Err(fail(
        step,
        code,
        format!("{what} (exit {})", out.code),
        &both,
    ))
}

/// Applies the update the person confirmed (`plan_id` from [`update_plan`]). `busy` counts the runs of this IDE on the server and is asked
/// twice: before anything is uploaded and right before the switch.
pub fn update_apply(
    ssh: &Ssh,
    cfg: &ServerCfg,
    opts: &UpdateOptions,
    plan_id_confirmed: &str,
    busy: &dyn Fn() -> u32,
    on: &dyn Fn(UpdateEvent),
) -> Result<UpdateOutcome, UpdateError> {
    let r = run_update(ssh, cfg, opts, plan_id_confirmed, busy, on);
    if let Err(e) = &r {
        ev(on, e.step.clone(), StepState::Failed, e.message.clone());
    }
    r
}

fn run_update(
    ssh: &Ssh,
    cfg: &ServerCfg,
    opts: &UpdateOptions,
    confirmed: &str,
    busy: &dyn Fn() -> u32,
    on: &dyn Fn(UpdateEvent),
) -> Result<UpdateOutcome, UpdateError> {
    use StepState as T;
    use UpdateStep as S;
    let v = opts.app_version.as_str();
    if !valid_version(v) {
        return Err(fail(
            S::Check,
            "files",
            "the app version is not usable as a folder name",
            v,
        ));
    }
    ev(on, S::Check, T::Started, "checking that the server is idle");
    let manifest =
        local_manifest(&opts.resources_dir).map_err(|m| fail(S::Check, "files", m, ""))?;
    let remote = idle(ssh, cfg, busy, S::Check)?;
    let now = plan_id(&cfg.id, v, &remote, &manifest);
    if now != confirmed {
        return Err(fail(
            S::Check,
            "stale_plan",
            "the files or the server changed since the plan was shown; look at the plan again",
            "",
        ));
    }
    match verdict(v, &remote) {
        Verdict::Update => {}
        Verdict::Downgrade => return Err(fail(S::Check, "no_downgrade", "the server has newer agent files than this IDE; an update never installs an older version", "")),
        Verdict::NeedsSetup => return Err(fail(S::Check, "not_set_up", "nothing of the IDE is on the server yet: use Set up", "")),
        Verdict::UpToDate => return Err(fail(S::Check, "stale_plan", "the server already runs this version", "")),
        Verdict::Unknown => return Err(fail(S::Check, "no_downgrade", "the version names cannot be compared, so nothing is installed", "")),
    }
    ev(
        on,
        S::Check,
        T::Done,
        format!(
            "idle; {} -> {v}",
            remote.current.as_deref().unwrap_or("(no current)")
        ),
    );

    ev(
        on,
        S::Upload,
        T::Started,
        format!(
            "uploading {} files ({} KB) to {v}.tmp",
            manifest.files.len(),
            manifest.bytes() / 1024
        ),
    );
    run(
        ssh,
        cfg,
        S::Upload,
        "upload",
        &tmp_prep_script(v),
        T_SHORT,
        "cannot prepare the staging folder on the server",
    )?;
    let entries = manifest.entries();
    ssh.push_tar(
        cfg,
        &opts.resources_dir,
        &entries,
        &format!("~/.intely/{v}.tmp/resources"),
        T_UPLOAD,
    )
    .map_err(|e| ssh_fail(S::Upload, e))?;
    let put = format!(
        "sh -c {}",
        sh_quote(&format!("cat > \"$HOME/.intely/{v}.tmp/MANIFEST.sha256\""))
    );
    let w = ssh
        .exec_with(cfg, &put, manifest.text().as_bytes(), T_SHORT, 4096)
        .map_err(|e| ssh_fail(S::Upload, e))?;
    if !w.success() {
        return Err(fail(
            S::Upload,
            "upload",
            "cannot write the manifest on the server",
            &w.stderr,
        ));
    }
    ev(on, S::Upload, T::Done, "uploaded");

    ev(
        on,
        S::Verify,
        T::Started,
        "the server checks every file against the manifest the IDE made",
    );
    let verified = run(
        ssh,
        cfg,
        S::Verify,
        "verify",
        &verify_script(v),
        T_LONG,
        "the uploaded files do not match the manifest",
    );
    if let Err(e) = verified {
        let _ = ssh.exec(cfg, &rm_tmp_script(v), T_SHORT);
        return Err(e);
    }
    ev(
        on,
        S::Verify,
        T::Done,
        format!(
            "{} files verified, nothing else in the tree",
            manifest.files.len()
        ),
    );

    ev(
        on,
        S::Switch,
        T::Started,
        "looking at idleness once more, then switching",
    );
    if let Err(e) = idle(ssh, cfg, busy, S::Switch) {
        let _ = ssh.exec(cfg, &rm_tmp_script(v), T_SHORT);
        return Err(e);
    }
    if let Err(e) = run(
        ssh,
        cfg,
        S::Switch,
        "switch",
        &switch_script(v),
        T_SHORT,
        "cannot move the new version into place",
    ) {
        if e.code == "busy" {
            // the server's own last look found an agent: nothing was moved, the staging folder goes
            let _ = ssh.exec(cfg, &rm_tmp_script(v), T_SHORT);
        }
        return Err(e);
    }

    // the new sidecar has to start; if it does not, the old version is back before anyone notices
    let facts = probe_facts(ssh, cfg, v).map_err(|e| ssh_fail(S::Switch, e))?;
    let node = facts.node.clone().unwrap_or_else(|| "node".into());
    let back = |ssh: &Ssh, mut e: UpdateError| -> UpdateError {
        e.rolled_back = remote.current.is_some()
            && ssh
                .exec(cfg, &rollback_script(), T_SHORT)
                .is_ok_and(|o| o.success());
        e
    };
    let checked = ssh
        .exec(cfg, &check_script(&node, v), T_SHORT)
        .map_err(|e| back(ssh, ssh_fail(S::Switch, e)))?;
    if !checked.success() {
        return Err(back(
            ssh,
            fail(
                S::Switch,
                "switch",
                format!("the new version did not check out (exit {})", checked.code),
                &checked.stderr,
            ),
        ));
    }
    let probe = parse_probe(&checked.stdout_text());
    if probe.sidecar_probe.as_deref().unwrap_or("").is_empty() {
        return Err(back(
            ssh,
            fail(
                S::Switch,
                "switch",
                "the new sidecar did not answer --probe",
                &checked.stdout_text(),
            ),
        ));
    }
    ev(
        on,
        S::Switch,
        T::Done,
        format!(
            "current is {v}; {} stays as the rollback copy",
            remote.current.as_deref().unwrap_or("nothing")
        ),
    );

    let mut out = UpdateOutcome {
        from: remote.current.clone(),
        to: v.to_string(),
        sdk_installed: false,
        claude_installed: false,
        claude_error: None,
    };
    if probe.sdk().ok {
        ev(
            on,
            S::Sdk,
            T::Skipped,
            "the Agent SDK is installed and verified",
        );
    } else {
        // the switch is done; the SDK folder is written next, and an agent that started meanwhile must not find it half there
        // the switch already happened: an agent that appeared meanwhile sends the old version back (a server on the new version with no SDK
        // would look up to date to the next plan)
        idle(ssh, cfg, busy, S::Sdk).map_err(|e| back(ssh, e))?;
        ev(
            on,
            S::Sdk,
            T::Started,
            "installing the Agent SDK of this version",
        );
        let o = ssh
            .exec(cfg, &sdk_script(&node, v), T_LONG)
            .map_err(|e| back(ssh, ssh_fail(S::Sdk, e)))?;
        let text = o.stdout_text();
        let (_, result) = parse_sdk_lines(&text);
        match result {
            Some(Ok(m)) if o.success() => ev(on, S::Sdk, T::Done, m),
            Some(Err(why)) => {
                return Err(back(
                    ssh,
                    fail(
                        S::Sdk,
                        "sdk",
                        format!("the SDK installer failed: {why}"),
                        &o.stderr,
                    ),
                ))
            }
            _ => {
                return Err(back(
                    ssh,
                    fail(
                        S::Sdk,
                        "sdk",
                        format!("the SDK installer ended without a result (exit {})", o.code),
                        &format!("{}\n{text}", o.stderr),
                    ),
                ))
            }
        }
        out.sdk_installed = true;
    }

    // the Claude CLI: only the copy the IDE installed itself, only when the pin names another version; a failure leaves the old one
    let (pin, managed, will_change) = pin_status(ssh, cfg, &opts.resources_dir);
    if !managed {
        ev(
            on,
            S::Claude,
            T::Skipped,
            "the Claude CLI on this server is your own; it is not touched",
        );
    } else if !will_change {
        ev(
            on,
            S::Claude,
            T::Skipped,
            "the Claude CLI already is the pinned version",
        );
    } else if let Err(e) = idle(ssh, cfg, busy, S::Claude) {
        ev(on, S::Claude, T::Skipped, format!("{}; the old Claude CLI is still in place", e.message));
        out.claude_error = Some(e.message);
    } else if pin.is_some() {
        ev(
            on,
            S::Claude,
            T::Started,
            "installing the pinned Claude CLI beside the old one",
        );
        match claudepin::install(ssh, cfg, &opts.resources_dir, &node) {
            Ok(said) => {
                out.claude_installed = true;
                ev(on, S::Claude, T::Done, said);
            }
            Err(e) if e.unsupported => ev(on, S::Claude, T::Skipped, e.message),
            Err(e) => {
                ev(
                    on,
                    S::Claude,
                    T::Failed,
                    format!("{}; the old Claude CLI is still in place", e.message),
                );
                out.claude_error = Some(e.message);
            }
        }
    }
    ev(on, S::Finish, T::Done, format!("the server runs {v}"));
    Ok(out)
}

/// Goes back to the previous version (the rollback copy) with one atomic switch. Idle only.
pub fn update_rollback(
    ssh: &Ssh,
    cfg: &ServerCfg,
    busy: &dyn Fn() -> u32,
) -> Result<String, UpdateError> {
    use UpdateStep as S;
    idle(ssh, cfg, busy, S::Switch)?;
    let out = run(
        ssh,
        cfg,
        S::Switch,
        "switch",
        &rollback_script_checked(),
        T_SHORT,
        "cannot go back",
    )?;
    Ok(out.trim().to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::testkit::*;
    use std::cell::RefCell;

    fn opts(res: PathBuf, v: &str) -> UpdateOptions {
        UpdateOptions {
            resources_dir: res,
            app_version: v.into(),
        }
    }

    fn server_with(f: &Fake, versions: &[&str], current: Option<&str>) {
        f.stub_node("v24.9.0");
        for v in versions {
            let d = f.home.join(format!(".intely/{v}/resources/sidecar"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("index.js"), "case \"$*\" in *--probe*) echo '{\"sidecar\":\"t\",\"sdk\":{\"ok\":true}}';; esac\n").unwrap();
        }
        if let Some(c) = current {
            std::os::unix::fs::symlink(c, f.home.join(".intely/current")).unwrap();
        }
    }

    fn apply(
        f: &Fake,
        o: &UpdateOptions,
        busy: u32,
    ) -> (Result<UpdateOutcome, UpdateError>, Vec<UpdateEvent>) {
        let plan = update_plan(&f.ssh, &f.cfg, o, busy).unwrap();
        let events = RefCell::new(Vec::new());
        let r = update_apply(&f.ssh, &f.cfg, o, &plan.plan_id, &|| busy, &|e| {
            events.borrow_mut().push(e)
        });
        (r, events.into_inner())
    }

    #[test]
    fn versions_compare_and_reject_nonsense() {
        use Ordering::*;
        for (a, b, w) in [
            ("1.14.0", "1.13.9", Greater),
            ("1.2", "1.2.0", Equal),
            ("1.2.0-beta.1", "1.2.0", Less),
            ("2.0.0", "10.0.0", Less),
            ("1.0.0-b", "1.0.0-a", Greater),
            ("1.2.0+build5", "1.2.0", Equal),
        ] {
            assert_eq!(compare_versions(a, b), Some(w), "{a} {b}");
        }
        for bad in [
            "",
            "x",
            "1..2",
            "1.2.x",
            "v1.2",
            "1.2.3.4.5",
            "-1.0",
            "1.0-",
            "99999999999.0",
        ] {
            assert_eq!(compare_versions(bad, "1.0.0"), None, "{bad}");
        }
    }

    #[test]
    fn the_manifest_hashes_the_bundled_files_sorted_and_refuses_links_and_odd_names() {
        let f = Fake::new();
        let res = f.resources("res", true);
        let m = local_manifest(&res).unwrap();
        let names: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        assert!(names.contains(&"sidecar/index.js") && names.contains(&"claude-pin/package.json"));
        let idx = m
            .files
            .iter()
            .find(|f| f.path == "sdk-pin/tree.sha256")
            .unwrap();
        assert_eq!(idx.sha256, hex(&Sha256::digest(b"abc\n")));
        assert!(m
            .text()
            .contains(&format!("{}  sdk-pin/tree.sha256\n", idx.sha256)));
        assert_eq!(m.id().len(), 64);
        std::os::unix::fs::symlink("/etc/passwd", res.join("sidecar/evil")).unwrap();
        assert!(local_manifest(&res).unwrap_err().contains("link"));
        std::fs::remove_file(res.join("sidecar/evil")).unwrap();
        std::fs::write(res.join("sidecar/bad name"), "x").unwrap();
        assert!(local_manifest(&res).unwrap_err().contains("name"));
        std::fs::remove_file(res.join("sidecar/bad name")).unwrap();
        std::fs::remove_file(res.join("sidecar/sdk-install.js")).unwrap();
        assert!(local_manifest(&res).is_err());
    }

    #[test]
    fn the_staging_folder_is_removed_on_one_file_system_where_rm_can() {
        for sc in [rm_tmp_script("1.1.0"), tmp_prep_script("1.1.0")] {
            assert!(
                !sc.replace(claudepin::RMRF, "").contains("rm -rf") && sc.contains("rmrf "),
                "{sc}"
            );
        }
    }

    #[test]
    fn verdicts() {
        let r = |cur: Option<&str>, b: &[&str]| Remote {
            current: cur.map(Into::into),
            bundles: b.iter().map(|s| s.to_string()).collect(),
            ..Remote::default()
        };
        assert_eq!(
            verdict("1.2.0", &r(Some("1.2.0"), &["1.2.0"])),
            Verdict::UpToDate
        );
        assert_eq!(
            verdict("1.3.0", &r(Some("1.2.0"), &["1.2.0"])),
            Verdict::Update
        );
        assert_eq!(
            verdict("1.1.0", &r(Some("1.2.0"), &["1.2.0"])),
            Verdict::Downgrade
        );
        assert_eq!(verdict("1.2.0", &r(None, &["1.2.0"])), Verdict::Update);
        assert_eq!(
            verdict("1.1.0", &r(None, &["1.2.0", "1.0.0"])),
            Verdict::Downgrade
        );
        assert_eq!(verdict("1.1.0", &r(None, &[])), Verdict::NeedsSetup);
        assert_eq!(
            verdict("1.1.0", &r(Some("weird"), &["weird"])),
            Verdict::Unknown
        );
    }

    #[test]
    fn the_server_state_parses_and_distrusts_links() {
        let t = "current=1.2.0\nprevious=/etc/x/1.1.0\nsidecars=2\nbundle=1.1.0\nbundle=1.2.0\nbundle=current\nbundle=previous\nbundle=../x\nnoise\ncurrent=9.9.9\n";
        let r = parse_state(t);
        assert_eq!(
            (r.current.as_deref(), r.previous.as_deref(), r.sidecars),
            (Some("1.2.0"), Some("1.1.0"), 2)
        );
        assert_eq!(r.bundles, ["1.1.0", "1.2.0"]);
        assert_eq!(
            parse_state("current=1.0.0\n").current,
            None,
            "a link to a folder that is not there is no current"
        );
        assert_eq!(parse_state("sidecars=99999999999\n").sidecars, 0);
    }

    #[test]
    fn pre_release_identifiers_compare_as_semver_says() {
        use Ordering::*;
        for (a, b, w) in [
            ("1.14.0-beta.2", "1.14.0-beta.10", Less),
            ("1.14.0-beta.10", "1.14.0-beta.2", Greater),
            ("1.0.0-alpha", "1.0.0-alpha.1", Less),
            ("1.0.0-alpha.1", "1.0.0-alpha.beta", Less),
            ("1.0.0-alpha.beta", "1.0.0-beta", Less),
            ("1.0.0-beta.11", "1.0.0-rc.1", Less),
            ("1.0.0-rc.1", "1.0.0", Less),
            ("1.0.0-1", "1.0.0-01", Equal),
            ("1.0.0-9", "1.0.0-10", Less),
            ("1.0.0-9", "1.0.0-a", Less),
            ("1.0.0-beta.2", "1.0.0-beta.2", Equal),
        ] {
            assert_eq!(compare_versions(a, b), Some(w), "{a} {b}");
        }
        let r = Remote { current: Some("1.14.0-beta.10".into()), bundles: vec!["1.14.0-beta.10".into()], ..Remote::default() };
        assert_eq!(verdict("1.14.0-beta.2", &r), Verdict::Downgrade, "a lexical compare called this an update");
        assert_eq!(verdict("1.14.0-beta.11", &r), Verdict::Update);
    }

    #[test]
    fn an_update_never_goes_below_the_newest_folder_either() {
        // docs/remote-servers.md: "lower than current, or than the newest folder"; current is the older one here (after a rollback)
        let r = Remote { current: Some("1.1.0".into()), previous: Some("1.3.0".into()), bundles: vec!["1.1.0".into(), "1.3.0".into()], ..Remote::default() };
        assert_eq!(verdict("1.2.0", &r), Verdict::Downgrade);
        assert_eq!(verdict("1.3.0", &r), Verdict::Update, "the same as the newest folder is switching to it, not a downgrade");
        assert_eq!(verdict("1.4.0", &r), Verdict::Update);
        assert_eq!(verdict("1.0.0", &r), Verdict::Downgrade);
        // the links are not folders
        let t = parse_state("current=1.1.0\nbundle=current\nbundle=1.1.0\nbundle=previous\n");
        assert_eq!(t.bundles, ["1.1.0"]);
    }

    #[test]
    fn an_unreadable_process_list_is_not_an_idle_server_for_an_update() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        let o = opts(f.resources("res", true), "1.1.0");
        for ps in ["echo 'ps: unknown option' >&2; exit 1", "exit 127", "exit 0"] {
            f.stub("ps", ps);
            let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
            assert!(plan.blocked.as_deref().unwrap_or("").contains("process list"), "{ps}: {:?}", plan.blocked);
            let e = update_apply(&f.ssh, &f.cfg, &o, &plan.plan_id, &|| 0, &|_| {}).unwrap_err();
            assert_eq!(e.code, "busy", "{ps}");
            assert!(e.message.contains("process list"));
            assert!(update_rollback(&f.ssh, &f.cfg, &|| 0).is_err());
            assert!(!f.home.join(".intely/1.1.0").exists() && !f.home.join(".intely/1.1.0.tmp").exists());
        }
        assert!(parse_state("current=1.0.0\n").ps_unknown && !parse_state("sidecars=0\n").ps_unknown && parse_state("sidecars=unknown\n").ps_unknown);
    }

    #[test]
    fn a_malformed_manifest_line_is_refused_even_where_sha256sum_would_skip_it() {
        let f = Fake::new();
        let d = f.home.join(".intely/9.9.9.tmp");
        std::fs::create_dir_all(d.join("resources/sidecar")).unwrap();
        std::fs::write(d.join("resources/sidecar/index.js"), "x").unwrap();
        // the name is listed, the hash is not a hash: a plain `sha256sum -c` warns and checks nothing for this file
        std::fs::write(d.join("MANIFEST.sha256"), "not-a-hash  sidecar/index.js\n").unwrap();
        let out = f.ssh.exec(&f.cfg, &verify_script("9.9.9"), T_SHORT).unwrap();
        assert!(!out.success(), "{}", out.stderr);
        assert!(out.stderr.contains("not a hash"), "{}", out.stderr);
        let good = hex(&Sha256::digest(b"x"));
        std::fs::write(d.join("MANIFEST.sha256"), format!("{good}  sidecar/index.js\n")).unwrap();
        assert!(f.ssh.exec(&f.cfg, &verify_script("9.9.9"), T_SHORT).unwrap().success());
        std::fs::write(d.join("MANIFEST.sha256"), format!("{}  sidecar/index.js\n", "0".repeat(64))).unwrap();
        assert!(!f.ssh.exec(&f.cfg, &verify_script("9.9.9"), T_SHORT).unwrap().success());
    }

    #[test]
    fn removals_stay_on_one_file_system_where_rm_can() {
        for s in [switch_script("1.0"), tmp_prep_script("1.0")] {
            assert!(s.contains("--one-file-system") && !s.contains("rm -rf \"$d"), "{s}");
        }
    }

    /// A `ps` that reports no agent for its first `n - 1` calls and one from the n-th on: a run that starts in the middle of an operation.
    fn ps_agent_from_call(f: &Fake, n: u32) {
        f.stub(
            "ps",
            &format!(
                "c=$(cat \"$HOME/../ps-count\" 2>/dev/null || echo 0); c=$((c+1)); echo $c > \"$HOME/../ps-count\"\nif [ $c -ge {n} ]; then echo \"node $HOME/.intely/1.0.0/resources/sidecar/index.js\"; else echo init; fi"
            ),
        );
    }

    #[test]
    fn an_agent_that_starts_between_the_last_look_and_the_switch_stops_the_update() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        let o = opts(f.resources("res", true), "1.1.0");
        let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
        // from here: 1 = the check, 2 = right before the switch, 3 = the switch script itself
        ps_agent_from_call(&f, 3);
        let e = update_apply(&f.ssh, &f.cfg, &o, &plan.plan_id, &|| 0, &|_| {}).unwrap_err();
        assert_eq!(e.code, "busy", "{e:?}");
        assert!(e.message.contains("exit 55"), "{}", e.message);
        let d = f.home.join(".intely");
        assert_eq!(std::fs::read_link(d.join("current")).unwrap().to_string_lossy(), "1.0.0");
        assert!(!d.join("1.1.0").exists() && !d.join("1.1.0.tmp").exists());
    }

    #[test]
    fn a_rollback_is_checked_on_the_server_right_before_the_switch() {
        let f = Fake::new();
        server_with(&f, &["1.0.0", "1.1.0"], Some("1.1.0"));
        std::os::unix::fs::symlink("1.0.0", f.home.join(".intely/previous")).unwrap();
        ps_agent_from_call(&f, 2); // 1 = the look of `idle`, 2 = the script
        let e = update_rollback(&f.ssh, &f.cfg, &|| 0).unwrap_err();
        assert_eq!(e.code, "busy", "{e:?}");
        assert_eq!(std::fs::read_link(f.home.join(".intely/current")).unwrap().to_string_lossy(), "1.1.0");
        // the recovery script of a failed update has no such check: it puts things back
        assert!(!rollback_script().contains("exit 55") && rollback_script_checked().contains("exit 55"));
    }

    #[test]
    fn scripts_use_no_sudo_and_quote_the_version() {
        for s in [
            tmp_prep_script("1.0"),
            verify_script("1.0"),
            switch_script("1.0"),
            rollback_script(),
            check_script("/usr/bin/node", "1.0"),
            state_script(),
        ] {
            assert!(!s.contains("sudo"));
        }
        assert!(switch_script("1.0").contains("v='1.0'"));
        // the switch is a rename of a symlink, never `ln -sf` over the live one
        assert!(
            switch_script("1.0").contains("swap_link \"$v\" \"$d/current\"")
                && !switch_script("1.0").contains("ln -sfn")
        );
    }

    #[test]
    fn an_update_runs_end_to_end_and_keeps_the_old_version_as_the_rollback_copy() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        let res = f.resources("res", true);
        let (r, ev) = apply(&f, &opts(res, "1.1.0"), 0);
        let out = r.unwrap();
        assert_eq!(
            (out.from.as_deref(), out.to.as_str()),
            (Some("1.0.0"), "1.1.0")
        );
        let d = f.home.join(".intely");
        assert_eq!(
            std::fs::read_link(d.join("current"))
                .unwrap()
                .to_string_lossy(),
            "1.1.0"
        );
        assert_eq!(
            std::fs::read_link(d.join("previous"))
                .unwrap()
                .to_string_lossy(),
            "1.0.0"
        );
        assert!(
            d.join("1.0.0/resources/sidecar/index.js").is_file(),
            "the old version is untouched"
        );
        assert!(
            d.join("1.1.0/resources/sidecar/index.js").is_file()
                && d.join("1.1.0/MANIFEST.sha256").is_file()
        );
        assert!(!d.join("1.1.0.tmp").exists() && !d.join("1.1.0/files.list").exists());
        let steps: Vec<_> = ev.iter().map(|e| (e.step.clone(), e.state)).collect();
        assert!(
            steps.contains(&(UpdateStep::Verify, StepState::Done))
                && steps.contains(&(UpdateStep::Finish, StepState::Done))
        );
        // and now the plan says up to date; going back works and is itself reversible
        let o = opts(f.resources("res2", true), "1.1.0");
        assert_eq!(
            update_plan(&f.ssh, &f.cfg, &o, 0).unwrap().verdict,
            Verdict::UpToDate
        );
        assert_eq!(update_rollback(&f.ssh, &f.cfg, &|| 0).unwrap(), "1.0.0");
        assert_eq!(
            std::fs::read_link(d.join("current"))
                .unwrap()
                .to_string_lossy(),
            "1.0.0"
        );
        assert_eq!(
            std::fs::read_link(d.join("previous"))
                .unwrap()
                .to_string_lossy(),
            "1.1.0"
        );
    }

    #[test]
    fn a_busy_server_is_never_touched() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        let res = f.resources("res", true);
        let o = opts(res, "1.1.0");
        let plan = update_plan(&f.ssh, &f.cfg, &o, 2).unwrap();
        assert_eq!(plan.verdict, Verdict::Update);
        assert!(plan.blocked.as_deref().unwrap().contains("2 run"));
        let (r, _) = apply(&f, &o, 2);
        assert_eq!(r.unwrap_err().code, "busy");
        assert!(
            !f.home.join(".intely/1.1.0").exists() && !f.home.join(".intely/1.1.0.tmp").exists()
        );
        // an agent process of another IDE on the server counts too
        let mut child = std::process::Command::new("sh")
            .args([
                "-c",
                "sleep 20; :",
                &format!(
                    "{}/.intely/1.0.0/resources/sidecar/index.js",
                    f.home.display()
                ),
            ])
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            plan.remote_sidecars >= 1 && plan.blocked.as_deref().unwrap().contains("agent process"),
            "{plan:?}"
        );
    }

    #[test]
    fn a_downgrade_is_refused_in_plan_and_apply() {
        let f = Fake::new();
        server_with(&f, &["2.0.0"], Some("2.0.0"));
        let o = opts(f.resources("res", true), "1.5.0");
        let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
        assert_eq!(plan.verdict, Verdict::Downgrade);
        let e = update_apply(&f.ssh, &f.cfg, &o, &plan.plan_id, &|| 0, &|_| {}).unwrap_err();
        assert_eq!(e.code, "no_downgrade");
        assert_eq!(
            std::fs::read_link(f.home.join(".intely/current"))
                .unwrap()
                .to_string_lossy(),
            "2.0.0"
        );
    }

    #[test]
    fn a_plan_that_changed_since_it_was_shown_is_refused() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        let res = f.resources("res", true);
        let o = opts(res.clone(), "1.1.0");
        let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
        std::fs::write(
            res.join("sidecar/index.js"),
            "changed after the confirmation\n",
        )
        .unwrap();
        let e = update_apply(&f.ssh, &f.cfg, &o, &plan.plan_id, &|| 0, &|_| {}).unwrap_err();
        assert_eq!(e.code, "stale_plan");
        assert!(update_apply(&f.ssh, &f.cfg, &o, "not-the-id", &|| 0, &|_| {}).is_err());
        assert!(!f.home.join(".intely/1.1.0.tmp").exists());
    }

    #[test]
    fn a_server_that_was_never_set_up_is_a_setup_not_an_update() {
        let f = Fake::new();
        f.stub_node("v24.9.0");
        let o = opts(f.resources("res", true), "1.1.0");
        let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
        assert_eq!(plan.verdict, Verdict::NeedsSetup);
        assert!(plan.blocked.is_some());
    }

    #[test]
    fn a_new_sidecar_that_does_not_start_is_rolled_back() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        // a node that cannot run the new bundle: --probe prints nothing for it
        f.stub("node", "case \"$1\" in --version) echo v24.9.0; exit 0;; esac\ncase \"$1\" in */1.0.0/*|*/current/*) ;; esac\nexit 1");
        let o = opts(f.resources("res", true), "1.1.0");
        let (r, ev) = apply(&f, &o, 0);
        let e = r.unwrap_err();
        assert_eq!(e.step, UpdateStep::Switch);
        assert!(e.rolled_back, "{e:?}");
        assert_eq!(
            std::fs::read_link(f.home.join(".intely/current"))
                .unwrap()
                .to_string_lossy(),
            "1.0.0"
        );
        assert!(ev.iter().any(|e| e.state == StepState::Failed));
    }

    #[test]
    fn an_agent_that_appears_after_the_switch_sends_the_old_version_back_before_the_sdk_step() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        // the new bundle's SDK is missing, so the SDK step is reached
        let o = opts(f.resources("res", false), "1.1.0");
        let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
        // idle at the start, a run at the look right before the SDK folder is written (the 4th look: check, switch, then this one)
        let calls = std::cell::Cell::new(0u32);
        let busy = || {
            calls.set(calls.get() + 1);
            u32::from(calls.get() >= 3)
        };
        let e = update_apply(&f.ssh, &f.cfg, &o, &plan.plan_id, &busy, &|_| {}).unwrap_err();
        assert!(e.step == UpdateStep::Sdk && e.code == "busy", "{e:?}");
        assert!(e.rolled_back, "{e:?}");
        assert_eq!(
            std::fs::read_link(f.home.join(".intely/current"))
                .unwrap()
                .to_string_lossy(),
            "1.0.0"
        );
        assert!(!f.home.join("sdk-install-ran").exists());
    }

    #[test]
    fn files_that_do_not_match_the_manifest_never_reach_current() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        let res = f.resources("res", true);
        let o = opts(res.clone(), "1.1.0");
        let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
        // the server's `tar` is the system one; make the transfer corrupt the file by wrapping it: a tar that changes a byte after unpacking
        f.stub("tar", "/usr/bin/tar \"$@\"; rc=$?; for f in \"$HOME\"/.intely/*.tmp/resources/sidecar/index.js; do [ -f \"$f\" ] && echo tampered >> \"$f\"; done; exit $rc");
        let e = update_apply(&f.ssh, &f.cfg, &o, &plan.plan_id, &|| 0, &|_| {}).unwrap_err();
        assert_eq!((e.step, e.code), (UpdateStep::Verify, "verify"));
        assert!(
            !f.home.join(".intely/1.1.0").exists() && !f.home.join(".intely/1.1.0.tmp").exists()
        );
        assert_eq!(
            std::fs::read_link(f.home.join(".intely/current"))
                .unwrap()
                .to_string_lossy(),
            "1.0.0"
        );
    }

    #[test]
    fn extra_files_in_the_upload_are_refused() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        let o = opts(f.resources("res", true), "1.1.0");
        let plan = update_plan(&f.ssh, &f.cfg, &o, 0).unwrap();
        f.stub("tar", "/usr/bin/tar \"$@\"; rc=$?; for d in \"$HOME\"/.intely/*.tmp/resources/sidecar; do [ -d \"$d\" ] && echo x > \"$d/extra.js\"; done; exit $rc");
        let e = update_apply(&f.ssh, &f.cfg, &o, &plan.plan_id, &|| 0, &|_| {}).unwrap_err();
        assert_eq!(e.code, "verify");
        assert!(
            e.tail.contains("extra.js")
                || e.message.contains("verify")
                || e.tail.contains("manifest"),
            "{e:?}"
        );
        assert!(!f.home.join(".intely/1.1.0").exists());
    }

    #[test]
    fn only_a_managed_claude_is_updated_to_the_pin() {
        let f = Fake::new();
        server_with(&f, &["1.0.0"], Some("1.0.0"));
        f.stub_claude();
        let res = f.resources("res", true);
        let o = opts(res, "1.1.0");
        let (r, ev) = apply(&f, &o, 0);
        r.unwrap();
        let claude: Vec<_> = ev.iter().filter(|e| e.step == UpdateStep::Claude).collect();
        assert_eq!(claude.len(), 1);
        assert!(claude[0].state == StepState::Skipped && claude[0].message.contains("your own"));
    }
}
