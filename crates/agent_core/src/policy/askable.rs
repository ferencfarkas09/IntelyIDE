//! "Ask more, block less": the patterns of "Allow like this for this session".
//!
//! A pattern is derived by the policy from the ANALYSED call, never from a tool input, and a later call is lifted by a "like this" grant only
//! when the pattern derived from it in the same way is covered (`LikePattern::covers`: same kind, same head words, same role, and its folder
//! inside the granted one). Grants are consulted only where an Ask or an Automatic refusal is produced, after every hard stop, so a pattern can
//! never reach a tier-1 rule; this module only decides what "alike" means, and refuses to derive a pattern where "alike" cannot be said
//! safely (a shell or interpreter body, inline code, a command that cannot be judged, an upload, several main commands, a path that is not
//! plain text).

use std::path::{Path, PathBuf};

use super::autoallow::outside_paths;
use super::confirm::LikePattern;
use super::hardstop::{Analysis, LockOp};
use super::paths::{canonical_lossy, resolve, Jail};
use super::shellparse::Word;

/// Programs that never head a pattern: shells, wrappers that run another command, programs that run a command somewhere else, and `eval`.
const NEVER_HEAD: &[&str] = &[
    "sh", "bash", "zsh", "dash", "ksh", "ash", "mksh", "fish", "csh", "tcsh", "su", "sudo", "doas", "env", "xargs", "parallel", "nohup", "time", "timeout",
    "nice", "ionice", "exec", "command", "builtin", "source", ".", "eval", "watch", "script", "ssh", "scp", "sftp", "tmux", "screen", "at", "batch", "crontab",
    "limactl", "orb", "multipass", "lldb", "gdb", "osascript", "expect", "tclsh", "awk", "gawk", "mawk", "nawk", "op", "doppler", "dotenvx", "dotenv",
    "mise", "rtx", "asdf", "volta", "fnm", "rbenv", "pyenv", "devbox", "pipenv", "pdm", "rye", "hatch",
];

/// Interpreters: the head is the interpreter and the canonical path of the script it runs (never the interpreter alone).
const INTERPRETERS: &[&str] = &["node", "nodejs", "python", "python3", "python2", "ruby", "perl", "php", "tsx", "ts-node", "lua"];

/// Programs whose first plain word is a subcommand that belongs to the head (`git restore`, `cargo test`, `docker compose`).
const WITH_SUBCOMMAND: &[&str] = &[
    "git", "npm", "pnpm", "yarn", "bun", "deno", "cargo", "go", "docker", "docker-compose", "podman", "kubectl", "gh", "xcrun", "adb", "brew", "pip", "pip3", "uv",
    "poetry", "make", "swift", "flutter", "dart", "dotnet", "npx", "pnpx", "bunx", "mvn", "gradle", "bundle", "composer", "expo", "eas", "firebase", "vercel",
    "supabase", "terraform", "aws", "gcloud", "az", "rails", "rake", "pod", "fastlane", "simctl", "launchctl", "systemctl", "pm2", "turbo", "nx", "lerna",
];

/// Subcommands that name a script, a package or a second verb: the next plain word belongs to the head too (`npm run test`, `npx vitest`,
/// `docker compose up`, `xcrun simctl boot`).
fn takes_second(program: &str, sub: &str) -> bool {
    match program {
        "npm" | "pnpm" | "yarn" | "bun" => matches!(sub, "run" | "run-script" | "exec" | "dlx" | "x" | "create"),
        "deno" => matches!(sub, "task" | "run"),
        "docker" | "podman" => matches!(sub, "compose" | "container" | "image" | "volume" | "network" | "system" | "buildx"),
        "xcrun" | "gh" | "kubectl" | "aws" | "gcloud" | "az" | "firebase" | "supabase" | "eas" => true,
        _ => false,
    }
}

/// A subcommand that runs an arbitrary command or program the head does not show: such a call has no pattern (`docker run`, `kubectl exec`).
fn opaque_sub(program: &str, sub: &str) -> bool {
    match program {
        "docker" | "podman" => matches!(sub, "run" | "exec" | "cp" | "start" | "create"),
        "kubectl" => matches!(sub, "exec" | "run" | "cp" | "debug" | "attach"),
        "cargo" => matches!(sub, "script"),
        "gh" => matches!(sub, "api" | "extension"),
        _ => false,
    }
}

/// Commands that may follow the main command in a pipe without changing what it is (they only read their input).
const FILTERS: &[&str] = &["grep", "egrep", "fgrep", "rg", "head", "tail", "wc", "sort", "uniq", "cut", "tr", "cat", "less", "more", "column", "nl", "tee"];

/// A word that may be part of a head: plain ASCII text without a folder separator, glob, variable or space.
fn plain(w: &Word) -> bool {
    !w.dynamic && !w.glob && !w.eq && !w.text.is_empty() && w.text.is_ascii() && !w.text.contains('/') && w.text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '@' | '+' | '='))
}

/// An interpreter variable whose value names a file or a loader (`NODE_OPTIONS=--require=./x.js`, `PYTHONPATH=.`, `TMPDIR=/x`): the pattern would pin
/// the spelling of the value, not what the file holds, and the file can change after the yes. Such a call is asked once, never "like this".
fn env_value_loads_file(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    l.contains(['/', '\\', '~', ':'])
        || l == "."
        || l == ".."
        || l.starts_with("..")
        || [
            ".js", ".mjs", ".cjs", ".ts", ".py", ".so", ".dylib", ".rb", ".pl", ".jar",
        ]
        .iter()
        .any(|e| l.contains(e))
        || ["require", "import", "loader", "preload", "-r "]
            .iter()
            .any(|k| l.contains(k))
}

/// `NAME=value` at the start of a command, `NAME` in upper case.
fn assignment(w: &Word) -> Option<(&str, &str)> {
    let (n, v) = w.text.split_once('=')?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') && !n.starts_with(|c: char| c.is_ascii_digit())).then_some((n, v))
}

/// The head of one simple command (assignments first, then the program and its subcommands), or `None` when it cannot head a pattern.
fn head_of(words: &[Word], assigns: &[(String, Word)], cwd: &Path, jail: &Jail, env: &mut Vec<String>, overrides: &[String]) -> Option<Vec<String>> {
    // an interpreter variable in front of the command is part of the pattern with its exact value; any other assignment is not "alike"
    for (n, v) in assigns {
        let upper = n.to_ascii_uppercase();
        if v.dynamic
            || !v.text.is_ascii()
            || !overrides.contains(&upper)
            || env_value_loads_file(&v.text)
        {
            return None;
        }
        env.push(format!("env:{upper}={}", v.text));
    }
    let mut i = 0;
    while let Some(w) = words.get(i) {
        match assignment(w) {
            Some((n, v)) => {
                if w.dynamic || !w.text.is_ascii() {
                    return None;
                }
                if !overrides.iter().any(|o| o == n) || env_value_loads_file(v) {
                    return None;
                }
                env.push(format!("env:{n}={v}"));
                i += 1;
            }
            None => break,
        }
    }
    let program = words.get(i)?;
    if !plain(program) || program.text.contains('=') || program.text.starts_with('-') {
        return None;
    }
    let name = program.text.as_str();
    if NEVER_HEAD.contains(&name) {
        return None;
    }
    let rest = &words[i + 1..];
    let first_plain = rest.first();
    if INTERPRETERS.contains(&name) || name.starts_with("python3.") {
        // the interpreter and the script it runs, by its canonical path inside the run's folders, or a module (`python3 -m pytest`); no other
        // option before it, no inline code; the options after it are part of the pattern
        let script = first_plain?;
        let (mut head, after) = if script.text == "-m" && name.starts_with("python") {
            // a module is code nobody names by a path here (`mymod` may be a file of the project, edited after the yes and never scanned): no
            // pattern, the call is asked once
            return None;
        } else {
            if script.dynamic || script.glob || script.text.starts_with('-') || !script.text.is_ascii() {
                return None;
            }
            let real = canonical_lossy(&resolve(cwd, &script.text, jail.home.as_deref()));
            if !real.is_file() || !jail.contains(&real) {
                return None;
            }
            (vec![name.to_string(), real.to_string_lossy().into_owned()], 1)
        };
        for w in &rest[after..] {
            if w.text.starts_with('-') && w.text != "-" {
                if w.dynamic || w.glob || !w.text.is_ascii() {
                    return None;
                }
                head.push(w.text.clone());
            }
        }
        return Some(head);
    }
    // an option that runs another program, writes a file or names an editor or pager: never alike (`rg --pre cmd`, `git diff --ext-diff`,
    // `find -exec`, `--output=`)
    if super::session_allow::refused_option(&words[i..]) || (name == "find" && rest.iter().any(|w| matches!(w.text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir" | "-delete"))) {
        return None;
    }
    let mut head = vec![name.to_string()];
    let mut subs = 0;
    if WITH_SUBCOMMAND.contains(&name) {
        // an option before the subcommand (`git -c x status`, `npm --prefix x run`) changes what the subcommand is: never alike
        if first_plain.is_some_and(|w| w.text.starts_with('-')) {
            return None;
        }
        if let Some(sub) = first_plain {
            if !plain(sub) || opaque_sub(name, &sub.text) {
                return None;
            }
            head.push(sub.text.clone());
            subs = 1;
            if takes_second(name, &sub.text) {
                if let Some(second) = rest.get(1).filter(|w| !w.text.starts_with('-')) {
                    if !plain(second) {
                        return None;
                    }
                    head.push(second.text.clone());
                    subs = 2;
                }
            }
        }
    }
    // every option is part of the pattern, as written and in order: "alike" is the same program, subcommand and options on other files
    // (`rg -n` covers `rg -n x src` and `rg -n y lib`, never `rg -n --pre cmd`). An option's value that is a separate word is an operand.
    for w in &rest[subs..] {
        if w.text.starts_with('-') && w.text != "-" {
            if w.dynamic || w.glob || !w.text.is_ascii() {
                return None;
            }
            head.push(w.text.clone());
        }
    }
    Some(head)
}

/// `scheme://authority` of a network operand, lower case (a path or query is not part of "alike"); the operand itself otherwise.
fn net_key(text: &str) -> String {
    match text.split_once("://") {
        Some((scheme, rest)) => format!("net:{}://{}", scheme.to_ascii_lowercase(), rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase()),
        None => format!("net:{}", text.to_ascii_lowercase()),
    }
}

/// The folder part of a pattern for paths outside the run's folders: the folder of the first one (the path itself when it is a folder), when
/// every other one lies inside it and it is a folder a pattern may name (`Jail::like_dir_ok`).
pub fn outside_dir(paths: &[PathBuf], jail: &Jail) -> Option<PathBuf> {
    let first = canonical_lossy(paths.first()?);
    let dir = if first.is_dir() { first } else { first.parent()?.to_path_buf() };
    (paths.iter().all(|p| canonical_lossy(p).starts_with(&dir)) && jail.like_dir_ok(&dir)).then_some(dir)
}

/// The pattern of a shell command (kind `exec`), or `None` when "alike" cannot be said safely. `role` is the asking agent's role.
pub fn exec_like(a: &Analysis, jail: &Jail, role: Option<&str>) -> Option<LikePattern> {
    if !a.issues.is_empty() || a.inline_code || a.opaque || a.stdin_expands || !a.outside_scripts.is_empty() || !a.script_risks.is_empty() || a.network.iter().any(|n| n.upload) {
        return None;
    }
    // leading literal `cd`s, one main command, then only reading filters
    let mut cwd = jail.cwd.clone();
    let mut env = Vec::new();
    let mut head: Option<Vec<String>> = None;
    for (k, words) in a.simple.iter().enumerate().filter(|(_, w)| !w.is_empty()) {
        let assigns = a.simple_assigns.get(k).map(Vec::as_slice).unwrap_or(&[]);
        let name = words[0].text.as_str();
        if head.is_none() && name == "cd" && assigns.is_empty() {
            let [_, dir] = words.as_slice() else { return None };
            if dir.dynamic || dir.glob || !dir.text.is_ascii() {
                return None;
            }
            cwd = canonical_lossy(&resolve(&cwd, &dir.text, jail.home.as_deref()));
            continue;
        }
        if head.is_none() {
            head = Some(head_of(words, assigns, &cwd, jail, &mut env, &a.env_overrides)?);
            continue;
        }
        // a filter after the main command reads its input only: no file operand (a pattern for grep, the sets of tr), never a file it
        // writes (`tee` with an operand), plain words only
        let operands = words[1..].iter().filter(|w| !w.text.starts_with('-')).count();
        let allowed = match name {
            "grep" | "egrep" | "fgrep" | "rg" => 1,
            "tr" => 2,
            _ => 0,
        };
        if !FILTERS.contains(&name) || operands > allowed || !assigns.is_empty() || words.iter().any(|w| w.dynamic || w.glob) {
            return None;
        }
    }
    let mut head = head?;
    // every variable that loads code must be one the main command set (`NODE_OPTIONS=... npm run build`)
    if a.env_overrides.iter().any(|o| !env.iter().any(|e| e.starts_with(&format!("env:{o}=")))) {
        return None;
    }
    let mut extra: Vec<String> = env;
    extra.extend(a.network.iter().map(|n| net_key(&n.text)));
    extra.sort();
    extra.dedup();
    head.extend(extra);
    let outside = outside_paths(a, jail);
    let dir = if outside.is_empty() { jail.root_of(&cwd).map(Path::to_path_buf).or_else(|| jail.like_dir_ok(&cwd).then(|| cwd.clone()))? } else { outside_dir(&outside, jail)? };
    Some(LikePattern { kind: "exec".into(), head, dir: Some(dir.to_string_lossy().into_owned()), role: role.map(str::to_string) })
}

/// The pattern of a lockfile that is deleted or restored: the program and the lockfile's name, in the run folder that holds it. One lockfile
/// per pattern; several in one command are asked once.
pub fn lockfile_like(ops: &[LockOp], jail: &Jail, role: Option<&str>) -> Option<LikePattern> {
    let [op] = ops else { return None };
    let root = jail.root_of(&op.path)?;
    let mut head: Vec<String> = op.program.split(' ').map(str::to_string).collect();
    head.push(op.path.file_name()?.to_string_lossy().into_owned());
    Some(LikePattern { kind: "lockfile".into(), head, dir: Some(root.to_string_lossy().into_owned()), role: role.map(str::to_string) })
}

/// The pattern of a file tool outside the run's folders: `read` (Read, Glob, Grep, LS) or `write` (Edit, Write, MultiEdit, NotebookEdit)
/// in the folder of the paths.
pub fn file_like(write: bool, paths: &[PathBuf], jail: &Jail, role: Option<&str>) -> Option<LikePattern> {
    let dir = outside_dir(paths, jail)?;
    Some(LikePattern { kind: if write { "write" } else { "read" }.into(), head: Vec::new(), dir: Some(dir.to_string_lossy().into_owned()), role: role.map(str::to_string) })
}

/// The pattern of a web fetch: scheme, host and port.
pub fn net_like(url: &str, role: Option<&str>) -> LikePattern {
    LikePattern { kind: "net".into(), head: vec![net_key(url)], dir: None, role: role.map(str::to_string) }
}

/// The pattern of a tool (kind `tool`) or a sub-agent type (kind `subagent`).
pub fn name_like(kind: &str, name: &str, role: Option<&str>) -> LikePattern {
    LikePattern { kind: kind.into(), head: vec![name.to_string()], dir: None, role: role.map(str::to_string) }
}

/// Whether the text of a command names a secret-looking or never-read file anywhere (an operand, the value of an option such as `@.env` or
/// `--post-file=.env`, a word inside a substitution or a script body), or the word `.env` at all. Such a command is never put on a card and
/// never lifted by "like this" or "Allow everything": a secret file sent to the network is a hard limit, and the shell cannot be asked about a
/// file (the 1.15 rule). Judged by spelling, on purpose wider than the analyser.
pub fn mentions_secret(raw: &str, jail: &Jail) -> bool {
    if raw.to_ascii_lowercase().contains(".env") {
        return true;
    }
    raw.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '/' | '~' | '-' | '+' | '%')))
        .filter(|t| t.len() > 1)
        .any(|t| {
            let p = jail.resolve(t);
            jail.never_read_reason(&p).is_some() || super::paths::never_read_reason(Path::new(t)).is_some()
        })
}
