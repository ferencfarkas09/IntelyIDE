//! Static guards (model: `crates/servers/tests/transfer_guard.rs`).
//!
//! 1. The loops crate has no way to change a repository: it spawns no process, has no git library and builds no git command.
//! 2. The delivery gesture is a person's click. Only the module that makes the token and the UI commands that answer the
//!    click may name the function that makes it; the agent host, the permission broker, the MCP server, the sidecar and the
//!    rest of this crate never do, and none of them depends on this crate's manifest entry for it.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// Every file with one of `exts` below `dir`. A guard that skips a folder by name can be dodged by putting a file in a folder
/// of that name, so ONLY build output and vendored or version-control folders are skipped (`target`, `node_modules`, `.git`),
/// at any depth; `gen`, `dist`, `build` and the like are scanned like any other. Links are not followed.
fn files(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if is_dir {
            if !matches!(name.as_str(), "target" | "node_modules" | ".git") {
                files(&p, exts, out);
            }
        } else if p.extension().is_some_and(|x| exts.iter().any(|w| x == *w)) {
            out.push(p);
        }
    }
}

/// The folders and files that are scanned for the name of the gesture function: everything of the app that is built from
/// source, tests and build scripts included (a build script or an integration test of `src-tauri` runs code too).
const MINT_SCAN_DIRS: &[&str] = &[
    "crates",
    "src-tauri/src",
    "src-tauri/tests",
    "sidecar",
    "packages",
    "ui/src",
    "remote-relay",
    "remote-web",
];
const MINT_SCAN_FILES: &[&str] = &["src-tauri/build.rs"];
const MINT_SCAN_EXTS: &[&str] = &["rs", "ts", "tsx", "js", "mjs", "cjs", "mts", "json"];
/// The only files that may name the function.
const MINT_ALLOWED: &[&str] = &[
    "crates/loops/src/ui_gate.rs",
    "src-tauri/src/modules/loops.rs",
];
const MINT_ALLOWED_PREFIX: &[&str] = &["crates/loops/tests/"];

/// Paths (relative to `root`) of scanned files that name the gesture function although they may not, and whether the
/// definition itself was seen.
fn minting_violations(root: &Path, name: &str) -> (Vec<String>, bool) {
    let mut all = Vec::new();
    for d in MINT_SCAN_DIRS {
        files(&root.join(d), MINT_SCAN_EXTS, &mut all);
    }
    for f in MINT_SCAN_FILES {
        if root.join(f).is_file() {
            all.push(root.join(f));
        }
    }
    let mut bad = Vec::new();
    let mut seen_in_definition = false;
    for f in all {
        let r = rel(root, &f);
        if r.ends_with("loops/tests/guards.rs") {
            continue;
        }
        let text = fs::read_to_string(&f).unwrap_or_default();
        if text.contains(name) {
            if !(MINT_ALLOWED.contains(&r.as_str())
                || MINT_ALLOWED_PREFIX.iter().any(|p| r.starts_with(p)))
            {
                bad.push(r.clone());
            }
            seen_in_definition |= r == "crates/loops/src/ui_gate.rs";
        }
    }
    bad.sort();
    (bad, seen_in_definition)
}

/// Built from pieces so this file does not contain the needles it searches for.
fn needle(parts: &[&str]) -> String {
    parts.concat()
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

/// The lines of a Rust file that are code: no `//` comment lines, and nothing after a `#[cfg(test)]` module marker on its own
/// line is dropped (the crate keeps its unit tests in separate files, which are skipped by name).
fn code_lines(text: &str) -> Vec<(usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l))
        .filter(|(_, l)| !l.trim_start().starts_with("//"))
        .collect()
}

fn loops_sources() -> Vec<PathBuf> {
    let mut v = Vec::new();
    files(&repo_root().join("crates/loops/src"), &["rs"], &mut v);
    v.retain(|p| {
        !p.file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("_tests.rs")
    });
    assert!(
        v.len() >= 12,
        "the guard no longer finds the crate's sources"
    );
    v
}

#[test]
fn the_loops_crate_spawns_no_process_and_opens_no_socket() {
    let needles = [
        needle(&["std::", "process"]),
        needle(&["Command", "::new"]),
        needle(&["tokio::", "process"]),
        needle(&["Tcp", "Stream"]),
        needle(&["Udp", "Socket"]),
        needle(&["std::", "net"]),
        needle(&["libc", "::"]),
        // aliasing and the bare name: `use std::process::{Command as C}` / `Command::new` through any path
        needle(&["Command", " as "]),
        needle(&["process", "::{"]),
        needle(&["::", "process"]),
        needle(&["extern ", "crate"]),
    ];
    let root = repo_root();
    for f in loops_sources() {
        let text = fs::read_to_string(&f).unwrap();
        for (n, line) in code_lines(&text) {
            for nd in &needles {
                assert!(
                    !line.contains(nd.as_str()),
                    "{}:{n} names `{nd}`: the loops crate has no process or network path",
                    rel(&root, &f)
                );
            }
        }
    }
}

#[test]
fn the_loops_crate_builds_no_git_command() {
    let verbs = [
        "commit",
        "push",
        "tag",
        "add",
        "reset",
        "merge",
        "rebase",
        "cherry-pick",
        "stash",
        "checkout",
        "branch",
        "update-ref",
        "apply",
        "am",
        "clean",
        "rm",
        "mv",
        "restore",
        "switch",
        "pull",
        "fetch",
        "remote",
        "config",
        "init",
        "clone",
        "worktree",
        "revert",
        "notes",
        "gc",
        "prune",
        "filter-branch",
        "symbolic-ref",
        "write-tree",
        "commit-tree",
        "hash-object",
    ];
    let root = repo_root();
    for f in loops_sources() {
        let text = fs::read_to_string(&f).unwrap();
        for (n, line) in code_lines(&text) {
            let lower = line.to_ascii_lowercase();
            let mut from = 0;
            while let Some(i) = lower[from..].find("git") {
                let at = from + i;
                let rest = lower[at + 3..].trim_start_matches([' ', '\t', '"', '\'', ',']);
                let word: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect();
                assert!(
                    !verbs.contains(&word.as_str())
                        || lower[at + 3..].starts_with(char::is_alphanumeric),
                    "{}:{n}: `git {word}` in the loops crate",
                    rel(&root, &f)
                );
                from = at + 3;
            }
        }
    }
    // no git library, no network crate, in the manifest
    let manifest = fs::read_to_string(repo_root().join("crates/loops/Cargo.toml")).unwrap();
    for dep in [
        "git2",
        "gix",
        "libgit2",
        "reqwest",
        "hyper",
        "ureq",
        "curl",
        "tungstenite",
        "mongodb",
        "tokio",
        "intely-gitx",
        "intely-servers",
        "intely-agent-host",
        "intely-agent-core",
        "intely-agent-gate",
        "intely-mcp",
    ] {
        assert!(
            !manifest.lines().any(|l| l.trim_start().starts_with(dep)),
            "crates/loops/Cargo.toml depends on {dep}"
        );
    }
}

#[test]
fn scripts_that_run_git_are_refused_by_validation() {
    // the other half of the guard: a loop file cannot smuggle a git write in as a script step
    use intely_loops::testkit::*;
    for argv in [
        vec!["git", "commit", "-am", "x"],
        vec!["git", "push"],
        vec!["/usr/bin/git", "tag", "v1"],
        vec!["gh", "pr", "merge"],
    ] {
        let mut d = simple();
        d.nodes[0] = script_with("build", |s| {
            s.argv = argv.iter().map(|a| a.to_string()).collect()
        });
        assert!(
            intely_loops::validate(&d)
                .errors
                .iter()
                .any(|i| matches!(i, intely_loops::Issue::ScriptProgramForbidden { .. })),
            "{argv:?}"
        );
    }
}

#[test]
fn only_the_gesture_module_the_ui_commands_and_the_loops_tests_name_the_minting_function() {
    let name = needle(&["mint_", "gesture_", "token"]);
    let (bad, seen_in_definition) = minting_violations(&repo_root(), &name);
    assert!(
        bad.is_empty(),
        "{bad:?} name the delivery gesture function; only the UI commands may"
    );
    assert!(
        seen_in_definition,
        "the guard no longer finds the function: update it with the rename"
    );
}

#[test]
fn the_minting_guard_sees_files_in_gen_dist_and_build_folders_and_the_app_build_script_and_tests() {
    // a planted file in a folder the guard once skipped by name must fail it
    let name = needle(&["mint_", "gesture_", "token"]);
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let plant = |rel_path: &str, text: &str| {
        let p = root.join(rel_path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    };
    // the legitimate places do not trip it
    plant(
        "crates/loops/src/ui_gate.rs",
        &format!("pub fn {name}() {{}}"),
    );
    plant("src-tauri/src/modules/loops.rs", &format!("use x::{name};"));
    plant("crates/loops/tests/engine.rs", &format!("use x::{name};"));
    plant("crates/other/src/lib.rs", "pub fn nothing() {}");
    let (bad, seen) = minting_violations(root, &name);
    assert!(bad.is_empty(), "{bad:?}");
    assert!(seen);
    // skipped folders stay skipped: build output and vendored code are not source
    plant("src-tauri/target/zz.rs", &format!("x::{name}();"));
    plant("packages/a/node_modules/zz.js", &format!("{name}();"));
    plant("crates/zzz/.git/zz.rs", &format!("{name}();"));
    assert!(minting_violations(root, &name).0.is_empty());
    // everything else is scanned, at any depth
    let planted = [
        "src-tauri/src/gen/zz.rs",
        "crates/zzz/dist/zz.rs",
        "crates/zzz/build/zz.rs",
        "crates/zzz/src/deep/gen/dist/zz.rs",
        "packages/a/dist/zz.js",
        "ui/src/build/zz.ts",
        "src-tauri/build.rs",
        "src-tauri/tests/zz.rs",
        "src-tauri/tests/gen/zz.rs",
    ];
    for p in planted {
        plant(p, &format!("x::{name}();"));
    }
    let (bad, _) = minting_violations(root, &name);
    for p in planted {
        assert!(bad.iter().any(|b| b == p), "{p} was not found: {bad:?}");
    }
}

#[test]
fn the_engines_public_api_does_not_export_the_gesture_function() {
    let name = needle(&["mint_", "gesture_", "token"]);
    let root = repo_root();
    for f in [
        "crates/loops/src/lib.rs",
        "crates/loops/src/engine.rs",
        "crates/loops/src/state.rs",
        "crates/loops/src/model.rs",
    ] {
        let text = fs::read_to_string(root.join(f)).unwrap();
        assert!(
            !text.contains(name.as_str()),
            "{f} names the gesture function"
        );
    }
    // the token type cannot be forged by copying or deserialising it
    let gate = fs::read_to_string(root.join("crates/loops/src/ui_gate.rs")).unwrap();
    let decl = gate.split("pub struct GestureToken").next().unwrap();
    let derive = decl.lines().rev().find(|l| l.contains("#[derive")).unwrap();
    for bad in ["Clone", "Copy", "Serialize", "Deserialize", "Default"] {
        assert!(!derive.contains(bad), "GestureToken must not derive {bad}");
    }
}

#[test]
fn no_agent_side_crate_or_package_depends_on_the_loops_crate() {
    let root = repo_root();
    let mut manifests = Vec::new();
    for d in ["agent_host", "agent_core", "agent_gate", "mcp"] {
        manifests.push(root.join("crates").join(d).join("Cargo.toml"));
    }
    manifests.push(root.join("sidecar/package.json"));
    let mut pk = Vec::new();
    files(&root.join("packages"), &["json"], &mut pk);
    manifests.extend(
        pk.into_iter()
            .filter(|p| p.file_name().is_some_and(|n| n == "package.json")),
    );
    let dep = needle(&["intely", "-loops"]);
    let dep2 = needle(&["intely", "_loops"]);
    for m in manifests {
        let text = fs::read_to_string(&m).unwrap_or_default();
        assert!(
            !text.contains(dep.as_str()) && !text.contains(dep2.as_str()),
            "{} depends on the loops crate",
            rel(&root, &m)
        );
    }
    // and none of their sources imports it
    let mut srcs = Vec::new();
    for d in ["agent_host", "agent_core", "agent_gate", "mcp"] {
        files(&root.join("crates").join(d), &["rs"], &mut srcs);
    }
    files(&root.join("sidecar"), &["ts", "js", "mjs"], &mut srcs);
    for f in srcs {
        let text = fs::read_to_string(&f).unwrap_or_default();
        assert!(
            !text.contains(dep2.as_str()),
            "{} imports the loops crate",
            rel(&root, &f)
        );
    }
}

#[test]
fn the_crate_forbids_unsafe_and_clippy_bans_the_process_type() {
    let root = repo_root();
    let lib = fs::read_to_string(root.join("crates/loops/src/lib.rs")).unwrap();
    assert!(
        lib.contains(&needle(&["#![forbid(", "unsafe_code", ")]"])),
        "lib.rs must forbid unsafe code"
    );
    let clippy = fs::read_to_string(root.join("crates/loops/clippy.toml")).unwrap();
    assert!(
        clippy.contains("disallowed-types")
            && clippy.contains(&needle(&["std::process::", "Command"])),
        "clippy.toml must ban the process type"
    );
}

#[test]
fn only_the_ui_module_of_the_app_may_turn_on_the_gesture_feature() {
    // the token function exists only with the `ui-gate` feature; no manifest but the app's (and this crate's own, for its
    // tests) may ask for it
    let feature = needle(&["ui", "-gate"]);
    let root = repo_root();
    let mut manifests = Vec::new();
    files(&root.join("crates"), &["toml"], &mut manifests);
    files(&root.join("src-tauri"), &["toml"], &mut manifests);
    files(&root.join("sidecar"), &["toml", "json"], &mut manifests);
    files(&root.join("packages"), &["toml", "json"], &mut manifests);
    manifests.push(root.join("Cargo.toml"));
    let allowed = ["crates/loops/Cargo.toml", "src-tauri/Cargo.toml"];
    for m in manifests {
        let r = rel(&root, &m);
        if !r.ends_with("Cargo.toml") && !r.ends_with("package.json") {
            continue;
        }
        let text = fs::read_to_string(&m).unwrap_or_default();
        if text.contains(feature.as_str()) {
            assert!(
                allowed.contains(&r.as_str()),
                "{r} asks for the gesture feature; only the app may"
            );
        }
    }
    // and the crate's default features leave the function out
    let manifest = fs::read_to_string(root.join("crates/loops/Cargo.toml")).unwrap();
    let default_line = manifest
        .lines()
        .find(|l| l.trim_start().starts_with("default"));
    assert!(
        default_line.map_or(true, |l| !l.contains(feature.as_str())),
        "the feature must not be a default"
    );
}

#[test]
fn the_documents_do_not_promise_more_than_the_code_does() {
    // docs/loops.md must say what is and is not promised about scripts
    let doc = fs::read_to_string(repo_root().join("docs/loops.md")).unwrap();
    assert!(
        doc.contains("What is promised and what is not"),
        "docs/loops.md lost its promises section"
    );
    assert!(
        !doc.to_lowercase()
            .contains("loops never change a repository"),
        "the docs must not claim that loops never change a repository"
    );
}
