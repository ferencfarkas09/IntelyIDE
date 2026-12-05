//! Server configuration and its strict validation.
//!
//! The destination is the dangerous field: it becomes an argument of `ssh`, so a value like `-oProxyCommand=...` would
//! run a local command. It is limited to a small character set, must not start with `-`, and `Ssh::command` also puts it
//! after `--`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A configured server, as stored in the settings and sent to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCfg {
    /// Stable id, `[a-z0-9][a-z0-9-]{0,31}`.
    pub id: String,
    /// Display name, 1..60 chars.
    pub name: String,
    /// `host`, `user@host` or an alias from `~/.ssh/config`.
    pub destination: String,
    /// ssh port; `None` leaves it to `~/.ssh/config`.
    #[serde(default)]
    pub port: Option<u16>,
    /// Directory on the server that holds the repositories (`/abs` or `~/rel`).
    #[serde(default = "default_root")]
    pub root: String,
    /// How many agents may run at the same time on this server.
    #[serde(default = "default_max_agents")]
    pub max_agents: u32,
    /// Disabled servers stay in the list but are never used.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Where a repository lives on this server when it is not `<root>/<its folder name>`: the key is [`crate::paths::repo_key`]
    /// (the normalized origin, or the folder name of a repository without one), the value an absolute or `~/` path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repo_paths: BTreeMap<String, String>,
    /// How ssh signs in. `key` (the default) is the person's own key or agent, `password` a password saved in the OS vault (see [`AuthMode`]).
    #[serde(default, skip_serializing_if = "AuthMode::is_key")]
    pub auth: AuthMode,
    /// Absolute path of the private key file given to ssh with `-i` (and `IdentitiesOnly=yes`). A generated key lives in the IDE's state folder.
    /// `None` leaves the choice to `~/.ssh/config` and the agent. Only a path: never the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    /// Reserved: the most background jobs on this server (1..=64). Not used yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_jobs: Option<u32>,
    /// Reserved: seconds between background health checks (30..=3600); `None` = no polling. Never polled while the server needs a sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_poll: Option<u32>,
    /// Reserved: run the agent in a sandbox on the server. Not used yet.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sandbox: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// How ssh signs in to a server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    /// The person's own key or agent (`BatchMode=yes`: ssh never asks for anything).
    #[default]
    Key,
    /// A password saved in the OS vault under `servers/<id>/password`, handed to ssh through askpass. Less safe; Unix only.
    Password,
}

impl AuthMode {
    pub fn is_key(&self) -> bool {
        *self == Self::Key
    }
}

impl Default for ServerCfg {
    /// An entry that is not valid until `id`, `name` and `destination` are filled in; for struct updates (`..Default::default()`) and tests.
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            destination: String::new(),
            port: None,
            root: default_root(),
            max_agents: default_max_agents(),
            enabled: default_enabled(),
            repo_paths: BTreeMap::new(),
            auth: AuthMode::Key,
            identity_file: None,
            max_jobs: None,
            health_poll: None,
            sandbox: false,
        }
    }
}

fn default_root() -> String {
    "~/work".into()
}
fn default_max_agents() -> u32 {
    4
}
fn default_enabled() -> bool {
    true
}

/// A rejected config value: which field and why. The text is safe to show in the UI.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[error("{field}: {reason}")]
pub struct CfgError {
    /// Field name as the UI knows it.
    pub field: &'static str,
    /// Plain-English reason.
    pub reason: &'static str,
}

fn err(field: &'static str, reason: &'static str) -> CfgError {
    CfgError { field, reason }
}

impl ServerCfg {
    /// Checks every field. Nothing from an unvalidated config may reach `ssh` or a remote script.
    pub fn validate(&self) -> Result<(), CfgError> {
        validate_id(&self.id)?;
        validate_name(&self.name)?;
        validate_destination(&self.destination)?;
        if self.port == Some(0) {
            return Err(err("port", "must be 1..65535"));
        }
        validate_remote_path("root", &self.root)?;
        if !(1..=64).contains(&self.max_agents) {
            return Err(err("maxAgents", "must be 1..64"));
        }
        if self.repo_paths.len() > 500 {
            return Err(err("repoPaths", "at most 500 repositories"));
        }
        for (k, v) in &self.repo_paths {
            validate_repo_key(k)?;
            validate_repo_path(v)?;
        }
        if let Some(f) = &self.identity_file {
            validate_identity_file(f)?;
        }
        if self.auth == AuthMode::Password {
            // the prompt ssh prints (`user@host's password: `) is what the askpass helper compares, so it must be known: a user, a plain host
            // name and the port the key of the host was saved under
            let plain = self.destination.split_once('@').is_some_and(|(u, h)| !u.is_empty() && intely_ssh_trust::host_ok(h));
            if !plain {
                return Err(err("destination", "a password login needs user@host with a plain host name"));
            }
            if self.port.is_none() {
                return Err(err("port", "a password login needs the port written out"));
            }
        }
        if self.max_jobs.is_some_and(|n| !(1..=64).contains(&n)) {
            return Err(err("maxJobs", "must be 1..64"));
        }
        if self.health_poll.is_some_and(|n| !(30..=3600).contains(&n)) {
            return Err(err("healthPoll", "must be 30..3600 seconds"));
        }
        Ok(())
    }
}

/// `[a-z0-9][a-z0-9-]{0,31}`.
pub fn validate_id(id: &str) -> Result<(), CfgError> {
    let b = id.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
    if ok {
        Ok(())
    } else {
        Err(err("id", "use 1..32 chars of a-z, 0-9 and -, starting with a letter or digit"))
    }
}

/// 1..60 chars, no control characters, not blank.
pub fn validate_name(name: &str) -> Result<(), CfgError> {
    let n = name.chars().count();
    if n == 0 || n > 60 || name.trim().is_empty() {
        return Err(err("name", "must be 1..60 characters"));
    }
    if name.chars().any(char::is_control) {
        return Err(err("name", "must not contain control characters"));
    }
    Ok(())
}

/// `host`, `user@host` or an ssh_config alias: a small ASCII set, never a leading `-`, no whitespace.
pub fn validate_destination(d: &str) -> Result<(), CfgError> {
    if d.is_empty() || d.len() > 255 {
        return Err(err("destination", "must be 1..255 characters"));
    }
    if d.starts_with('-') {
        return Err(err("destination", "must not start with '-'"));
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._@:[]%-".contains(c);
    if !d.chars().all(allowed) {
        return Err(err("destination", "only letters, digits and . _ @ : [ ] % - are allowed"));
    }
    if d.matches('@').count() > 1 || d.starts_with('@') || d.ends_with('@') {
        return Err(err("destination", "expected host or user@host"));
    }
    // the user and the host are judged on their own: `user@-host` has a leading `-` that the whole does not show
    for part in d.split('@') {
        if part.starts_with('-') {
            return Err(err(
                "destination",
                "the user and the host must not start with '-'",
            ));
        }
        if part.contains("..") {
            return Err(err("destination", "must not contain '..'"));
        }
    }
    Ok(())
}

/// An absolute (`/x`) or home-relative (`~`, `~/x`) path on the server: no control chars, no `..` component, max 1024.
pub fn validate_remote_path(field: &'static str, p: &str) -> Result<(), CfgError> {
    if p.is_empty() || p.len() > 1024 {
        return Err(err(field, "must be 1..1024 characters"));
    }
    if !(p.starts_with('/') || p.starts_with("~/") || p == "~") {
        return Err(err(field, "must start with / or ~/"));
    }
    if p.chars().any(char::is_control) {
        return Err(err(field, "must not contain control characters"));
    }
    if p.split('/').any(|c| c == "..") {
        return Err(err(field, "must not contain '..'"));
    }
    Ok(())
}

/// The private key file of an entry: an absolute local path (`/x` or `C:\x`), at most 1024 characters, no control character, no `..` component, no
/// leading `-` and no quote. It is only ever given to ssh as the value of `-i` (never through a shell).
pub fn validate_identity_file(p: &str) -> Result<(), CfgError> {
    if p.is_empty() || p.len() > 1024 {
        return Err(err("identityFile", "must be 1..1024 characters"));
    }
    if p.starts_with('-') {
        return Err(err("identityFile", "must not start with '-'"));
    }
    let b = p.as_bytes();
    let abs = p.starts_with('/') || (b.len() >= 4 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'));
    if !abs {
        return Err(err("identityFile", "must be an absolute path"));
    }
    if p.chars().any(char::is_control) {
        return Err(err("identityFile", "must not contain control characters"));
    }
    if p.contains(['"', '\'']) {
        return Err(err("identityFile", "must not contain quotes"));
    }
    // (the path is only ever an argument of ssh, but it is also what a person may paste into a terminal: nothing a shell expands or chains)
    if p.contains(['$', '`', ';', '&', '|', '<', '>']) {
        return Err(err("identityFile", "must not contain $ ` ; & | < >"));
    }
    if p.split(['/', '\\']).any(|c| c == "..") {
        return Err(err("identityFile", "must not contain '..'"));
    }
    Ok(())
}

/// A key of `repoPaths`: 1..300 characters, no control characters.
pub fn validate_repo_key(k: &str) -> Result<(), CfgError> {
    if k.is_empty() || k.chars().count() > 300 || k.chars().any(char::is_control) {
        return Err(err("repoPaths", "a repository key must be 1..300 characters without control characters"));
    }
    Ok(())
}

/// Folders that are never a repository folder: system roots, and the places where the home folder keeps keys, settings and the IDE's own files.
const SYSTEM_ROOTS: [&str; 8] = ["/etc", "/root", "/proc", "/sys", "/dev", "/boot", "/bin", "/sbin"];
/// Relative to the home folder; a folder at or inside one of these is never a repository folder (an uninstall removes the IDE's own ones, Claude Code's
/// folder can be removed on request, and none of them may hold a repository).
const HOME_PRIVATE: [&str; 7] = [".ssh", ".config", ".local", ".intely", ".claude", ".claude.json", "Library/Application Support/IntelyIDE"];

fn home_private(rel: &str) -> bool {
    HOME_PRIVATE.iter().any(|p| within(rel, p))
}

fn within(p: &str, root: &str) -> bool {
    p == root || p.strip_prefix(root).is_some_and(|r| r.starts_with('/'))
}

/// A path with `.` components removed, `//` collapsed and no trailing `/` (`~` and `~/x` stay, `/` stays). Only text is looked at; links
/// are not followed. `..` and control characters are refused by the callers.
pub fn canonical_path(p: &str) -> String {
    let (head, rest) = if p == "~" || p.starts_with("~/") { ("~", &p[1..]) } else { ("", p) };
    let parts: Vec<&str> = rest.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    let abs = rest.starts_with('/');
    match (head, parts.is_empty()) {
        ("~", true) => "~".to_string(),
        ("~", false) => format!("~/{}", parts.join("/")),
        (_, true) => if abs { "/".to_string() } else { String::new() },
        _ => format!("{}{}", if abs { "/" } else { "" }, parts.join("/")),
    }
}

/// The reason a canonical folder of the server may not be a repository folder: the home folder, `/`, a top-level folder (`/srv`, `/opt`,
/// `/usr`, ...), a system root, or a private place of the home folder. `home` is the server's home when it is known (a physical path).
pub fn forbidden_repo_dir(canonical: &str, home: Option<&str>) -> Option<&'static str> {
    let home = home.map(|h| canonical_path(h)).filter(|h| h.starts_with('/') && h != "/");
    let rel_home = |p: &str| -> Option<String> {
        if p == "~" {
            return Some(String::new());
        }
        if let Some(r) = p.strip_prefix("~/") {
            return Some(r.to_string());
        }
        let h = home.as_deref()?;
        if p == h {
            return Some(String::new());
        }
        p.strip_prefix(h).and_then(|r| r.strip_prefix('/')).map(str::to_string)
    };
    if let Some(r) = rel_home(canonical) {
        if r.is_empty() {
            return Some("must be a folder inside the home folder, not the home folder itself");
        }
        if home_private(&r) {
            return Some("must not be inside ~/.ssh, ~/.config, ~/.local, ~/.intely, ~/.claude or the IDE's folder in ~/Library");
        }
        return None;
    }
    if canonical == "/" || canonical.trim_start_matches('/').split('/').count() < 2 {
        return Some("must be at least two levels deep (a top-level folder such as /srv or /opt is too broad)");
    }
    if SYSTEM_ROOTS.iter().any(|r| within(canonical, r)) {
        return Some("must not be inside a system folder such as /etc or /root");
    }
    None
}

/// The folder of one repository on the server: absolute or `~/...`, no control characters, no `..` and no empty or `.` result; after
/// the lexical clean-up ([`canonical_path`]) not the home folder, `/`, a top-level folder, a system folder or a private place of the home folder.
pub fn validate_repo_path(p: &str) -> Result<(), CfgError> {
    validate_remote_path("repoPaths", p)?;
    let c = canonical_path(p);
    if c.is_empty() {
        return Err(err("repoPaths", "must not be empty"));
    }
    match forbidden_repo_dir(&c, None) {
        Some(reason) => Err(err("repoPaths", reason)),
        None => Ok(()),
    }
}

/// An app version that is safe as a directory name: `[A-Za-z0-9._+-]{1,64}`, not starting with `.` or `-`.
pub fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && !v.starts_with(['.', '-'])
        && v.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// A directory-safe single name (repo, agent id): `[A-Za-z0-9._-]{1,100}`, not `.`/`..`, no leading `-`.
pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 100
        && n != "."
        && n != ".."
        && !n.starts_with('-')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// A folder name the host puts under a server's repository root: [`valid_name`], and not hidden. A local folder called `.ssh` or
/// `.aws` must not become `<root>/.ssh`, which with the root `~` is the real one.
pub fn valid_repo_dir_name(n: &str) -> bool {
    valid_name(n) && !n.starts_with('.')
}

/// Turns a display name into an id candidate: lowercase, dashes, never empty, max 32.
/// The caller makes it unique.
pub fn slug_from_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(32);
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        "server".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> ServerCfg {
        ServerCfg {
            id: "big-1".into(),
            name: "Big server".into(),
            destination: "dev@big.example.com".into(),
            port: Some(2222),
            root: "~/work".into(),
            max_agents: 5,
            enabled: true,
            repo_paths: BTreeMap::new(),
            ..Default::default()
        }
    }

    #[test]
    fn good_config_passes() {
        assert!(good().validate().is_ok());
    }

    #[test]
    fn defaults_apply_when_fields_are_missing() {
        let c: ServerCfg =
            serde_json::from_str(r#"{"id":"a","name":"A","destination":"h"}"#).unwrap();
        assert_eq!((c.root.as_str(), c.max_agents, c.enabled, c.port), ("~/work", 4, true, None));
    }

    #[test]
    fn serde_is_camel_case() {
        let v = serde_json::to_value(good()).unwrap();
        assert_eq!(v["maxAgents"], 5);
        assert!(v.get("max_agents").is_none());
    }

    #[test]
    fn bad_ids_are_rejected() {
        for id in ["", "-a", "A", "a_b", "a b", "a/b", "é", &"a".repeat(33), "a\n", "a;b"] {
            let mut c = good();
            c.id = id.into();
            assert!(c.validate().is_err(), "{id:?}");
        }
        let mut c = good();
        c.id = "a".repeat(32);
        assert!(c.validate().is_ok());
        c.id = "0-x".into();
        assert!(c.validate().is_ok());
    }

    #[test]
    fn bad_names_are_rejected() {
        for n in ["", "   ", "a\nb", "a\u{0}b", "a\u{1b}[31m", &"x".repeat(61)] {
            let mut c = good();
            c.name = n.into();
            assert!(c.validate().is_err(), "{n:?}");
        }
        let mut c = good();
        c.name = "Szerver ű".into();
        assert!(c.validate().is_ok());
        c.name = "ű".repeat(60);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn hostile_destinations_are_rejected() {
        for d in [
            "",
            "-oProxyCommand=touch /tmp/x",
            "-oProxyCommand=x",
            "user@-oProxyCommand=x",
            "-user@host",
            "user@..",
            "a..b",
            "../host",
            "host\u{7f}",
            "host\0",
            "host\r",
            "-J evil",
            "--help",
            "host name",
            "host\tname",
            "host\nname",
            "host;ls",
            "host$(id)",
            "host`id`",
            "host|cat",
            "host&x",
            "a@b@c",
            "@host",
            "user@",
            "host'x",
            "host\"x",
            "hôst",
            "host/path",
            "host=1",
            &"h".repeat(256),
        ] {
            assert!(validate_destination(d).is_err(), "{d:?}");
        }
    }

    #[test]
    fn hostile_names_are_rejected_in_every_field_of_a_config() {
        let hostile = [
            "-oProxyCommand=touch /tmp/x",
            "-",
            "--",
            "a\nb",
            "a\rb",
            "a\0b",
            "a\u{1b}[31m",
            "a\u{85}b",
            "..",
            "../x",
            "x/../y",
            "user@-host",
            "-user@host",
            "a..b",
        ];
        for h in hostile {
            let mut c = good();
            c.destination = h.into();
            assert!(c.validate().is_err(), "destination {h:?}");
            let mut c = good();
            c.id = h.into();
            assert!(c.validate().is_err(), "id {h:?}");
            let mut c = good();
            c.name = h.into();
            // a name is free text: only control characters (and blank) are refused
            assert_eq!(
                c.validate().is_err(),
                h.chars().any(char::is_control),
                "name {h:?}"
            );
            for field in ["root", "repo"] {
                let mut c = good();
                if field == "root" {
                    c.root = h.into();
                } else {
                    c.repo_paths.insert("k".into(), h.into());
                }
                assert!(c.validate().is_err(), "{field} {h:?}");
            }
        }
        // the same, behind a good prefix
        for tail in ["/..", "/a/../b", "/a\nb", "/a\u{7f}b"] {
            let mut c = good();
            c.root = format!("/srv{tail}");
            assert!(c.validate().is_err(), "root {tail:?}");
            let mut c = good();
            c.repo_paths.insert("k".into(), format!("~/code{tail}"));
            assert!(c.validate().is_err(), "repo path {tail:?}");
        }
    }

    #[test]
    fn a_config_written_before_a_field_existed_still_loads() {
        // every field except id, name and destination has a serde default: a new field must have one too, or an older settings file stops loading
        let c: ServerCfg =
            serde_json::from_str(r#"{"id":"a","name":"A","destination":"h"}"#).unwrap();
        assert!(c.validate().is_ok());
    }

    #[test]
    fn real_destinations_pass() {
        for d in [
            "big",
            "user@big.example.com",
            "10.0.0.5",
            "u@[fe80::1%en0]",
            "fe80::1",
            "my_alias-2",
            "ci.build-01",
            &"h".repeat(255),
        ] {
            assert!(validate_destination(d).is_ok(), "{d:?}");
        }
    }

    #[test]
    fn port_bounds() {
        let mut c = good();
        c.port = Some(0);
        assert!(c.validate().is_err());
        c.port = Some(1);
        assert!(c.validate().is_ok());
        c.port = Some(65535);
        assert!(c.validate().is_ok());
        c.port = None;
        assert!(c.validate().is_ok());
    }

    #[test]
    fn root_rules() {
        for r in [
            "",
            "work",
            "./work",
            "~user/x",
            "~work",
            "/a/../b",
            "~/../x",
            "/..",
            "/a\nb",
            "/a\0b",
            "/a\tb",
            "/a\u{7f}b",
            &format!("/{}", "a".repeat(1024)),
        ] {
            assert!(validate_remote_path("root", r).is_err(), "{r:?}");
        }
        for r in ["/", "/srv/work", "~", "~/", "~/work", "~/a b", "/a/..b/c", "/a/b.."] {
            assert!(validate_remote_path("root", r).is_ok(), "{r:?}");
        }
        assert!(validate_remote_path("root", &format!("/{}", "a".repeat(1023))).is_ok());
    }

    #[test]
    fn repo_paths_are_validated() {
        let mut c = good();
        c.repo_paths.insert("acme/orders-api".into(), "/srv/apps/orders api".into());
        c.repo_paths.insert("dir:web-shop".into(), "~/code/web-shop".into());
        assert!(c.validate().is_ok());
        for bad in ["", "~", "~/", "/", "//", "rel/x", "/a/../b", "/a\nb", "/a\u{0}b", "~user/x", "~/.", "~/./", "/srv", "/srv/", "/./srv", "//opt//", "/home", "/etc/x", "/root/app", "/proc/1", "~/.ssh", "~/.ssh/keys", "~/.config/x", "~/.local/share/x", "~/.intely/node", "~/.claude", "~/.claude/projects/app", "~/.claude.json", "~/Library/Application Support/IntelyIDE", "~/Library/Application Support/IntelyIDE/x", "/usr", "/var"] {
            let mut c = good();
            c.repo_paths.insert("k".into(), bad.into());
            assert!(c.validate().is_err(), "{bad:?}");
        }
        let mut c = good();
        c.repo_paths.insert("".into(), "/x".into());
        assert!(c.validate().is_err());
        let mut c = good();
        c.repo_paths.insert("a\nb".into(), "/x".into());
        assert!(c.validate().is_err());
    }

    #[test]
    fn repo_paths_are_cleaned_up_lexically() {
        for (raw, want) in [("/srv//apps/./x/", "/srv/apps/x"), ("~/./code//x/", "~/code/x"), ("~", "~"), ("~/", "~"), ("//", "/"), ("/a/b", "/a/b")] {
            assert_eq!(canonical_path(raw), want, "{raw}");
        }
        let mut c = good();
        c.repo_paths.insert("k".into(), "/srv//apps/./x/".into());
        assert!(c.validate().is_ok());
    }

    #[test]
    fn a_physical_path_is_judged_with_the_servers_home() {
        for bad in ["/", "/home/me", "/home/me/", "/home", "/srv", "/home/me/.ssh", "/home/me/.config/a", "/home/me/.intely/x", "/home/me/.claude", "/home/me/.claude/projects/x", "/home/me/Library/Application Support/IntelyIDE/x", "/etc/app", "/root/x"] {
            assert!(forbidden_repo_dir(&canonical_path(bad), Some("/home/me")).is_some(), "{bad}");
        }
        for ok in ["/home/me/work/x", "/srv/apps/x", "/opt/x/y", "/home/alice/x"] {
            assert!(forbidden_repo_dir(ok, Some("/home/me")).is_none(), "{ok}");
        }
    }

    #[test]
    fn repo_paths_default_to_empty_and_stay_out_of_the_json() {
        let c: ServerCfg = serde_json::from_str(r#"{"id":"a","name":"A","destination":"h","repoPaths":{"k":"/x"}}"#).unwrap();
        assert_eq!(c.repo_paths.get("k").map(String::as_str), Some("/x"));
        assert!(serde_json::to_value(good()).unwrap().get("repoPaths").is_none());
    }

    #[test]
    fn max_agents_bounds() {
        let mut c = good();
        for (n, ok) in [(0, false), (1, true), (64, true), (65, false), (u32::MAX, false)] {
            c.max_agents = n;
            assert_eq!(c.validate().is_ok(), ok, "{n}");
        }
    }

    #[test]
    fn slugs() {
        assert_eq!(slug_from_name("Big Server #1"), "big-server-1");
        assert_eq!(slug_from_name("  --Hello__World--  "), "hello-world");
        assert_eq!(slug_from_name(""), "server");
        assert_eq!(slug_from_name("ű ő"), "server");
        assert_eq!(slug_from_name("../../etc"), "etc");
        let long = slug_from_name(&"ab ".repeat(30));
        assert!(long.len() <= 32 && !long.ends_with('-'));
        for n in ["Big Server #1", "x", "ű", &"a-".repeat(40), "$(id)"] {
            assert!(validate_id(&slug_from_name(n)).is_ok(), "{n:?}");
        }
    }

    #[test]
    fn version_and_name_helpers() {
        assert!(valid_version("1.1.1"));
        assert!(valid_version("1.2.0-beta.1+7"));
        for v in ["", ".x", "-x", "a/b", "a b", "..", "a;b", &"1".repeat(65)] {
            assert!(!valid_version(v), "{v:?}");
        }
        assert!(valid_name("my-repo_1.git"));
        for n in ["", ".", "..", "-x", "a/b", "a b", "a\n", "a$b", &"a".repeat(101)] {
            assert!(!valid_name(n), "{n:?}");
        }
        assert!(valid_repo_dir_name("my-repo_1.git") && valid_repo_dir_name("a.b"));
        for n in [".ssh", ".aws", ".gnupg", ".hidden", "..x", ".", ".."] {
            assert!(!valid_repo_dir_name(n), "{n:?}");
        }
    }

    #[test]
    fn an_old_entry_loads_and_is_written_back_byte_for_byte_without_the_new_fields() {
        let old = r#"{"id":"a","name":"A","destination":"dev@h","port":22,"root":"~/work","maxAgents":4,"enabled":true}"#;
        let c: ServerCfg = serde_json::from_str(old).unwrap();
        assert_eq!((c.auth, c.identity_file.as_deref(), c.max_jobs, c.health_poll, c.sandbox), (AuthMode::Key, None, None, None, false));
        let v = serde_json::to_value(&c).unwrap();
        for k in ["auth", "identityFile", "maxJobs", "healthPoll", "sandbox"] {
            assert!(v.get(k).is_none(), "{k} must not appear for a default value");
        }
    }

    #[test]
    fn the_new_fields_round_trip_in_camel_case() {
        let mut c = good();
        c.auth = AuthMode::Password;
        c.identity_file = Some("/state/servers_keys/big-1/id_ed25519".into());
        c.max_jobs = Some(8);
        c.health_poll = Some(60);
        c.sandbox = true;
        c.validate().unwrap();
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["auth"], "password");
        assert_eq!(v["identityFile"], "/state/servers_keys/big-1/id_ed25519");
        assert_eq!((v["maxJobs"].as_u64(), v["healthPoll"].as_u64(), v["sandbox"].as_bool()), (Some(8), Some(60), Some(true)));
        assert_eq!(serde_json::from_value::<ServerCfg>(v).unwrap(), c);
        // a password can never be a field: an unknown key is ignored on read and never written
        let with_pw: ServerCfg = serde_json::from_str(r#"{"id":"a","name":"A","destination":"h","password":"hunter2"}"#).unwrap();
        assert!(!serde_json::to_string(&with_pw).unwrap().contains("hunter2"));
    }

    #[test]
    fn a_password_login_needs_user_host_and_port() {
        let mut c = good();
        c.auth = AuthMode::Password;
        c.destination = "big.example.com".into();
        assert!(c.validate().is_err_and(|e| e.field == "destination"), "no user");
        c.destination = "dev@big.example.com".into();
        c.port = None;
        assert!(c.validate().is_err_and(|e| e.field == "port"));
        c.port = Some(22);
        assert!(c.validate().is_ok());
        c.destination = "dev@[::1]".into();
        assert!(c.validate().is_err_and(|e| e.field == "destination"));
    }

    #[test]
    fn hostile_new_fields_are_rejected() {
        for f in ["-oProxyCommand=x", "/a/../b", "C:\\a\\..\\b", "rel/key", "~/key", "", "/a\nb", "/a\u{7}b", "/a\"b", "/a'b", "/a\0b", "C:key", &format!("/{}", "a".repeat(1100))] {
            let mut c = good();
            c.identity_file = Some(f.into());
            assert!(c.validate().is_err(), "{f:?}");
        }
        for f in ["/home/u/.ssh/id_ed25519", "/state/a b/id", "C:\\Users\\me\\key", "D:/k/id"] {
            let mut c = good();
            c.identity_file = Some(f.into());
            assert!(c.validate().is_ok(), "{f:?}");
        }
        for n in [0u32, 65, 1000] {
            let mut c = good();
            c.max_jobs = Some(n);
            assert_eq!(c.validate().unwrap_err().field, "maxJobs");
        }
        for n in [0u32, 29, 3601] {
            let mut c = good();
            c.health_poll = Some(n);
            assert_eq!(c.validate().unwrap_err().field, "healthPoll");
        }
        // an unknown auth value does not parse (the entry is then kept as unusable, never guessed)
        assert!(serde_json::from_str::<ServerCfg>(r#"{"id":"a","name":"A","destination":"h","auth":"agent"}"#).is_err());
    }
}
