//! Storage under `<state>/loops/` (the IDE's per-user state folder, never a repository):
//!
//! ```text
//! <state>/loops/defs/<loop-id>.json               the library (see `library`)
//! <state>/loops/runs/<run-id>/def.json            the definition a run started with
//! <state>/loops/runs/<run-id>/state.json          the run's state, rewritten after every step
//! <state>/loops/runs/<run-id>/<step-id>/v<N>      immutable deliverables, never overwritten
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::model::{valid_id, LoopDef};
use crate::state::RunState;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("already exists: {0}")]
    Exists(String),
    #[error("not a valid id: {0}")]
    BadId(String),
    #[error("stored data is damaged: {0}")]
    Corrupt(String),
    #[error("storage error: {0}")]
    Io(String),
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => StoreError::NotFound(e.to_string()),
            std::io::ErrorKind::AlreadyExists => StoreError::Exists(e.to_string()),
            _ => StoreError::Io(e.to_string()),
        }
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The folder all loop data lives in, inside the IDE's state folder.
pub fn loops_root(state_dir: &Path) -> PathBuf {
    state_dir.join("loops")
}

/// What the engine needs from storage. A deliverable version, once put, is never replaced.
pub trait Store {
    /// Creates the run: refuses an id that exists.
    fn create_run(&mut self, state: &RunState, def: &LoopDef) -> Result<(), StoreError>;
    fn load_state(&self, run_id: &str) -> Result<RunState, StoreError>;
    /// Replaces the state atomically: a crash leaves the old or the new state, never half of one.
    fn save_state(&mut self, state: &RunState) -> Result<(), StoreError>;
    fn load_def(&self, run_id: &str) -> Result<LoopDef, StoreError>;
    /// Writes `v<version>` of a step; `Exists` when that version is already there.
    fn put_deliverable(
        &mut self,
        run_id: &str,
        step: &str,
        version: u32,
        bytes: &[u8],
    ) -> Result<(), StoreError>;
    /// Reads a version and checks it against the hash the state recorded.
    fn read_deliverable(
        &self,
        run_id: &str,
        step: &str,
        version: u32,
        expect_hash: &str,
    ) -> Result<Vec<u8>, StoreError>;
}

fn check_id(id: &str) -> Result<(), StoreError> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(StoreError::BadId(id.chars().take(40).collect()))
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> Result<Vec<u8>, StoreError> {
    serde_json::to_vec_pretty(v).map_err(|e| StoreError::Io(e.to_string()))
}

static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Writes a file next to its final name, flushes it, then renames it into place.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let dir = path
        .parent()
        .ok_or_else(|| StoreError::Io("no parent folder".into()))?;
    fs::create_dir_all(dir)?;
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".{}.tmp{n}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("f")
    ));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// The folder-backed store.
#[derive(Debug, Clone)]
pub struct FsStore {
    root: PathBuf,
}

impl FsStore {
    /// `root` is `<state>/loops` (see [`loops_root`]).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FsStore { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn run_dir(&self, run_id: &str) -> Result<PathBuf, StoreError> {
        check_id(run_id)?;
        Ok(self.root.join("runs").join(run_id))
    }

    /// Ids of the runs on disk, sorted.
    pub fn list_runs(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.root.join("runs"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| valid_id(n))
            .collect();
        v.sort();
        v
    }
}

impl Store for FsStore {
    fn create_run(&mut self, state: &RunState, def: &LoopDef) -> Result<(), StoreError> {
        let dir = self.run_dir(&state.run_id)?;
        if dir.exists() {
            return Err(StoreError::Exists(state.run_id.clone()));
        }
        fs::create_dir_all(&dir)?;
        write_atomic(&dir.join("def.json"), &to_json(def)?)?;
        write_atomic(&dir.join("state.json"), &to_json(state)?)
    }

    fn load_state(&self, run_id: &str) -> Result<RunState, StoreError> {
        let bytes = fs::read(self.run_dir(run_id)?.join("state.json"))?;
        serde_json::from_slice(&bytes).map_err(|e| StoreError::Corrupt(format!("state.json: {e}")))
    }

    fn save_state(&mut self, state: &RunState) -> Result<(), StoreError> {
        let dir = self.run_dir(&state.run_id)?;
        if !dir.join("state.json").exists() {
            return Err(StoreError::NotFound(state.run_id.clone()));
        }
        write_atomic(&dir.join("state.json"), &to_json(state)?)
    }

    fn load_def(&self, run_id: &str) -> Result<LoopDef, StoreError> {
        let bytes = fs::read(self.run_dir(run_id)?.join("def.json"))?;
        serde_json::from_slice(&bytes).map_err(|e| StoreError::Corrupt(format!("def.json: {e}")))
    }

    fn put_deliverable(
        &mut self,
        run_id: &str,
        step: &str,
        version: u32,
        bytes: &[u8],
    ) -> Result<(), StoreError> {
        check_id(step)?;
        if version == 0 {
            return Err(StoreError::BadId("v0".into()));
        }
        let dir = self.run_dir(run_id)?.join(step);
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("v{version}"));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        let mut perm = fs::metadata(&path)?.permissions();
        perm.set_readonly(true);
        fs::set_permissions(&path, perm)?;
        Ok(())
    }

    fn read_deliverable(
        &self,
        run_id: &str,
        step: &str,
        version: u32,
        expect_hash: &str,
    ) -> Result<Vec<u8>, StoreError> {
        check_id(step)?;
        let bytes = fs::read(self.run_dir(run_id)?.join(step).join(format!("v{version}")))?;
        if sha256_hex(&bytes) != expect_hash {
            return Err(StoreError::Corrupt(format!(
                "{step}/v{version} no longer matches its hash"
            )));
        }
        Ok(bytes)
    }
}

/// An in-memory store for tests and previews. Keeps the same rules (no overwrite, hash check).
#[derive(Debug, Default, Clone)]
pub struct MemStore {
    pub runs: BTreeMap<String, (RunState, LoopDef)>,
    pub files: BTreeMap<(String, String, u32), Vec<u8>>,
    /// Number of times the state was saved.
    pub saves: usize,
}

impl Store for MemStore {
    fn create_run(&mut self, state: &RunState, def: &LoopDef) -> Result<(), StoreError> {
        check_id(&state.run_id)?;
        if self.runs.contains_key(&state.run_id) {
            return Err(StoreError::Exists(state.run_id.clone()));
        }
        self.runs
            .insert(state.run_id.clone(), (state.clone(), def.clone()));
        Ok(())
    }
    fn load_state(&self, run_id: &str) -> Result<RunState, StoreError> {
        self.runs
            .get(run_id)
            .map(|r| r.0.clone())
            .ok_or_else(|| StoreError::NotFound(run_id.into()))
    }
    fn save_state(&mut self, state: &RunState) -> Result<(), StoreError> {
        let r = self
            .runs
            .get_mut(&state.run_id)
            .ok_or_else(|| StoreError::NotFound(state.run_id.clone()))?;
        r.0 = state.clone();
        self.saves += 1;
        Ok(())
    }
    fn load_def(&self, run_id: &str) -> Result<LoopDef, StoreError> {
        self.runs
            .get(run_id)
            .map(|r| r.1.clone())
            .ok_or_else(|| StoreError::NotFound(run_id.into()))
    }
    fn put_deliverable(
        &mut self,
        run_id: &str,
        step: &str,
        version: u32,
        bytes: &[u8],
    ) -> Result<(), StoreError> {
        let k = (run_id.to_string(), step.to_string(), version);
        if self.files.contains_key(&k) {
            return Err(StoreError::Exists(format!("{step}/v{version}")));
        }
        self.files.insert(k, bytes.to_vec());
        Ok(())
    }
    fn read_deliverable(
        &self,
        run_id: &str,
        step: &str,
        version: u32,
        expect_hash: &str,
    ) -> Result<Vec<u8>, StoreError> {
        let b = self
            .files
            .get(&(run_id.to_string(), step.to_string(), version))
            .ok_or_else(|| StoreError::NotFound(format!("{step}/v{version}")))?;
        if sha256_hex(b) != expect_hash {
            return Err(StoreError::Corrupt(format!(
                "{step}/v{version} no longer matches its hash"
            )));
        }
        Ok(b.clone())
    }
}
