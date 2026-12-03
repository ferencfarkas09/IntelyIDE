//! The user's loops: `<state>/loops/defs/<id>.json`. Per user, never inside a repository. Saving validates first, and a file
//! that was edited by hand is validated again when it is read.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::{valid_id, LoopDef};
use crate::store::{write_atomic, StoreError};
use crate::validate::{validate, Issue};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LibraryError {
    #[error("storage: {0}")]
    Store(#[from] StoreError),
    #[error("the loop is not valid")]
    Invalid(Vec<Issue>),
    #[error("a loop with this id already exists")]
    Exists,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LibraryEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub nodes: u32,
}

#[derive(Debug, Clone)]
pub struct Library {
    dir: PathBuf,
}

impl Library {
    /// `loops_root` is `<state>/loops` (see `store::loops_root`).
    pub fn new(loops_root: impl Into<PathBuf>) -> Self {
        Library {
            dir: loops_root.into().join("defs"),
        }
    }

    fn path(&self, id: &str) -> Result<PathBuf, StoreError> {
        if !valid_id(id) {
            return Err(StoreError::BadId(id.chars().take(40).collect()));
        }
        Ok(self.dir.join(format!("{id}.json")))
    }

    pub fn exists(&self, id: &str) -> bool {
        self.path(id).map(|p| p.exists()).unwrap_or(false)
    }

    /// Validates and writes. Without `overwrite`, an existing id is refused.
    pub fn save(&self, def: &LoopDef, overwrite: bool) -> Result<(), LibraryError> {
        let r = validate(def);
        if !r.ok() {
            return Err(LibraryError::Invalid(r.errors));
        }
        let path = self.path(&def.id)?;
        if !overwrite && path.exists() {
            return Err(LibraryError::Exists);
        }
        write_atomic(&path, def.to_json().as_bytes())?;
        Ok(())
    }

    pub fn load(&self, id: &str) -> Result<LoopDef, LibraryError> {
        let bytes = fs::read(self.path(id)?).map_err(StoreError::from)?;
        let def: LoopDef = serde_json::from_slice(&bytes)
            .map_err(|e| StoreError::Corrupt(format!("{id}.json: {e}")))?;
        if def.id != id {
            return Err(
                StoreError::Corrupt(format!("{id}.json holds the loop `{}`", def.id)).into(),
            );
        }
        let r = validate(&def);
        if !r.ok() {
            return Err(LibraryError::Invalid(r.errors));
        }
        Ok(def)
    }

    /// Entries of the loops that read and validate, sorted by id; the ids of files that do not are returned apart.
    pub fn list(&self) -> (Vec<LibraryEntry>, Vec<String>) {
        let mut ok = Vec::new();
        let mut broken = Vec::new();
        let mut names: Vec<String> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|n| n.strip_suffix(".json").map(str::to_string))
            .filter(|n| valid_id(n))
            .collect();
        names.sort();
        for id in names {
            match self.load(&id) {
                Ok(d) => ok.push(LibraryEntry {
                    id: d.id,
                    name: d.name,
                    description: d.description,
                    nodes: d.nodes.len() as u32,
                }),
                Err(_) => broken.push(id),
            }
        }
        (ok, broken)
    }

    pub fn delete(&self, id: &str) -> Result<(), LibraryError> {
        fs::remove_file(self.path(id)?).map_err(StoreError::from)?;
        Ok(())
    }
}
