//! Which scripts a person has trusted. Like the auto-test trust of the Run panel, a script runs only when the person saw
//! exactly what it runs: the first time, and again after ANY change of the program, its arguments, its input, the names of
//! its environment variables or its time limit. What is trusted is a hash of that identity, kept per loop and step in
//! `<state>/loops/trust.json` (0600). Values that come from variables are not part of the identity (they are data by design).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use intely_loops::store::sha256_hex;
use intely_loops::{LoopDef, NodeSpec};
use serde::{Deserialize, Serialize};

use crate::fsutil::{read_capped, write_private};

/// The hash of what a script step runs, as the person sees it.
pub fn identity_hash(
    loop_id: &str,
    node_id: &str,
    argv: &[String],
    stdin: Option<&str>,
    env_names: &[String],
    timeout_secs: u32,
) -> String {
    let mut s = format!("loop-script/1\0{loop_id}\0{node_id}\0{timeout_secs}\0");
    for a in argv {
        s.push_str(a);
        s.push('\0');
    }
    s.push('\x01');
    s.push_str(stdin.unwrap_or(""));
    s.push('\x01');
    for n in env_names {
        s.push_str(n);
        s.push('\0');
    }
    sha256_hex(s.as_bytes())
}

/// One script step of a loop and where it stands with the trust list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptTrustItem {
    pub node_id: String,
    pub argv: Vec<String>,
    pub stdin: Option<String>,
    pub env_names: Vec<String>,
    pub timeout_secs: u32,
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

    /// The script steps of `def` that are not trusted as they are now.
    pub fn needing_trust(&self, def: &LoopDef) -> Vec<ScriptTrustItem> {
        let _g = self.lock.lock().expect("trust");
        let file = self.load();
        let mut out = Vec::new();
        for n in &def.nodes {
            if let NodeSpec::Script(s) = &n.spec {
                let names: Vec<String> = s.env.iter().map(|e| e.name.clone()).collect();
                let hash = identity_hash(
                    &def.id,
                    &n.id,
                    &s.argv,
                    s.stdin.as_deref(),
                    &names,
                    s.timeout_secs,
                );
                let have = file.trusted.get(&Self::key(&def.id, &n.id));
                if have != Some(&hash) {
                    out.push(ScriptTrustItem {
                        node_id: n.id.clone(),
                        argv: s.argv.clone(),
                        stdin: s.stdin.clone(),
                        env_names: names,
                        timeout_secs: s.timeout_secs,
                        first_time: have.is_none(),
                        hash,
                    });
                }
            }
        }
        out
    }

    /// Trusts what the person saw: only entries whose hash is what `def` says NOW are recorded, so a stale confirmation of an
    /// edited script trusts nothing.
    pub fn trust(&self, def: &LoopDef, confirmed: &[(String, String)]) -> std::io::Result<usize> {
        let current = self.needing_trust(def);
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

#[cfg(test)]
mod tests {
    use super::*;
    use intely_loops::testkit;

    fn def_with_script(argv: &[&str]) -> LoopDef {
        let mut d = testkit::simple();
        d.nodes[0] = testkit::script_with("build", |s| {
            s.argv = argv.iter().map(|a| a.to_string()).collect()
        });
        d
    }

    #[test]
    fn a_script_is_untrusted_until_confirmed_and_untrusted_again_after_any_change() {
        let dir = tempfile::tempdir().unwrap();
        let t = TrustStore::new(dir.path());
        let d = def_with_script(&["make", "test"]);
        let items = t.needing_trust(&d);
        assert_eq!(items.len(), 1);
        assert!(items[0].first_time);
        assert_eq!(
            t.trust(&d, &[("build".into(), items[0].hash.clone())])
                .unwrap(),
            1
        );
        assert!(t.needing_trust(&d).is_empty());
        assert!(t.is_trusted(&d.id, "build", &items[0].hash));
        // a changed argument is a new identity
        let changed = def_with_script(&["make", "deploy"]);
        let again = t.needing_trust(&changed);
        assert_eq!(again.len(), 1);
        assert!(
            !again[0].first_time,
            "it was trusted before, it changed since"
        );
    }

    #[test]
    fn a_stale_confirmation_trusts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let t = TrustStore::new(dir.path());
        let seen = t.needing_trust(&def_with_script(&["make", "a"]));
        let edited = def_with_script(&["make", "b"]);
        assert_eq!(
            t.trust(&edited, &[("build".into(), seen[0].hash.clone())])
                .unwrap(),
            0
        );
        assert_eq!(t.needing_trust(&edited).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_trust_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let t = TrustStore::new(dir.path());
        let d = def_with_script(&["make"]);
        let h = t.needing_trust(&d)[0].hash.clone();
        t.trust(&d, &[("build".into(), h)]).unwrap();
        let mode = std::fs::metadata(dir.path().join("trust.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
