//! Static guard: the management of a server's sign-in (host key trust and forget, key generation and install, the one-time password, the saved
//! password, "Switch to key") is a person's click in Settings > Servers, never an agent's. The entry points live in `intely_servers::signin`
//! (and `Ssh::bootstrap_*`, which they use). Only this crate and the Tauri command module (which the UI calls) may name them: the agent host, the
//! permission broker, the MCP server and the sidecar never do.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn files(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !matches!(name.as_str(), "target" | "node_modules" | ".git" | "gen" | "dist" | "build") {
                files(&p, exts, out);
            }
        } else if p.extension().is_some_and(|x| exts.iter().any(|w| x == *w)) {
            out.push(p);
        }
    }
}

/// Built from pieces so this file does not contain the needles it searches for.
fn needle(parts: &[&str]) -> String {
    parts.concat()
}

fn needles() -> Vec<String> {
    vec![
        needle(&["servers::", "signin"]),
        needle(&["bootstrap", "_exec"]),
        needle(&["bootstrap", "_command"]),
        needle(&["hostkey", "_trust"]),
        needle(&["hostkey", "_forget"]),
        needle(&["key", "_install"]),
        needle(&["password", "_check"]),
        needle(&["password", "_set"]),
        needle(&["switch", "_to_key"]),
        needle(&["servers_", "hostkey"]),
        needle(&["servers_", "keygen"]),
        needle(&["servers_", "password"]),
        needle(&["Askpass", "Session"]),
        needle(&["Vault", "Credentials"]),
    ]
}

#[test]
fn only_the_servers_crate_and_the_ui_commands_name_the_management_entry_points() {
    let allowed_prefix = "crates/servers/";
    let allowed = ["src-tauri/src/modules/servers.rs", "src-tauri/src/lib.rs"];
    let root = repo_root();
    let mut all = Vec::new();
    for d in ["crates", "src-tauri/src", "sidecar", "packages"] {
        files(&root.join(d), &["rs", "ts", "tsx", "js", "mjs"], &mut all);
    }
    let needles = needles();
    let mut seen_in_commands = false;
    for f in all {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().into_owned();
        if rel.ends_with("signin_guard.rs") || rel.starts_with(allowed_prefix) {
            continue;
        }
        let text = fs::read_to_string(&f).unwrap_or_default();
        for n in &needles {
            if text.contains(n.as_str()) {
                assert!(allowed.contains(&rel.as_str()), "{rel} names a sign-in entry point ({n}); only the UI commands may");
                seen_in_commands |= rel == "src-tauri/src/modules/servers.rs";
            }
        }
    }
    assert!(seen_in_commands, "the guard no longer finds the UI commands: update it with the rename");
}

#[test]
fn no_agent_side_crate_reaches_the_signin_module_by_manifest_or_use() {
    let root = repo_root();
    let mut all = Vec::new();
    for d in ["agent_host", "agent_core", "agent_gate", "mcp"] {
        files(&root.join("crates").join(d), &["rs"], &mut all);
    }
    let m = needle(&["signin"]);
    for f in all {
        let text = fs::read_to_string(&f).unwrap_or_default();
        // `use intely_servers::{..., signin, ...}` and a path through the module alike: a line that names the crate and the module
        for l in text.lines().filter(|l| l.contains("intely_servers")) {
            assert!(!l.contains(&m), "{}: {l}", f.display());
        }
    }
}

#[test]
fn the_ui_commands_that_start_an_ssh_or_an_openssh_tool_check_the_jail_first() {
    // (jail_guard.rs covers every `servers_*` command; this keeps the new ones from slipping onto its allowlist)
    let text = fs::read_to_string(repo_root().join("crates/servers/tests/jail_guard.rs")).unwrap();
    let from = text.find("const NO_NETWORK").expect("the allowlist");
    let list = &text[from..from + text[from..].find("];").expect("the end of the allowlist")];
    for bad in ["hostkey", "keygen", "password_set", "key_install", "verify"] {
        assert!(!list.contains(bad), "servers_{bad}* must not be on the no-network allowlist");
    }
}

#[test]
fn the_password_store_of_an_ssh_is_not_reachable_from_outside_the_servers_crate() {
    // `registry.ssh()` hands every caller an `Ssh`: its credentials and its askpass folder must stay private to the crate, so no other crate can read a
    // saved password through it. (A private field is a compile error for them; this keeps it from being made `pub` again.)
    let text = fs::read_to_string(repo_root().join("crates/servers/src/ssh.rs")).unwrap();
    for field in ["credentials: Option<Arc<dyn Credentials>>", "askpass_root: Option<PathBuf>", "logins: Arc<Logins>"] {
        let l = text.lines().find(|l| l.contains(field)).unwrap_or_else(|| panic!("the field `{field}` is gone: update this guard"));
        assert!(l.trim_start().starts_with("pub(crate) "), "`{field}` must be pub(crate): {l}");
    }
    // and no other crate calls the vault side of the credentials
    let mut all = Vec::new();
    for d in ["crates", "src-tauri/src"] {
        files(&repo_root().join(d), &["rs"], &mut all);
    }
    let call = needle(&[".password(", "&"]);
    for f in all {
        let rel = f.strip_prefix(repo_root()).unwrap().to_string_lossy().into_owned();
        if rel.starts_with("crates/servers/") || rel.ends_with("signin_guard.rs") {
            continue;
        }
        let t = fs::read_to_string(&f).unwrap_or_default();
        let hit = t.lines().find(|l| l.contains("Credentials") && l.contains(&call));
        assert!(hit.is_none(), "{rel} reads a saved password through Credentials: {hit:?}");
    }
}
