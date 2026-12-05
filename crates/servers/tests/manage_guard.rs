//! Static guard: updating, rolling back, uninstalling and reading the health of a server are a person's clicks, never an agent's. Only the
//! implementation files of `intely_servers` and the Tauri command modules (which the UI calls) may name them; the agent host, the agent core,
//! the permission gate, the MCP server and the sidecar never do.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn files(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !matches!(
                name.as_str(),
                "target" | "node_modules" | ".git" | "gen" | "dist" | "build"
            ) {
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
        needle(&["intely_servers", "::manage"]),
        needle(&["servers", "::manage"]),
        needle(&["update", "_apply"]),
        needle(&["update", "_plan"]),
        needle(&["update", "_rollback"]),
        needle(&["uninstall", "_run"]),
        needle(&["uninstall", "_plan"]),
        needle(&["read", "_health"]),
        needle(&["servers_", "update"]),
        needle(&["servers_", "uninstall"]),
        needle(&["servers_", "health"]),
        needle(&["servers_", "rollback"]),
    ]
}

const ALLOWED: [&str; 8] = [
    "crates/servers/src/manage.rs",
    "crates/servers/src/update.rs",
    "crates/servers/src/uninstall.rs",
    "crates/servers/src/health.rs",
    "crates/servers/src/lib.rs",
    "src-tauri/src/modules/servers.rs",
    "src-tauri/src/modules/servers_console.rs",
    "src-tauri/src/lib.rs",
];

#[test]
fn only_the_management_module_and_the_ui_commands_name_the_management_functions() {
    let root = repo_root();
    let mut all = Vec::new();
    for d in ["crates", "src-tauri/src", "sidecar", "packages"] {
        files(&root.join(d), &["rs", "ts", "tsx", "js", "mjs"], &mut all);
    }
    let needles = needles();
    let (mut in_commands, mut scanned) = (false, 0);
    for f in all {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if rel.ends_with("manage_guard.rs") || rel.ends_with("transfer_guard.rs") {
            continue;
        }
        scanned += 1;
        let text = fs::read_to_string(&f).unwrap_or_default();
        for n in &needles {
            if text.contains(n.as_str()) {
                assert!(
                    ALLOWED.contains(&rel.as_str()),
                    "{rel} names a server management function ({n}); only the UI commands may"
                );
                in_commands |= rel == "src-tauri/src/modules/servers.rs";
            }
        }
    }
    assert!(
        scanned > 100,
        "the guard scans too little ({scanned} files)"
    );
    assert!(
        in_commands,
        "the guard no longer finds the UI commands: update it with the rename"
    );
}

#[test]
fn the_agent_side_crates_do_not_even_import_the_management_module() {
    let root = repo_root();
    let mut all = Vec::new();
    for d in ["agent_host", "agent_core", "agent_gate", "mcp"] {
        files(&root.join("crates").join(d), &["rs"], &mut all);
    }
    assert!(!all.is_empty(), "the agent-side crates were not found");
    // `use intely_servers::{..., manage, ...}` or `use intely_servers::manage::*`
    for f in all {
        let text = fs::read_to_string(&f).unwrap_or_default();
        let flat: String = text.split_whitespace().collect();
        for l in flat.split(';').filter(|l| l.contains("intely_servers")) {
            assert!(!l.contains("manage"), "{}: {l}", f.display());
        }
    }
}

#[test]
fn the_functions_stay_on_the_other_side_of_the_crate_boundary() {
    // the Tauri side reaches them only through the `manage` module of the crate, so the guard above has one name to look for
    let lib = fs::read_to_string(repo_root().join("crates/servers/src/lib.rs")).unwrap();
    assert!(lib.contains("pub mod manage;"));
    for n in ["update_apply", "uninstall_run", "read_health"] {
        assert!(
            !lib.contains(&format!("pub use {n}")),
            "lib.rs re-exports {n} at the crate root, where agent code would find it"
        );
    }
}
