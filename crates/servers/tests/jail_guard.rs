//! Static guard: every `servers_*` Tauri command that is not on the allowlist must call `network_allowed()` before it does anything,
//! because a jail (INTELY_READONLY / INTELY_E2E) allows no connection to a server. A new command fails this test until it either
//! calls the check or is added to the allowlist below on purpose (it must then never start `ssh`).

use std::path::Path;

/// Commands that never start ssh: they only read or write the local settings list, or print a command for the user's own terminal.
const NO_NETWORK: [&str; 5] = [
    "servers_list",
    "servers_save",
    "servers_remove",
    "servers_ssh_command",
    "servers_set_repo_path",
];

fn commands(src: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find("#[tauri::command]") {
        rest = &rest[i + "#[tauri::command]".len()..];
        let end = rest.find("#[tauri::command]").unwrap_or(rest.len());
        let item = &rest[..end];
        let Some(f) = item.find("fn ") else { continue };
        let name: String = item[f + 3..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let Some(open) = item.find(")") else { continue };
        let body = item[open..]
            .find('{')
            .map(|b| &item[open + b + 1..])
            .unwrap_or("");
        out.push((name, body.to_string()));
    }
    out
}

#[test]
fn every_server_command_that_may_start_ssh_checks_the_jail_first() {
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/src/modules/servers.rs"),
    )
    .unwrap();
    let all = commands(&src);
    let servers: Vec<_> = all
        .iter()
        .filter(|(n, _)| n.starts_with("servers_"))
        .collect();
    assert!(
        servers.len() >= 10,
        "the guard no longer finds the commands: update it with the rename ({} found)",
        servers.len()
    );
    for allowed in NO_NETWORK {
        assert!(
            servers.iter().any(|(n, _)| n == allowed),
            "{allowed} is on the allowlist but is not a command any more: remove it"
        );
    }
    for (name, body) in servers {
        if NO_NETWORK.contains(&name.as_str()) {
            continue;
        }
        let first = body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("//"))
            .unwrap_or("");
        assert_eq!(first, "network_allowed()?;", "{name} must start with `network_allowed()?;` (or be added to NO_NETWORK because it never starts ssh)");
    }
}

#[test]
fn the_allowlisted_commands_do_not_start_ssh() {
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/src/modules/servers.rs"),
    )
    .unwrap();
    for (name, body) in commands(&src)
        .into_iter()
        .filter(|(n, _)| NO_NETWORK.contains(&n.as_str()))
    {
        for needle in [
            ".ssh()",
            "probe(",
            "exec(",
            "exec_with(",
            "push_tar(",
            "clone_repo_at(",
            "find_repos(",
        ] {
            assert!(
                !body.contains(needle),
                "{name} is on the no-network allowlist but uses `{needle}`"
            );
        }
    }
}
