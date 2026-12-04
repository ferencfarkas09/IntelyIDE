//! Uninstall: take the IDE's own folders off a server. Plan first, then confirm, then one destructive step.
//!
//! * **The plan is read-only.** It lists what exists (the IDE's folders under the server's home, with sizes, and what is in `~/.intely`),
//!   issues a one-time **nonce** and says what is never touched (your repositories, and `~/.claude` unless you tick it).
//! * **The step needs all of**: the nonce of that plan (single use, five minutes), the server's name typed exactly, a trusted UI gesture,
//!   an idle server (no run of this IDE and no agent process there), and the same things existing as when the plan was made.
//! * **Only the IDE's own folders can be named.** The paths are fixed relative names under `$HOME`, picked by [`Item`] (an enum, never a
//!   string from a caller). The script on the server checks `$HOME` itself: it must be the home the plan saw, an absolute folder of this
//!   user at least two levels deep (or `/root`), and a target that is a link is unlinked, never followed.
//! * **A hash-chained audit line** (`started` before, `ok` or `failed:<code>` after) is written on this machine; if the first one cannot be
//!   written, nothing is removed.
//!
//! Nothing here is reachable by an agent: see [`crate::manage`] and `tests/manage_guard.rs`.

use crate::audit::{event, Audit};
use crate::cfg::{validate_remote_path, ServerCfg};
use crate::quote::sh_quote;
use crate::ssh::{tail, Ssh, SshError};
use crate::stream::clean_line;
use crate::update::hex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const T_SHORT: Duration = Duration::from_secs(60);
const T_REMOVE: Duration = Duration::from_secs(300);
/// How long a nonce lives.
pub const NONCE_TTL_MS: u64 = 5 * 60 * 1000;

/// The folders an uninstall may remove. The set is closed: there is no way to name another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    /// `~/.intely`: agent files of every version, the managed Node, the pinned Claude CLI, shims, downloads.
    Intely,
    /// The installed Agent SDK: `~/.local/share/IntelyIDE` (Linux), `~/Library/Application Support/IntelyIDE` (macOS).
    Sdk,
    /// Claude Code's own folder and settings file (`~/.claude`, `~/.claude.json`): its sign-in and session history. Only when ticked.
    ClaudeState,
}

impl Item {
    pub const ALL: [Item; 3] = [Item::Intely, Item::Sdk, Item::ClaudeState];

    /// Never removed unless the person ticks it.
    pub fn optional(self) -> bool {
        matches!(self, Item::ClaudeState)
    }

    fn key(self) -> &'static str {
        match self {
            Item::Intely => "intely",
            Item::Sdk => "sdk",
            Item::ClaudeState => "claude_state",
        }
    }

    /// The relative paths under `$HOME`, fixed here. The probe script and the remove script both read them from this one table.
    fn rels(self) -> &'static [&'static str] {
        match self {
            Item::Intely => &[".intely"],
            Item::Sdk => &[
                ".local/share/IntelyIDE",
                "Library/Application Support/IntelyIDE",
            ],
            Item::ClaudeState => &[".claude", ".claude.json"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanPath {
    /// Under the server's home, for display (`~/.intely`).
    pub path: String,
    pub exists: bool,
    /// The path is a link: only the link would be removed.
    pub is_link: bool,
    pub kb: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub item: Item,
    pub optional: bool,
    pub paths: Vec<PlanPath>,
}

impl PlanItem {
    pub fn exists(&self) -> bool {
        self.paths.iter().any(|p| p.exists)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Child {
    pub name: String,
    pub kb: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallPlan {
    pub server_id: String,
    pub server_name: String,
    pub home: String,
    pub items: Vec<PlanItem>,
    /// What is inside `~/.intely` (the first 40 entries).
    pub children: Vec<Child>,
    pub running: u32,
    pub remote_sidecars: u32,
    /// One use, [`NONCE_TTL_MS`].
    pub nonce: String,
    pub expires_ms: u64,
    /// `None` = it can be confirmed now.
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallError {
    /// `busy`, `nonce`, `name`, `gesture`, `changed`, `nothing`, `home`, `audit`, `remove`, `ssh`.
    pub code: &'static str,
    pub message: String,
    pub tail: String,
}

impl std::fmt::Display for UninstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for UninstallError {}

fn fail(code: &'static str, message: impl Into<String>, t: &str) -> UninstallError {
    UninstallError {
        code,
        message: message.into(),
        tail: tail(t),
    }
}

fn ssh_fail(e: SshError) -> UninstallError {
    fail("ssh", e.to_string(), &e.detail)
}

/// What the person sends with the confirmation.
#[derive(Debug, Clone)]
pub struct UninstallRequest {
    pub nonce: String,
    /// The server's name as typed.
    pub typed_name: String,
    /// Also remove Claude Code's own folder (`~/.claude`, `~/.claude.json`).
    pub include_claude_state: bool,
    /// The click came from a real user gesture (`event.isTrusted` in the UI).
    pub trusted_gesture: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallOutcome {
    pub removed: Vec<String>,
    pub absent: Vec<String>,
}

struct Issued {
    server_id: String,
    digest: String,
    expires_ms: u64,
}

/// The nonces that were handed out and not used yet. In memory only: a restart forgets them, which only means looking at the plan again.
#[derive(Default)]
pub struct Pending {
    map: Mutex<HashMap<String, Issued>>,
}

fn random_hex(extra: &str) -> String {
    let mut buf = [0u8; 16];
    let got = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut buf))
        .is_ok();
    let mut h = Sha256::new();
    h.update(buf);
    if !got {
        // no urandom (Windows): the clock, the process and the address of a local are enough for a one-time confirmation that is also bound to a plan
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        h.update(t.to_le_bytes());
        h.update(std::process::id().to_le_bytes());
        h.update((&buf as *const _ as usize).to_le_bytes());
    }
    h.update(extra.as_bytes());
    hex(&h.finalize())[..32].to_string()
}

impl Pending {
    pub fn new() -> Self {
        Self::default()
    }

    fn issue(&self, server_id: &str, digest: &str, now_ms: u64) -> (String, u64) {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, i| i.expires_ms > now_ms);
        // one open plan per server: a new plan replaces the old nonce
        m.retain(|_, i| i.server_id != server_id);
        let nonce = random_hex(server_id);
        let expires = now_ms + NONCE_TTL_MS;
        m.insert(
            nonce.clone(),
            Issued {
                server_id: server_id.to_string(),
                digest: digest.to_string(),
                expires_ms: expires,
            },
        );
        (nonce, expires)
    }

    /// Takes the nonce out (single use) when it was issued for this server and has not expired.
    fn take(&self, nonce: &str, server_id: &str, now_ms: u64) -> Option<String> {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let i = m.remove(nonce)?;
        (i.server_id == server_id && i.expires_ms > now_ms).then_some(i.digest)
    }
}

// ---- the read-only look ---------------------------------------------------------------------------------------------------------------------

fn look_script() -> String {
    let mut s = String::from(
        r#"LC_ALL=C; export LC_ALL
kv() { printf '%s=%s\n' "$1" "$(printf %s "$2" | head -n 1 | head -c 300 | tr -d '\r')"; }
kv home "$HOME"
kv sidecars "$(ps -eo args= 2>/dev/null | grep -F "$HOME/.intely/" | grep -F 'sidecar/index.js' | grep -vc 'grep -F')"
look() { p="$HOME/$2"
  if [ -L "$p" ]; then printf 'path=%s|yes|link|0\n' "$1";
  elif [ -e "$p" ]; then printf 'path=%s|yes|real|%s\n' "$1" "$(du -sk "$p" 2>/dev/null | cut -f1)";
  else printf 'path=%s|no|none|0\n' "$1"; fi; }
"#,
    );
    for it in Item::ALL {
        for rel in it.rels() {
            s.push_str(&format!(
                "look {} {}\n",
                sh_quote(&format!("{}:{}", it.key(), rel)),
                sh_quote(rel)
            ));
        }
    }
    s.push_str(
        r#"if [ -d "$HOME/.intely" ] && [ ! -L "$HOME/.intely" ]; then
  n=0
  for e in "$HOME"/.intely/* "$HOME"/.intely/.[!.]*; do
    [ -e "$e" ] || continue
    n=$((n+1)); [ "$n" -le 40 ] || break
    printf 'child=%s|%s\n' "${e##*/}" "$(du -sk "$e" 2>/dev/null | cut -f1)"
  done
fi
exit 0
"#,
    );
    s
}

#[derive(Debug, Default)]
struct Look {
    home: Option<String>,
    sidecars: u32,
    /// `(item key, rel path)` -> look
    paths: Vec<(String, String, PlanPath)>,
    children: Vec<Child>,
}

fn kb(v: &str) -> Option<u64> {
    let v = v.trim();
    (!v.is_empty() && v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit()))
        .then(|| v.parse().ok())
        .flatten()
}

fn parse_look(text: &str) -> Look {
    let mut l = Look::default();
    for line in text.lines().take(200) {
        let line = line.trim_end_matches('\r');
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k {
            "home" if l.home.is_none() => {
                l.home = Some(v.trim().to_string())
                    .filter(|h| h.starts_with('/') && validate_remote_path("home", h).is_ok())
            }
            "sidecars" => l.sidecars = v.trim().parse().ok().filter(|n| *n < 100_000).unwrap_or(0),
            "path" => {
                let f: Vec<&str> = v.split('|').collect();
                let (Some(id), Some(exists), Some(kind), Some(size)) =
                    (f.first(), f.get(1), f.get(2), f.get(3))
                else {
                    continue;
                };
                let Some((key, rel)) = id.split_once(':') else {
                    continue;
                };
                // only the closed table counts: whatever else a server prints is ignored
                let Some(it) = Item::ALL
                    .iter()
                    .find(|i| i.key() == key && i.rels().contains(&rel))
                else {
                    continue;
                };
                if l.paths
                    .iter()
                    .any(|(k2, r2, _)| k2 == it.key() && r2 == rel)
                {
                    continue;
                }
                l.paths.push((
                    key.to_string(),
                    rel.to_string(),
                    PlanPath {
                        path: format!("~/{rel}"),
                        exists: *exists == "yes",
                        is_link: *kind == "link",
                        kb: kb(size),
                    },
                ));
            }
            "child" if l.children.len() < 40 => {
                if let Some((name, size)) = v.split_once('|') {
                    let name = clean_line(name.as_bytes(), 80);
                    if !name.is_empty() {
                        l.children.push(Child { name, kb: kb(size) });
                    }
                }
            }
            _ => {}
        }
    }
    l
}

fn items_of(l: &Look) -> Vec<PlanItem> {
    Item::ALL
        .iter()
        .map(|it| PlanItem {
            item: *it,
            optional: it.optional(),
            paths: it
                .rels()
                .iter()
                .filter_map(|r| {
                    l.paths
                        .iter()
                        .find(|(k, rel, _)| k == it.key() && rel == r)
                        .map(|(_, _, p)| p.clone())
                })
                .collect(),
        })
        .collect()
}

/// What the confirmation is bound to: the server, its home, and which of the folders exist (not their sizes: logs grow).
fn digest(server_id: &str, home: &str, items: &[PlanItem]) -> String {
    let mut h = Sha256::new();
    for part in [server_id, home] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    for it in items {
        for p in &it.paths {
            let s = format!("{}|{}|{}", p.path, p.exists, p.is_link);
            h.update((s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        }
    }
    hex(&h.finalize())
}

/// Read-only. `running` = runs of this IDE that use the server now.
pub fn uninstall_plan(
    ssh: &Ssh,
    cfg: &ServerCfg,
    running: u32,
    pending: &Pending,
    now_ms: u64,
) -> Result<UninstallPlan, UninstallError> {
    let out = ssh.exec(cfg, &look_script(), T_SHORT).map_err(ssh_fail)?;
    let look = parse_look(&out.stdout_text());
    let home = look.home.clone().ok_or_else(|| {
        fail(
            "home",
            "the server did not report a usable home folder",
            &out.stdout_text(),
        )
    })?;
    if !home_ok(&home) {
        return Err(fail(
            "home",
            "the server's home folder is not one an uninstall works under",
            &home,
        ));
    }
    let items = items_of(&look);
    let blocked = if running > 0 {
        Some(format!(
            "{running} run(s) of this IDE use the server; stop them first"
        ))
    } else if look.sidecars > 0 {
        Some(format!(
            "{} agent process(es) run on the server; end them first",
            look.sidecars
        ))
    } else if !items.iter().any(|i| !i.optional && i.exists()) {
        Some("nothing of the IDE is on the server".into())
    } else {
        None
    };
    let (nonce, expires_ms) = pending.issue(&cfg.id, &digest(&cfg.id, &home, &items), now_ms);
    Ok(UninstallPlan {
        server_id: cfg.id.clone(),
        server_name: cfg.name.clone(),
        home,
        items,
        children: look.children,
        running,
        remote_sidecars: look.sidecars,
        nonce,
        expires_ms,
        blocked,
    })
}

/// An absolute home of at least two levels (`/home/me`, `/Users/me`), or `/root`; no `..`, no control characters.
pub fn home_ok(h: &str) -> bool {
    if validate_remote_path("home", h).is_err() || !h.starts_with('/') || h.contains("//") {
        return false;
    }
    let parts: Vec<&str> = h
        .trim_end_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
    (parts.len() >= 2 || h.trim_end_matches('/') == "/root")
        && !matches!(
            parts.first().copied(),
            Some("proc" | "sys" | "dev" | "etc" | "bin" | "sbin" | "usr" | "lib" | "boot")
        )
}

// ---- the destructive step ------------------------------------------------------------------------------------------------------------------

fn remove_script(home: &str, items: &[Item]) -> String {
    let mut s = format!(
        r#"set -u
H={}
[ "$HOME" = "$H" ] || {{ echo "the home folder is not the one of the plan" >&2; exit 51; }}
case "$H" in /?*/?*|/root) ;; *) echo "the home folder is too shallow" >&2; exit 52;; esac
[ -d "$H" ] && [ -O "$H" ] || {{ echo "the home folder is not a folder of this user" >&2; exit 53; }}
case "$H" in *..*|*//*) echo "the home folder is not clean" >&2; exit 54;; esac
rc=0
rm_one() {{
  rel="$1"; p="$H/$rel"
  if [ -L "$p" ]; then rm -f -- "$p" && echo "removed|$rel" || rc=1
  elif [ -e "$p" ]; then rm -rf -- "$p" && echo "removed|$rel" || {{ echo "failed|$rel" ; rc=1; }}
  else echo "absent|$rel"; fi
}}
"#,
        sh_quote(home)
    );
    for it in items {
        for rel in it.rels() {
            s.push_str(&format!("rm_one {}\n", sh_quote(rel)));
        }
    }
    s.push_str("exit $rc\n");
    s
}

fn slug_of(items: &[Item]) -> String {
    format!(
        "items-{}",
        items
            .iter()
            .map(|i| i.key().replace('_', "-"))
            .collect::<Vec<_>>()
            .join(",")
    )
}

/// Removes the folders of the confirmed plan. `busy` counts the runs of this IDE on the server.
pub fn uninstall_run(
    ssh: &Ssh,
    cfg: &ServerCfg,
    pending: &Pending,
    audit: &Audit,
    req: &UninstallRequest,
    busy: &dyn Fn() -> u32,
    now_ms: u64,
) -> Result<UninstallOutcome, UninstallError> {
    if !req.trusted_gesture {
        return Err(fail(
            "gesture",
            "an uninstall is only done by a click of yours in the app",
            "",
        ));
    }
    if req.typed_name.trim() != cfg.name {
        return Err(fail("name", "the typed name is not the server's name", ""));
    }
    // single use, and bound to this server: a wrong guess or a stale nonce is gone after the try
    let Some(bound) = pending.take(&req.nonce, &cfg.id, now_ms) else {
        return Err(fail(
            "nonce",
            "the confirmation expired or was not issued for this server; look at the plan again",
            "",
        ));
    };
    let n = busy();
    if n > 0 {
        return Err(fail(
            "busy",
            format!("{n} run(s) of this IDE use the server; stop them first"),
            "",
        ));
    }
    // the world as it is now, against what the person saw
    let out = ssh.exec(cfg, &look_script(), T_SHORT).map_err(ssh_fail)?;
    let look = parse_look(&out.stdout_text());
    let Some(home) = look.home.clone().filter(|h| home_ok(h)) else {
        return Err(fail(
            "home",
            "the server did not report a usable home folder",
            "",
        ));
    };
    if look.sidecars > 0 {
        return Err(fail(
            "busy",
            format!(
                "{} agent process(es) run on the server; end them first",
                look.sidecars
            ),
            "",
        ));
    }
    let items = items_of(&look);
    if digest(&cfg.id, &home, &items) != bound {
        return Err(fail(
            "changed",
            "what is on the server changed since the plan was shown; look at the plan again",
            "",
        ));
    }
    let mut chosen: Vec<Item> = items
        .iter()
        .filter(|i| i.exists() && (!i.optional || req.include_claude_state))
        .map(|i| i.item)
        .collect();
    chosen.sort();
    if chosen.is_empty() {
        return Err(fail("nothing", "there is nothing to remove", ""));
    }
    let detail = slug_of(&chosen);
    // the record comes first: no record, no removal
    audit
        .append(now_ms, event::UNINSTALL, &cfg.id, &detail, "started")
        .map_err(|e| fail("audit", e.to_string(), ""))?;
    let result = ssh.exec(cfg, &remove_script(&home, &chosen), T_REMOVE);
    let finish = |outcome: &str| {
        let _ = audit.append(now_ms, event::UNINSTALL, &cfg.id, &detail, outcome);
    };
    let out = match result {
        Ok(o) => o,
        Err(e) => {
            finish("failed:ssh");
            return Err(ssh_fail(e));
        }
    };
    let text = out.stdout_text();
    let (mut removed, mut absent) = (Vec::new(), Vec::new());
    for l in text.lines().take(50) {
        match l.split_once('|') {
            Some(("removed", r)) => removed.push(format!("~/{r}")),
            Some(("absent", r)) => absent.push(format!("~/{r}")),
            _ => {}
        }
    }
    if !out.success() {
        finish(&format!("failed:exit-{}", out.code.clamp(0, 255)));
        return Err(fail(
            "remove",
            format!("the server could not remove everything (exit {})", out.code),
            &format!("{}\n{text}", out.stderr),
        ));
    }
    finish("ok");
    Ok(UninstallOutcome { removed, absent })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::testkit::*;

    fn lay_out(f: &Fake) {
        let h = &f.home;
        for d in [
            ".intely/1.0.0/resources/sidecar",
            ".intely/shims",
            ".local/share/IntelyIDE/sdk",
            ".claude/projects",
            "work/orders-api/.git",
            ".ssh",
        ] {
            std::fs::create_dir_all(h.join(d)).unwrap();
        }
        std::fs::write(h.join(".intely/1.0.0/resources/sidecar/index.js"), "x").unwrap();
        std::fs::write(h.join(".local/share/IntelyIDE/sdk/a"), "x".repeat(2048)).unwrap();
        std::fs::write(h.join(".claude.json"), "{}").unwrap();
        std::fs::write(h.join(".claude/projects/s.jsonl"), "log").unwrap();
        std::fs::write(h.join("work/orders-api/README"), "keep").unwrap();
        std::fs::write(h.join(".ssh/authorized_keys"), "keep").unwrap();
    }

    struct Rig {
        pending: Pending,
        audit_dir: tempfile::TempDir,
    }
    impl Rig {
        fn new() -> Self {
            Self {
                pending: Pending::new(),
                audit_dir: tempfile::tempdir().unwrap(),
            }
        }
        fn audit(&self) -> Audit {
            Audit::new(self.audit_dir.path())
        }
    }

    fn req(plan: &UninstallPlan, name: &str, claude: bool) -> UninstallRequest {
        UninstallRequest {
            nonce: plan.nonce.clone(),
            typed_name: name.into(),
            include_claude_state: claude,
            trusted_gesture: true,
        }
    }

    #[test]
    fn the_plan_reads_only_and_lists_what_exists_with_sizes() {
        let f = Fake::new();
        lay_out(&f);
        let r = Rig::new();
        let p = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 1_000).unwrap();
        assert_eq!(p.home, f.home.to_string_lossy());
        let by = |i: Item| p.items.iter().find(|x| x.item == i).unwrap();
        assert!(
            by(Item::Intely).exists() && by(Item::Sdk).exists() && by(Item::ClaudeState).exists()
        );
        assert!(by(Item::ClaudeState).optional && !by(Item::Intely).optional);
        assert!(by(Item::Sdk)
            .paths
            .iter()
            .any(|x| x.exists && x.kb.unwrap_or(0) >= 2));
        assert!(
            p.children.iter().any(|c| c.name == "shims")
                && p.children.iter().any(|c| c.name == "1.0.0")
        );
        assert_eq!(p.nonce.len(), 32);
        assert_eq!(p.expires_ms, 1_000 + NONCE_TTL_MS);
        assert!(p.blocked.is_none());
        // nothing was removed, and nothing was written to the audit log
        assert!(f.home.join(".intely").exists() && f.home.join(".claude").exists());
        assert!(r.audit().read().is_empty());
    }

    #[test]
    fn the_destructive_step_needs_nonce_name_gesture_and_an_idle_server() {
        let f = Fake::new();
        lay_out(&f);
        let r = Rig::new();
        let audit = r.audit();
        let plan = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 0).unwrap();
        let run = |q: &UninstallRequest, busy: u32, now: u64| {
            uninstall_run(&f.ssh, &f.cfg, &r.pending, &audit, q, &|| busy, now)
        };
        // no gesture, wrong name, wrong or foreign nonce
        let mut q = req(&plan, "Big", false);
        q.trusted_gesture = false;
        assert_eq!(run(&q, 0, 1).unwrap_err().code, "gesture");
        assert_eq!(
            run(&req(&plan, "big", false), 0, 1).unwrap_err().code,
            "name"
        );
        assert_eq!(run(&req(&plan, "", false), 0, 1).unwrap_err().code, "name");
        let mut q = req(&plan, "Big", false);
        q.nonce = "0".repeat(32);
        assert_eq!(run(&q, 0, 1).unwrap_err().code, "nonce");
        // a busy server: refused, and the nonce is spent (look again)
        assert_eq!(
            run(&req(&plan, "Big", false), 1, 1).unwrap_err().code,
            "busy"
        );
        assert_eq!(
            run(&req(&plan, "Big", false), 0, 1).unwrap_err().code,
            "nonce"
        );
        // an expired nonce
        let plan = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 10).unwrap();
        assert_eq!(
            run(&req(&plan, "Big", false), 0, 10 + NONCE_TTL_MS + 1)
                .unwrap_err()
                .code,
            "nonce"
        );
        // nothing was removed and nothing audited so far
        assert!(f.home.join(".intely").exists() && f.home.join(".local/share/IntelyIDE").exists());
        assert!(audit.read().is_empty());
    }

    #[test]
    fn it_removes_only_the_ides_folders_and_never_claude_unless_ticked() {
        let f = Fake::new();
        lay_out(&f);
        let r = Rig::new();
        let audit = r.audit();
        let plan = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 0).unwrap();
        let out = uninstall_run(
            &f.ssh,
            &f.cfg,
            &r.pending,
            &audit,
            &req(&plan, "Big", false),
            &|| 0,
            5,
        )
        .unwrap();
        assert!(
            out.removed.contains(&"~/.intely".to_string())
                && out
                    .removed
                    .contains(&"~/.local/share/IntelyIDE".to_string())
        );
        assert!(
            !f.home.join(".intely").exists() && !f.home.join(".local/share/IntelyIDE").exists()
        );
        // everything else stays: Claude's own folder and file, the repositories, ssh
        for keep in [
            ".claude/projects/s.jsonl",
            ".claude.json",
            "work/orders-api/README",
            ".ssh/authorized_keys",
        ] {
            assert!(f.home.join(keep).exists(), "{keep}");
        }
        // two audit lines, chained, no server paths in them
        let e = audit.read();
        assert_eq!(
            e.iter().map(|x| x.outcome.as_str()).collect::<Vec<_>>(),
            ["started", "ok"]
        );
        assert_eq!(e[0].detail, "items-intely,sdk");
        assert_eq!(audit.verify(), Ok(2));
        // a second time there is nothing to remove
        let plan = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 6).unwrap();
        assert!(plan.blocked.as_deref().unwrap().contains("nothing"));
        // ticked: Claude's folders go too
        let out = uninstall_run(
            &f.ssh,
            &f.cfg,
            &r.pending,
            &audit,
            &req(&plan, "Big", true),
            &|| 0,
            7,
        )
        .unwrap();
        assert!(
            out.removed.contains(&"~/.claude".to_string())
                && out.removed.contains(&"~/.claude.json".to_string())
        );
        assert!(!f.home.join(".claude").exists() && f.home.join("work/orders-api/README").exists());
    }

    #[test]
    fn a_link_is_unlinked_not_followed() {
        let f = Fake::new();
        lay_out(&f);
        // ~/.intely is a link to a folder with precious files: only the link goes
        let precious = f.dir.path().join("precious");
        std::fs::create_dir_all(&precious).unwrap();
        std::fs::write(precious.join("keep"), "x").unwrap();
        std::fs::remove_dir_all(f.home.join(".intely")).unwrap();
        std::os::unix::fs::symlink(&precious, f.home.join(".intely")).unwrap();
        let r = Rig::new();
        let plan = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 0).unwrap();
        assert!(plan.items[0].paths[0].is_link && plan.children.is_empty());
        uninstall_run(
            &f.ssh,
            &f.cfg,
            &r.pending,
            &r.audit(),
            &req(&plan, "Big", false),
            &|| 0,
            1,
        )
        .unwrap();
        assert!(!f.home.join(".intely").exists() && precious.join("keep").exists());
    }

    #[test]
    fn what_changed_since_the_plan_is_refused() {
        let f = Fake::new();
        lay_out(&f);
        let r = Rig::new();
        let plan = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 0).unwrap();
        std::fs::remove_dir_all(f.home.join(".local/share/IntelyIDE")).unwrap();
        let e = uninstall_run(
            &f.ssh,
            &f.cfg,
            &r.pending,
            &r.audit(),
            &req(&plan, "Big", false),
            &|| 0,
            1,
        )
        .unwrap_err();
        assert_eq!(e.code, "changed");
        assert!(f.home.join(".intely").exists());
        assert!(r.audit().read().is_empty());
    }

    #[test]
    fn no_audit_line_no_removal() {
        let f = Fake::new();
        lay_out(&f);
        let r = Rig::new();
        let plan = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 0).unwrap();
        // a log that is damaged cannot be continued
        let audit = r.audit();
        std::fs::write(audit.path(), "garbage\n").unwrap();
        let e = uninstall_run(
            &f.ssh,
            &f.cfg,
            &r.pending,
            &audit,
            &req(&plan, "Big", false),
            &|| 0,
            1,
        )
        .unwrap_err();
        assert_eq!(e.code, "audit");
        assert!(f.home.join(".intely").exists());
    }

    #[test]
    fn a_running_agent_process_blocks_plan_and_step() {
        let f = Fake::new();
        lay_out(&f);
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
        let r = Rig::new();
        let plan = uninstall_plan(&f.ssh, &f.cfg, 0, &r.pending, 0).unwrap();
        let e = uninstall_run(
            &f.ssh,
            &f.cfg,
            &r.pending,
            &r.audit(),
            &req(&plan, "Big", false),
            &|| 0,
            1,
        )
        .unwrap_err();
        let _ = child.kill();
        let _ = child.wait();
        assert!(plan.blocked.is_some());
        assert_eq!(e.code, "busy");
        assert!(f.home.join(".intely").exists());
    }

    #[test]
    fn the_remove_script_refuses_a_wrong_or_shallow_home_and_only_names_the_closed_table() {
        let s = remove_script("/home/me", &[Item::Intely, Item::Sdk]);
        assert!(!s.contains("sudo"));
        assert!(s.contains("[ \"$HOME\" = \"$H\" ]") && s.contains("[ -O \"$H\" ]"));
        for rel in [
            ".intely",
            ".local/share/IntelyIDE",
            "Library/Application Support/IntelyIDE",
        ] {
            assert!(s.contains(&format!("rm_one {}\n", sh_quote(rel))), "{rel}");
        }
        assert!(!s.contains(".claude") && !s.contains("work"));
        // the script itself refuses: run it with a HOME that differs, and with `/` and a shallow home
        let f = Fake::new();
        lay_out(&f);
        for (home, why) in [
            ("/home/someone-else", "not the one of the plan"),
            ("/", "too shallow"),
            ("/tmp", "too shallow"),
        ] {
            let out = f
                .ssh
                .exec(&f.cfg, &remove_script(home, &[Item::Intely]), T_SHORT)
                .unwrap();
            assert!(!out.success(), "{home}");
            assert!(
                out.stderr.contains(why) || out.stderr.contains("not the one"),
                "{home}: {}",
                out.stderr
            );
            assert!(f.home.join(".intely").exists());
        }
        for h in [
            "/",
            "/home",
            "",
            "/etc/x",
            "/proc/1",
            "/home/../etc",
            "//x/y",
            "relative",
            "/usr/lib/x",
        ] {
            assert!(!home_ok(h), "{h:?}");
        }
        for h in ["/home/me", "/Users/me", "/root", "/srv/users/me"] {
            assert!(home_ok(h), "{h:?}");
        }
    }

    #[test]
    fn a_server_that_prints_other_paths_cannot_widen_the_plan() {
        let l = parse_look("home=/home/me\npath=intely:.intely|yes|real|10\npath=intely:work|yes|real|5\npath=evil:/etc|yes|real|1\npath=sdk:.ssh|yes|real|1\nchild=a\x1b[2J|9\nsidecars=x\n");
        assert_eq!(l.paths.len(), 1);
        assert_eq!(l.sidecars, 0);
        assert_eq!(l.children[0].name, "a[2J");
        assert!(parse_look("home=relative\n").home.is_none());
        assert!(parse_look("home=/a/../b\n").home.is_none());
    }

    #[test]
    fn nonces_are_single_use_per_server_and_expire() {
        let p = Pending::new();
        let (n, exp) = p.issue("a", "d1", 100);
        assert_eq!(
            p.take(&n, "b", 101),
            None,
            "another server's nonce does not work, and is spent"
        );
        let (n, _) = p.issue("a", "d1", 100);
        assert_eq!(p.take(&n, "a", exp), None, "expired");
        let (n, _) = p.issue("a", "d1", 100);
        assert_eq!(p.take(&n, "a", 101).as_deref(), Some("d1"));
        assert_eq!(p.take(&n, "a", 101), None, "used once");
        let (n1, _) = p.issue("a", "d1", 100);
        let (n2, _) = p.issue("a", "d1", 100);
        assert_ne!(n1, n2);
        assert_eq!(
            p.take(&n1, "a", 101),
            None,
            "a new plan replaces the old nonce"
        );
    }
}
