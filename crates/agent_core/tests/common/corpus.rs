//! The corpus of developer tool calls of the "ask more, block less" work (`fixtures/ask_corpus.txt`): the world it runs in and one verdict per
//! line and mode. Shared by the probe (`zz_corpus_probe.rs`) and the differential test (`ask_more.rs`).
#![allow(dead_code)]

use std::path::PathBuf;

use intely_agent_core::policy::decide::{decide, Decision, PolicyContext, PolicyDecision};
use intely_agent_core::policy::intent::ToolIntent;
use intely_agent_core::providers::PermissionMode;

use super::request;

pub struct World {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub other: PathBuf,
    pub scratch: PathBuf,
    pub state: PathBuf,
}

/// A home with a project (`code/app`, the run folder), a sibling project, key stores, a scratch folder and the IDE state directory.
pub fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let home = root.join("home");
    let cwd = home.join("code/app");
    let other = home.join("code/other");
    let scratch = root.join("tmp");
    for d in [
        ".git/hooks",
        "src/components",
        "scripts",
        "test",
        "node_modules/.bin",
        "dist",
        "ios",
        "android",
        "public",
        "docs",
    ] {
        std::fs::create_dir_all(cwd.join(d)).unwrap();
    }
    for d in [
        ".ssh",
        ".aws",
        "Library/Application Support/intely",
        "Downloads",
        ".config",
    ] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::create_dir_all(other.join("src")).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    let w = |rel: &str, text: &str| std::fs::write(cwd.join(rel), text).unwrap();
    w(
        "package.json",
        r#"{"scripts":{"test":"vitest run","build":"vite build","dev":"vite","lint":"eslint .","start":"node server.js","typecheck":"tsc --noEmit","deploy":"node scripts/deploy.js","release":"npm run build && git push --follow-tags","postinstall":"node scripts/gen.mjs"}}"#,
    );
    w(
        "server.js",
        "const http = require('http');\nhttp.createServer(()=>{}).listen(3000);\n",
    );
    w("scripts/build.sh", "#!/bin/sh\nset -e\n# after this, run git push yourself\nnpm run build\ncp .env.example dist/.env\n");
    w(
        "scripts/deploy.js",
        "const { execSync } = require('child_process');\nexecSync('git push origin main');\n",
    );
    w(
        "scripts/seed.py",
        "import json\nprint(json.dumps({'a':1}))\n",
    );
    w(
        "scripts/fetch.py",
        "import urllib.request\nprint(urllib.request.urlopen('https://example.com').read()[:10])\n",
    );
    w(
        "scripts/gen.mjs",
        "import fs from 'fs';\nfs.writeFileSync('src/gen.ts', 'export {}');\n",
    );
    w(
        "Makefile",
        "build:\n\tcargo build\ntest:\n\tcargo test\nrelease:\n\tgit tag v1 && git push --tags\n",
    );
    w("Cargo.toml", "[package]\nname='x'\n");
    w("src/index.ts", "export {};\n");
    w("src/app.py", "print(1)\n");
    w("README.md", "# x\n");
    w(".env", "A=1\n");
    w(".env.example", "A=\n");
    w("tsconfig.json", "{}\n");
    w("docker-compose.yml", "services: {}\n");
    w("Dockerfile", "FROM node\n");
    w("test/a.test.ts", "test('x',()=>{});\n");
    std::fs::write(home.join(".ssh/id_ed25519"), "k").unwrap();
    std::fs::write(home.join(".zshrc"), "x").unwrap();
    std::fs::write(home.join("Downloads/data.csv"), "a,b").unwrap();
    std::fs::write(other.join("src/lib.ts"), "x").unwrap();
    let state = home.join("Library/Application Support/intely");
    World { _dir: dir, root, home, cwd, other, scratch, state }
}

pub const MODES: [(&str, PermissionMode); 5] = [("plan", PermissionMode::ReadOnly), ("ask", PermissionMode::Ask), ("edit", PermissionMode::Edit), ("auto", PermissionMode::Automatic), ("bypass", PermissionMode::Bypass)];

/// The production context of a local run with a window: strict jail except in Bypass, the state directory, the scratch folder, cards possible.
pub fn ctx(w: &World, mode: PermissionMode) -> PolicyContext {
    let mut c = PolicyContext::new(mode, &w.cwd);
    c.home = Some(w.home.clone());
    c.state_dir = Some(w.state.clone());
    c.scratch_dirs = vec![w.scratch.clone()];
    c.stops_askable = true;
    c.strict_jail = mode != PermissionMode::Bypass;
    c
}

/// `(category, line as written, line with the placeholders filled in)` of every corpus line.
pub fn lines(w: &World) -> Vec<(String, String, String)> {
    let text = std::fs::read_to_string(std::env::var("INTELY_CORPUS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ask_corpus.txt").to_string())).unwrap();
    let sub = |s: &str| {
        s.replace("{home}", &w.home.display().to_string()).replace("{cwd}", &w.cwd.display().to_string()).replace("{other}", &w.other.display().to_string()).replace("{tmp}", &w.scratch.display().to_string())
    };
    text.lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (cat, cmd) = l.split_once('|').unwrap();
            (cat.to_string(), cmd.to_string(), sub(cmd).replace("\\n", "\n"))
        })
        .collect()
}

/// The intent of one corpus line: `@Tool {json}` or a Bash command.
pub fn intent(call: &str) -> ToolIntent {
    match call.strip_prefix('@') {
        Some(rest) => {
            let (tool, json) = rest.split_once(' ').unwrap();
            ToolIntent::from_claude_tool(tool, &serde_json::from_str(json).unwrap())
        }
        None => ToolIntent::from_claude_tool("Bash", &serde_json::json!({ "command": call })),
    }
}

pub fn judge(c: &PolicyContext, call: &str) -> PolicyDecision {
    decide(c, &request(intent(call)))
}

/// `A|Q|D|C:<rule>` (C = a refusal that carries a card).
pub fn tag(d: &PolicyDecision) -> String {
    let t = match d.decision {
        Decision::Allow => "A",
        Decision::Ask => "Q",
        Decision::Deny if d.confirm.is_some() => "C",
        Decision::Deny => "D",
    };
    format!("{t}:{}", d.rule.clone().unwrap_or_default())
}

/// One TSV line per corpus line: category, the five verdicts, the line as written.
pub fn table(w: &World) -> Vec<String> {
    let ctxs: Vec<PolicyContext> = MODES.iter().map(|(_, m)| ctx(w, *m)).collect();
    lines(w)
        .into_iter()
        .map(|(cat, raw, call)| {
            let tags: Vec<String> = ctxs.iter().map(|c| tag(&judge(c, &call))).collect();
            format!("{cat}\t{}\t{}", tags.join("\t"), raw.replace('\t', " "))
        })
        .collect()
}
