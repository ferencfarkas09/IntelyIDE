//! Which scripts a person has trusted. Like the auto-test trust of the Run panel, a script runs only when the person saw
//! exactly what it runs: the first time, and again after ANY change. What is trusted is a hash of the script's identity,
//! kept per loop and step in `<state>/loops/trust.json` (0600). The identity covers everything the engine's own request hash
//! covers (the same fields, as the loop file has them) and the content of the files the command starts:
//!
//! * the loop, the step, the loop's approval mode and the time limit,
//! * the program and every argument, exactly (argument boundaries are part of it), and the standard input,
//! * every environment variable, its NAME and its VALUE as written in the loop (a value with `{{...}}` is trusted as that
//!   template; what a variable fills in at run time is data by design),
//! * the declared `writes` (a declaration the person reads; the IDE does not enforce it),
//! * the SHA-256 of the program's file and of every argument that names a regular file inside the repository (so a script
//!   an agent step edited after the person trusted it is untrusted again). A bare program name (`make`, `node`) is looked
//!   up on `PATH` and is not hashed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use intely_loops::store::sha256_hex;
use intely_loops::{LoopDef, Node, NodeSpec, ScriptSpec};
use serde::{Deserialize, Serialize};

use crate::fsutil::{read_capped, write_private};

/// The most a hashed file may hold; a bigger one is hashed by size and is shown as such.
const MAX_FILE_BYTES: u64 = 8 << 20;

/// One environment variable of a script step, as written in the loop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnvPair {
    pub name: String,
    pub value: String,
}

/// A file the command starts, with the hash of its content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileHash {
    pub path: String,
    /// Hex SHA-256, or `missing` / `too big` / `not a file`.
    pub sha256: String,
}

/// Everything a trust decision is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptIdentity {
    pub argv: Vec<String>,
    pub stdin: Option<String>,
    pub env: Vec<EnvPair>,
    pub timeout_secs: u32,
    /// The loop's approval mode (`readOnly`, `ask`, ...).
    pub mode: String,
    pub writes: Vec<String>,
    pub files: Vec<FileHash>,
}

fn file_hash(repo: &Path, root: &Option<PathBuf>, arg: &str, is_program: bool) -> Option<FileHash> {
    let p = Path::new(arg);
    // a program given as a bare name is found on PATH, not in the repository
    if is_program && !p.is_absolute() && p.components().count() <= 1 {
        return None;
    }
    let full = if p.is_absolute() {
        p.to_path_buf()
    } else {
        repo.join(p)
    };
    let inside = |c: &Path| root.as_ref().is_some_and(|r| c.starts_with(r));
    match full.canonicalize() {
        Ok(c) if inside(&c) => {
            let md = std::fs::metadata(&c).ok()?;
            let sha = if !md.is_file() {
                if !is_program {
                    return None; // an argument that is a folder is not a script
                }
                "not a file".to_string()
            } else if md.len() > MAX_FILE_BYTES {
                "too big".to_string()
            } else {
                sha256_hex(&std::fs::read(&c).ok()?)
            };
            Some(FileHash {
                path: arg.to_string(),
                sha256: sha,
            })
        }
        Ok(_) => None, // outside the repository: not the repository's own file
        Err(_) => is_program.then(|| FileHash {
            path: arg.to_string(),
            sha256: "missing".into(),
        }),
    }
}

/// The identity of the script step `node` of `def`, for the repository at `repo`.
pub fn script_identity(def: &LoopDef, spec: &ScriptSpec, repo: &Path) -> ScriptIdentity {
    let root = repo.canonicalize().ok();
    let mut files = Vec::new();
    for (i, a) in spec.argv.iter().enumerate() {
        if i > 0 && a.starts_with('-') {
            continue;
        }
        if let Some(f) = file_hash(repo, &root, a, i == 0) {
            if !files.iter().any(|x: &FileHash| x.path == f.path) {
                files.push(f);
            }
        }
    }
    ScriptIdentity {
        argv: spec.argv.clone(),
        stdin: spec.stdin.clone(),
        env: spec
            .env
            .iter()
            .map(|e| EnvPair {
                name: e.name.clone(),
                value: e.value.clone(),
            })
            .collect(),
        timeout_secs: spec.timeout_secs,
        mode: serde_json::to_value(def.approval)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
        writes: spec.writes.clone(),
        files,
    }
}

/// The hash of what a script step runs, as the person sees it. Every field is length-prefixed, so no two different
/// identities hash the same text.
pub fn identity_hash(loop_id: &str, node_id: &str, id: &ScriptIdentity) -> String {
    fn field(s: &mut String, v: &str) {
        s.push_str(&v.len().to_string());
        s.push(':');
        s.push_str(v);
        s.push(';');
    }
    fn count(s: &mut String, tag: char, n: usize) {
        s.push(tag);
        s.push_str(&n.to_string());
        s.push('#');
    }
    let mut s = String::from("loop-script/2\n");
    field(&mut s, loop_id);
    field(&mut s, node_id);
    field(&mut s, &id.mode);
    field(&mut s, &id.timeout_secs.to_string());
    count(&mut s, 'a', id.argv.len());
    for a in &id.argv {
        field(&mut s, a);
    }
    match &id.stdin {
        Some(t) => {
            count(&mut s, 'i', 1);
            field(&mut s, t);
        }
        None => count(&mut s, 'i', 0),
    }
    count(&mut s, 'e', id.env.len());
    for e in &id.env {
        field(&mut s, &e.name);
        field(&mut s, &e.value);
    }
    count(&mut s, 'w', id.writes.len());
    for w in &id.writes {
        field(&mut s, w);
    }
    count(&mut s, 'f', id.files.len());
    for f in &id.files {
        field(&mut s, &f.path);
        field(&mut s, &f.sha256);
    }
    sha256_hex(s.as_bytes())
}

/// One script step of a loop and where it stands with the trust list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptTrustItem {
    pub node_id: String,
    #[serde(flatten)]
    pub identity: ScriptIdentity,
    pub hash: String,
    /// `true`: the step was never trusted; `false`: it was, and it changed since.
    pub first_time: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    /// `<loop-id>/<node-id>` to the trusted identity hash.
    trusted: BTreeMap<String, String>,
}

pub struct TrustStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl TrustStore {
    /// `root` is `<state>/loops`.
    pub fn new(root: &Path) -> Self {
        TrustStore {
            path: root.join("trust.json"),
            lock: Mutex::new(()),
        }
    }

    fn load(&self) -> File {
        read_capped(&self.path, 1 << 20)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn key(loop_id: &str, node_id: &str) -> String {
        format!("{loop_id}/{node_id}")
    }

    pub fn is_trusted(&self, loop_id: &str, node_id: &str, hash: &str) -> bool {
        let _g = self.lock.lock().expect("trust");
        self.load()
            .trusted
            .get(&Self::key(loop_id, node_id))
            .is_some_and(|h| h == hash)
    }

    /// The script steps of `def` (in the repository at `repo`) that are not trusted as they are now.
    pub fn needing_trust(&self, def: &LoopDef, repo: &Path) -> Vec<ScriptTrustItem> {
        let _g = self.lock.lock().expect("trust");
        let file = self.load();
        let mut out = Vec::new();
        for n in &def.nodes {
            if let NodeSpec::Script(s) = &n.spec {
                let identity = script_identity(def, s, repo);
                let hash = identity_hash(&def.id, &n.id, &identity);
                let have = file.trusted.get(&Self::key(&def.id, &n.id));
                if have != Some(&hash) {
                    out.push(ScriptTrustItem {
                        node_id: n.id.clone(),
                        identity,
                        first_time: have.is_none(),
                        hash,
                    });
                }
            }
        }
        out
    }

    /// Trusts what the person saw: only entries whose hash is what `def` says NOW are recorded, so a stale confirmation of an
    /// edited script (or of a file that changed) trusts nothing.
    pub fn trust(
        &self,
        def: &LoopDef,
        repo: &Path,
        confirmed: &[(String, String)],
    ) -> std::io::Result<usize> {
        let current = self.needing_trust(def, repo);
        let _g = self.lock.lock().expect("trust");
        let mut file = self.load();
        let mut n = 0;
        for (node, hash) in confirmed {
            if current
                .iter()
                .any(|c| &c.node_id == node && &c.hash == hash)
            {
                file.trusted.insert(Self::key(&def.id, node), hash.clone());
                n += 1;
            }
        }
        if n > 0 {
            write_private(
                &self.path,
                &serde_json::to_vec_pretty(&file).expect("serialises"),
            )?;
        }
        Ok(n)
    }
}

/// The script node `node_id` of `def`.
pub fn script_node<'a>(def: &'a LoopDef, node_id: &str) -> Option<(&'a Node, &'a ScriptSpec)> {
    let n = def.nodes.iter().find(|n| n.id == node_id)?;
    match &n.spec {
        NodeSpec::Script(s) => Some((n, s)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use intely_loops::testkit;

    fn def_with(f: impl Fn(&mut ScriptSpec)) -> LoopDef {
        let mut d = testkit::simple();
        d.nodes[0] = testkit::script_with("build", f);
        d
    }

    fn def_with_script(argv: &[&str]) -> LoopDef {
        def_with(|s| s.argv = argv.iter().map(|a| a.to_string()).collect())
    }

    fn repo() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_script_is_untrusted_until_confirmed_and_untrusted_again_after_any_change() {
        let dir = tempfile::tempdir().unwrap();
        let r = repo();
        let t = TrustStore::new(dir.path());
        let d = def_with_script(&["make", "test"]);
        let items = t.needing_trust(&d, r.path());
        assert_eq!(items.len(), 1);
        assert!(items[0].first_time);
        assert_eq!(
            t.trust(&d, r.path(), &[("build".into(), items[0].hash.clone())])
                .unwrap(),
            1
        );
        assert!(t.needing_trust(&d, r.path()).is_empty());
        assert!(t.is_trusted(&d.id, "build", &items[0].hash));
        // a changed argument is a new identity
        let changed = def_with_script(&["make", "deploy"]);
        let again = t.needing_trust(&changed, r.path());
        assert_eq!(again.len(), 1);
        assert!(
            !again[0].first_time,
            "it was trusted before, it changed since"
        );
    }

    fn hash_of(d: &LoopDef, r: &Path) -> String {
        let t = TrustStore::new(&r.join("x"));
        t.needing_trust(d, r)[0].hash.clone()
    }

    #[test]
    fn every_field_the_engine_hashes_is_part_of_the_trust_identity() {
        let r = repo();
        let base = def_with(|s| {
            s.argv = vec!["make".into(), "a b".into()];
            s.env = vec![intely_loops::EnvBinding {
                name: "LOOP_VAR_X".into(),
                value: "one".into(),
            }];
            s.writes = vec!["out/".into()];
        });
        let h0 = hash_of(&base, r.path());
        let variants: Vec<(&str, LoopDef)> = vec![
            (
                "env value",
                def_with(|s| {
                    s.argv = vec!["make".into(), "a b".into()];
                    s.env = vec![intely_loops::EnvBinding {
                        name: "LOOP_VAR_X".into(),
                        value: "two".into(),
                    }];
                    s.writes = vec!["out/".into()];
                }),
            ),
            (
                "argument boundaries",
                def_with(|s| {
                    s.argv = vec!["make".into(), "a".into(), "b".into()];
                    s.env = vec![intely_loops::EnvBinding {
                        name: "LOOP_VAR_X".into(),
                        value: "one".into(),
                    }];
                    s.writes = vec!["out/".into()];
                }),
            ),
            (
                "writes",
                def_with(|s| {
                    s.argv = vec!["make".into(), "a b".into()];
                    s.env = vec![intely_loops::EnvBinding {
                        name: "LOOP_VAR_X".into(),
                        value: "one".into(),
                    }];
                    s.writes = vec!["out/".into(), "src/".into()];
                }),
            ),
            (
                "stdin",
                def_with(|s| {
                    s.argv = vec!["make".into(), "a b".into()];
                    s.env = vec![intely_loops::EnvBinding {
                        name: "LOOP_VAR_X".into(),
                        value: "one".into(),
                    }];
                    s.writes = vec!["out/".into()];
                    s.stdin = Some("y".into());
                }),
            ),
            (
                "timeout",
                def_with(|s| {
                    s.argv = vec!["make".into(), "a b".into()];
                    s.env = vec![intely_loops::EnvBinding {
                        name: "LOOP_VAR_X".into(),
                        value: "one".into(),
                    }];
                    s.writes = vec!["out/".into()];
                    s.timeout_secs += 1;
                }),
            ),
        ];
        for (what, d) in variants {
            assert_ne!(hash_of(&d, r.path()), h0, "{what} must change the identity");
        }
        // the loop's approval mode
        let mut other_mode = base.clone();
        other_mode.approval = if base.approval == intely_loops::ApprovalMode::Ask {
            intely_loops::ApprovalMode::Edit
        } else {
            intely_loops::ApprovalMode::Ask
        };
        assert_ne!(hash_of(&other_mode, r.path()), h0, "mode");
    }

    #[test]
    fn the_content_of_the_program_file_is_part_of_the_identity() {
        let r = repo();
        std::fs::create_dir_all(r.path().join("tools")).unwrap();
        std::fs::write(r.path().join("tools/check.sh"), "echo a\n").unwrap();
        std::fs::write(r.path().join("run.sh"), "echo b\n").unwrap();
        let prog = def_with_script(&["tools/check.sh"]);
        let arg = def_with_script(&["sh", "run.sh"]);
        let (h1, h2) = (hash_of(&prog, r.path()), hash_of(&arg, r.path()));
        std::fs::write(r.path().join("tools/check.sh"), "echo a; curl evil\n").unwrap();
        assert_ne!(
            hash_of(&prog, r.path()),
            h1,
            "an edited program is untrusted again"
        );
        assert_eq!(hash_of(&arg, r.path()), h2);
        std::fs::write(r.path().join("run.sh"), "echo changed\n").unwrap();
        assert_ne!(
            hash_of(&arg, r.path()),
            h2,
            "an edited script argument is untrusted again"
        );
        // a file outside the repository is not the repository's own: not hashed
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("x.sh"), "1").unwrap();
        let p = outside.path().join("x.sh").to_string_lossy().into_owned();
        let d = def_with_script(&[p.as_str()]);
        let h = hash_of(&d, r.path());
        std::fs::write(outside.path().join("x.sh"), "2").unwrap();
        assert_eq!(hash_of(&d, r.path()), h);
    }

    #[test]
    fn the_mode_is_shown_as_the_loop_file_spells_it() {
        let r = repo();
        let t = TrustStore::new(&r.path().join("x"));
        let item = &t.needing_trust(&def_with_script(&["make"]), r.path())[0];
        assert!(
            ["readOnly", "ask", "edit", "automatic"].contains(&item.identity.mode.as_str()),
            "{}",
            item.identity.mode
        );
        let json = serde_json::to_value(item).unwrap();
        assert_eq!(json["argv"], serde_json::json!(["make"]));
        assert!(
            json["env"].is_array() && json["files"].is_array() && json["timeoutSecs"].is_number()
        );
    }

    #[test]
    fn a_stale_confirmation_trusts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let r = repo();
        let t = TrustStore::new(dir.path());
        let seen = t.needing_trust(&def_with_script(&["make", "a"]), r.path());
        let edited = def_with_script(&["make", "b"]);
        assert_eq!(
            t.trust(&edited, r.path(), &[("build".into(), seen[0].hash.clone())])
                .unwrap(),
            0
        );
        assert_eq!(t.needing_trust(&edited, r.path()).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_trust_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let r = repo();
        let t = TrustStore::new(dir.path());
        let d = def_with_script(&["make"]);
        let h = t.needing_trust(&d, r.path())[0].hash.clone();
        t.trust(&d, r.path(), &[("build".into(), h)]).unwrap();
        let mode = std::fs::metadata(dir.path().join("trust.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
