//! Static guard: every `servers_*` Tauri command that is not on the allowlist must call `network_allowed()` before it does anything,
//! because a jail (INTELY_READONLY / INTELY_E2E) allows no connection to a server. A new command fails this test until it either
//! calls the check or is added to the allowlist below on purpose (it must then never reach `ssh`, directly or through a helper).
//!
//! The scan is deliberately dumb and strict: it reads the command module as text, finds every `#[tauri::command...]` (with or without
//! arguments), takes the name of the first `fn` after the attribute, and brace-matches the body (comments and string literals skipped).
//! The set of commands it finds must equal, exactly, the `servers_*` names registered in `src-tauri/src/lib.rs`, and no other file of
//! `src-tauri` may declare a `servers_*` command, so a command moved to another file, made by a macro or renamed cannot slip past.
//! The jail is also checked inside `Ssh` itself (`tests/jail_ssh.rs`); this test keeps the commands' own, earlier refusal.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Commands that never start ssh: they only read or write the local settings list, or print a command for the user's own terminal.
const NO_NETWORK: [&str; 11] = [
    "servers_list",
    "servers_save",
    "servers_remove",
    "servers_ssh_command",
    "servers_set_repo_path",
    "servers_capabilities",
    "servers_detect_keys",
    "servers_install_command",
    "servers_switch_to_key",
    // the local record of changes (a file of this app): no connection
    "servers_audit_status",
    "servers_audit_reset",
];

/// Functions of `intely_servers` / the registry that start `ssh` (the first links of the chain; helpers that call them are found by the scan).
const SSH_ENTRY: [&str; 23] = [
    ".ssh()", ".ready(", "probe(", "setup(", "find_repos(", "clone_repo_at(", "repo_states_at(", "server_changes(", "server_file(",
    "upload_shim(", "exec(", "exec_with(", "push_tar(",
    // the management steps: a connection, or an OpenSSH tool (a process the jail also keeps from starting)
    "bootstrap_exec(", "bootstrap_command(", "hostkey_scan(", "hostkey_trust(", "hostkey_forget(", "keygen(", "key_install(", "password_check(", "signin::verify(", ".command(",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// `text` with comments and string/char literal contents blanked out (same length, newlines kept), so braces and words inside them do not count.
fn blank(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < b.len() && b[i] != '\n' {
                out.push(' ');
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    out.push(if b[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
        } else if c == '"' || (c == 'r' && matches!(next, Some('"') | Some('#')) && (i == 0 || !b[i - 1].is_alphanumeric())) {
            // a (raw) string: count the hashes of a raw one
            let mut j = i;
            let mut hashes = 0;
            if b[j] == 'r' {
                j += 1;
                while b.get(j) == Some(&'#') {
                    hashes += 1;
                    j += 1;
                }
                if b.get(j) != Some(&'"') {
                    out.push(c);
                    i += 1;
                    continue;
                }
            }
            for _ in i..=j {
                out.push(' ');
            }
            i = j + 1;
            while i < b.len() {
                if hashes == 0 && b[i] == '\\' {
                    out.push_str("  ");
                    i += 2;
                    continue;
                }
                if b[i] == '"' && (0..hashes).all(|k| b.get(i + 1 + k) == Some(&'#')) {
                    for _ in 0..=hashes {
                        out.push(' ');
                    }
                    i += 1 + hashes;
                    break;
                }
                out.push(if b[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
        } else if c == '\'' && b.get(i + 2) == Some(&'\'') && next != Some('\\') {
            // 'x' (not a lifetime: those have no closing quote two characters on)
            out.push_str("   ");
            i += 3;
        } else if c == '\'' && next == Some('\\') && b.get(i + 3) == Some(&'\'') {
            out.push_str("    ");
            i += 4;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

struct Func {
    name: String,
    /// The text between the outer braces of the body.
    body: String,
    command: bool,
}

/// Every `fn` with its body, and whether the attributes right before it include `#[tauri::command...]`.
fn functions(src: &str) -> Vec<Func> {
    let clean = blank(src);
    let bytes: Vec<char> = clean.chars().collect();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = clean[char_off(&clean, from)..].find("fn ") {
        let at = from + clean[char_off(&clean, from)..][..rel].chars().count();
        from = at + 3;
        if at > 0 && (bytes[at - 1].is_alphanumeric() || bytes[at - 1] == '_') {
            continue;
        }
        let name: String = bytes[at + 3..].iter().take_while(|c| c.is_alphanumeric() || **c == '_').collect();
        if name.is_empty() {
            continue;
        }
        // the attributes and doc lines before the fn: back to the previous item end (`}` or `;`) in the cleaned text, doc comments are blanked
        let head: String = bytes[..at].iter().collect();
        let start = head.rfind(['}', ';']).map(|i| i + 1).unwrap_or(0);
        let command = head[start..].contains("#[tauri::command");
        // the body: the first `{` after the signature, matched
        let Some(open_rel) = bytes[at..].iter().position(|c| *c == '{') else { continue };
        let open = at + open_rel;
        let semi = bytes[at..].iter().position(|c| *c == ';');
        if semi.is_some_and(|s| s < open_rel) {
            continue; // a declaration without a body
        }
        let (mut depth, mut end) = (0i32, open);
        for (k, c) in bytes[open..].iter().enumerate() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + k;
                        break;
                    }
                }
                _ => {}
            }
        }
        out.push(Func { name, body: bytes[open + 1..end].iter().collect(), command });
    }
    out
}

fn char_off(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map(|(i, _)| i).unwrap_or(s.len())
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The `servers_*` names that `tauri::generate_handler!` registers (`modules::servers::<name>`).
fn registered() -> BTreeSet<String> {
    let lib = blank(&read("src-tauri/src/lib.rs"));
    lib.match_indices("modules::servers::").map(|(i, m)| lib[i + m.len()..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>())
        .filter(|n| n.starts_with("servers_"))
        .collect()
}

fn servers_functions() -> Vec<Func> {
    functions(&read("src-tauri/src/modules/servers.rs"))
}

#[test]
fn the_scanner_reads_what_it_should() {
    let src = r#"
        /// docs with a { brace
        #[tauri::command(rename_all = "camelCase")]
        #[allow(clippy::too_many_arguments)]
        pub async fn servers_a(x: u8) -> Res<()> {
            // a } in a comment
            let s = "a } in a string {";
            network_allowed()?;
            Ok(())
        }

        fn helper() { let c = '}'; foo(); }

        #[tauri::command]
        pub fn servers_b() {}
    "#;
    let f = functions(src);
    let names: Vec<_> = f.iter().map(|f| (f.name.as_str(), f.command)).collect();
    assert_eq!(names, [("servers_a", true), ("helper", false), ("servers_b", true)]);
    assert!(f[0].body.contains("network_allowed()?;") && !f[0].body.contains("string"));
    assert!(f[1].body.contains("foo()"));
}

#[test]
fn the_commands_found_are_exactly_the_servers_commands_registered() {
    let found: BTreeSet<String> = servers_functions().into_iter().filter(|f| f.command).map(|f| f.name).collect();
    assert!(found.len() >= 10, "the guard no longer finds the commands: update it with the rename ({} found)", found.len());
    assert!(found.iter().all(|n| n.starts_with("servers_")), "a command of the servers module does not start with `servers_`: {found:?}");
    assert_eq!(found, registered(), "the commands of modules/servers.rs and the ones registered in lib.rs differ");
    // no other file of src-tauri declares a servers_* command (or one that could start ssh by that name)
    let mut files = Vec::new();
    rust_files(&root().join("src-tauri/src"), &mut files);
    for f in files {
        if f.ends_with("modules/servers.rs") {
            continue;
        }
        let rel = f.strip_prefix(root()).unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        for func in functions(&text).into_iter().filter(|x| x.command && x.name.starts_with("servers_")) {
            panic!("{rel} declares the command {}: servers commands belong in modules/servers.rs, where this guard reads them", func.name);
        }
    }
    for allowed in NO_NETWORK {
        assert!(found.contains(allowed), "{allowed} is on the allowlist but is not a command any more: remove it");
    }
}

#[test]
fn every_server_command_that_may_start_ssh_checks_the_jail_first() {
    for f in servers_functions().into_iter().filter(|f| f.command && !NO_NETWORK.contains(&f.name.as_str())) {
        let first = f.body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        assert_eq!(first, "network_allowed()?;", "{} must start with `network_allowed()?;` (or be added to NO_NETWORK because it never reaches ssh)", f.name);
    }
}

#[test]
fn the_allowlisted_commands_never_reach_ssh_not_even_through_a_helper() {
    let funcs = servers_functions();
    let by_name: BTreeMap<&str, &Func> = funcs.iter().map(|f| (f.name.as_str(), f)).collect();
    // the functions of the module that reach ssh: the ones that name an ssh entry point, then the ones that call those, until nothing is added
    let mut reaches: BTreeSet<&str> = funcs.iter().filter(|f| SSH_ENTRY.iter().any(|n| f.body.contains(n))).map(|f| f.name.as_str()).collect();
    loop {
        let before = reaches.len();
        for f in &funcs {
            if reaches.contains(f.name.as_str()) {
                continue;
            }
            if reaches.iter().any(|r| calls(&f.body, r)) {
                reaches.insert(&f.name);
            }
        }
        if reaches.len() == before {
            break;
        }
    }
    assert!(reaches.contains("servers_probe") && reaches.contains("servers_clone"), "the scan no longer sees which functions reach ssh: {reaches:?}");
    for name in NO_NETWORK {
        let f = by_name.get(name).unwrap_or_else(|| panic!("{name} not found"));
        for n in SSH_ENTRY {
            assert!(!f.body.contains(n), "{name} is on the no-network allowlist but uses `{n}`");
        }
        for r in &reaches {
            assert!(!calls(&f.body, r), "{name} is on the no-network allowlist but calls `{r}`, which reaches ssh");
        }
    }
}

/// Whether `body` calls the function `name` (`name(` as a whole word).
fn calls(body: &str, name: &str) -> bool {
    body.match_indices(name).any(|(i, _)| {
        let before = body[..i].chars().next_back();
        let after = body[i + name.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && after == Some('(')
    })
}
