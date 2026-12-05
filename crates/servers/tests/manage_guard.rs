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
        needle(&["servers_", "audit"]),
    ]
}

/// The functions and modules whose names an alias or a re-export could carry out of the management module.
fn names() -> Vec<String> {
    [
        &["update", "_apply"][..],
        &["update", "_plan"],
        &["update", "_rollback"],
        &["uninstall", "_run"],
        &["uninstall", "_plan"],
        &["read", "_health"],
        &["manage"],
        &["update"],
        &["uninstall"],
        &["health"],
        &["audit"],
    ]
    .iter()
    .map(|p| needle(p))
    .collect()
}

/// The text without comments, split into statements, with identifiers and punctuation separated by single spaces.
fn statements(text: &str) -> Vec<Vec<String>> {
    let code: String = text
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ");
    code.split(';')
        .map(|st| {
            let mut toks = Vec::new();
            let mut cur = String::new();
            for c in st.chars() {
                if c.is_alphanumeric() || c == '_' {
                    cur.push(c);
                } else {
                    if !cur.is_empty() {
                        toks.push(std::mem::take(&mut cur));
                    }
                    if !c.is_whitespace() {
                        toks.push(c.to_string());
                    }
                }
            }
            if !cur.is_empty() {
                toks.push(cur);
            }
            toks
        })
        .filter(|t| !t.is_empty())
        .collect()
}

const ALLOWED: [&str; 8] = [
    // lists the names of the commands that need no network check (the audit ones)
    "crates/servers/tests/jail_guard.rs",
    "crates/servers/src/manage.rs",
    "crates/servers/src/update.rs",
    "crates/servers/src/uninstall.rs",
    "crates/servers/src/health.rs",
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
        // exactly this file (it names the needles in pieces, but a file called `x_manage_guard.rs` elsewhere is scanned like any other)
        if rel == "crates/servers/tests/manage_guard.rs" {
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
fn nothing_but_the_ui_commands_imports_the_management_module_under_any_spelling() {
    let root = repo_root();
    let mut all = Vec::new();
    for d in ["crates", "src-tauri/src", "sidecar", "packages"] {
        files(&root.join(d), &["rs"], &mut all);
    }
    let agent = ["crates/agent_host/", "crates/agent_core/", "crates/agent_gate/", "crates/mcp/"];
    let mut agent_seen = 0;
    for f in all {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().into_owned();
        if rel == "crates/servers/tests/manage_guard.rs" || rel.starts_with("crates/servers/") {
            continue;
        }
        let in_agent = agent.iter().any(|a| rel.starts_with(a));
        agent_seen += usize::from(in_agent);
        let text = fs::read_to_string(&f).unwrap_or_default();
        for st in statements(&text) {
            // a `use` declaration of the crate (a call is found by the needle test above)
            let Some(u) = st.iter().position(|t| t == "use") else { continue };
            let Some(j) = st.iter().position(|t| t == "intely_servers") else { continue };
            if j < u || st[u..j].iter().any(|t| t == "fn" || t == "let") {
                continue;
            }
            // `use intely_servers::{manage, ..}`, `use intely_servers::manage::*`, `pub use intely_servers::manage`, `use intely_servers as s`
            let names_manage = st[u..].iter().any(|t| t == "manage");
            let aliases_crate = st[u..].windows(2).any(|w| w[0] == "intely_servers" && w[1] == "as");
            let reexports = st[..u].iter().any(|t| t == "pub");
            let allowed_here = ALLOWED.contains(&rel.as_str()) || rel == "src-tauri/src/lib.rs";
            assert!(!(names_manage && (reexports || !allowed_here)), "{rel}: {}", st.join(" "));
            assert!(!(aliases_crate && in_agent), "{rel}: the crate is renamed on import: {}", st.join(" "));
            assert!(
                !(reexports && st[u..].iter().any(|t| names().contains(t))),
                "{rel}: re-exports from the management side: {}",
                st.join(" ")
            );
        }
    }
    assert!(agent_seen > 20, "the agent-side crates were not found ({agent_seen} files)");
}

#[test]
fn the_functions_stay_on_the_other_side_of_the_crate_boundary() {
    // the Tauri side reaches them only through the `manage` module of the crate, so the guard above has one name to look for. The crate root
    // names none of them, under any name: no `pub use` of them or of their modules, no alias (`as`), no wrapper function that carries one.
    let lib = fs::read_to_string(repo_root().join("crates/servers/src/lib.rs")).unwrap();
    assert!(lib.contains("pub mod manage;"));
    let names = names();
    for st in statements(&lib) {
        let module_decl = matches!(st.first().map(String::as_str), Some("pub" | "mod")) && st.iter().any(|t| t == "mod");
        let only_decl = module_decl && st.len() <= 4;
        if only_decl {
            continue;
        }
        for t in &st {
            assert!(
                !names.contains(t),
                "lib.rs names `{t}` in `{}`: the crate root must not re-export, alias or wrap the management side",
                st.join(" ")
            );
        }
        assert!(!st.iter().any(|t| t == "as") || !st.first().is_some_and(|t| t == "pub"), "lib.rs: an aliased re-export: {}", st.join(" "));
    }
    // the crate's other files may not re-export them either
    let dir = repo_root().join("crates/servers/src");
    let mut srcs = Vec::new();
    files(&dir, &["rs"], &mut srcs);
    for f in srcs {
        let rel = f.strip_prefix(repo_root()).unwrap().to_string_lossy().into_owned();
        if ALLOWED.contains(&rel.as_str()) || rel.ends_with("lib.rs") {
            continue;
        }
        let text = fs::read_to_string(&f).unwrap();
        for st in statements(&text) {
            let public_use = st.first().is_some_and(|t| t == "pub") && st.iter().any(|t| t == "use");
            assert!(
                !(public_use && st.iter().any(|t| ["update", "uninstall", "health", "manage"].contains(&t.as_str()) && st.iter().any(|x| x == "crate" || x == "super" || x == "self"))),
                "{rel}: re-exports the management side: {}",
                st.join(" ")
            );
        }
    }
}

#[test]
fn the_guard_itself_catches_the_known_bypasses() {
    // the reviewer's bypass: an alias at the crate root, and a caller that never names a function
    let alias = needle(&["pub use ", "uninstall::", "uninstall_run", " as wipe_server;"]);
    let st = statements(&alias);
    assert!(st[0].iter().any(|t| names().contains(t)));
    let imp = statements("use intely_servers::{manage, ssh};");
    assert!(imp[0].iter().any(|t| t == "manage") && imp[0].iter().any(|t| t == "intely_servers"));
    let renamed = statements("use intely_servers as s;");
    assert!(renamed[0].windows(2).any(|w| w[0] == "intely_servers" && w[1] == "as"));
    let pubre = statements("pub use intely_servers::manage::*;");
    assert!(pubre[0].iter().position(|t| t == "pub") < pubre[0].iter().position(|t| t == "use"));
}
