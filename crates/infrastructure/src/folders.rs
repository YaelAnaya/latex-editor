//! `ProjectFolders`, `FolderLocks` and `IdGenerator` adapters for the workspace use cases.

use crate::folder_lock::{FolderLock, LockError};
use crate::project_fs::{Kind, ProjectFs, folder_key};
use application::ports::{FolderError, FolderLocks, IdGenerator, LockHeld, ProjectFolders};
use std::path::{Path, PathBuf};

/// Files that don't make a folder "non-empty" for Create Project.
const OS_METADATA: &[&str] = &[".DS_Store", "Thumbs.db", "desktop.ini", ".localized"];
const SCAN_LIMIT: usize = 10_000;

pub struct DiskFolders;

fn fs(path: &Path) -> Result<ProjectFs, FolderError> {
    if !path.exists() {
        return Err(FolderError::NotFound);
    }
    if !path.is_dir() {
        return Err(FolderError::NotADirectory);
    }
    ProjectFs::open(path).map_err(|e| FolderError::Io(e.to_string()))
}

impl ProjectFolders for DiskFolders {
    fn key(&self, path: &Path) -> Result<String, FolderError> {
        if !path.is_dir() {
            return Err(if path.exists() {
                FolderError::NotADirectory
            } else {
                FolderError::NotFound
            });
        }
        folder_key(path).map_err(|e| FolderError::Io(e.kind().to_string()))
    }

    fn exists(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn is_empty(&self, path: &Path) -> Result<bool, FolderError> {
        let entries = fs(path)?
            .root_entries()
            .map_err(|e| FolderError::Io(e.to_string()))?;
        Ok(entries
            .iter()
            .all(|(n, _)| OS_METADATA.contains(&n.as_str())))
    }

    fn write_new(&self, path: &Path, files: &[(&str, String)]) -> Result<(), FolderError> {
        let pfs = fs(path)?;
        for (rel, text) in files {
            pfs.create_new(rel, text.as_bytes())
                .map_err(|e| FolderError::Io(e.to_string()))?;
        }
        Ok(())
    }

    fn main_candidates(&self, path: &Path) -> Result<Vec<String>, FolderError> {
        let pfs = fs(path)?;
        let files = pfs
            .tex_files(SCAN_LIMIT)
            .map_err(|e| FolderError::Io(e.to_string()))?;
        Ok(files
            .into_iter()
            .filter(|rel| {
                pfs.read(rel, 64 * 1024)
                    .map(|b| domain::magic::is_main_candidate(&String::from_utf8_lossy(&b)))
                    .unwrap_or(false)
            })
            .collect())
    }

    fn is_file(&self, path: &Path, rel: &str) -> bool {
        fs(path)
            .and_then(|p| p.kind(rel).map_err(|e| FolderError::Io(e.to_string())))
            .map(|k| k == Kind::File)
            .unwrap_or(false)
    }
}

pub struct DiskLocks(pub PathBuf);

impl FolderLocks for DiskLocks {
    fn acquire(&self, key: &str) -> Result<Box<dyn std::any::Any + Send>, LockHeld> {
        match FolderLock::acquire(&self.0, key) {
            Ok(l) => Ok(Box::new(l)),
            Err(LockError::Held) => Err(LockHeld),
            // An unusable lock dir must not block editing; the single-instance plugin still applies.
            Err(LockError::Io(e)) => {
                eprintln!("folder lock unavailable: {}", e.kind());
                Ok(Box::new(()))
            }
        }
    }
}

pub struct UuidV4;

impl IdGenerator for UuidV4 {
    fn new_id(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }
}
