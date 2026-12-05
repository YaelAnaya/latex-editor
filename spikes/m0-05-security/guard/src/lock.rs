//! Per-Project-Folder lock (TRD §2: defence against other copies of the app).
//!
//! The lock file lives in the app's data directory, never in the Project
//! Folder, named by a hash of the canonical folder path. It is an OS advisory
//! lock (`File::try_lock`: flock on Unix, LockFileEx on Windows), so it is
//! released automatically when the holder exits or crashes: no stale locks.

use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum LockError {
    /// Another process holds the lock.
    Held,
    Io(std::io::Error),
}

pub struct ProjectLock {
    _file: File,
    pub path: PathBuf,
}

pub fn lock_path(lock_dir: &Path, project: &Path) -> std::io::Result<PathBuf> {
    let canonical = project.canonicalize()?;
    let hash: String = Sha256::digest(canonical.to_string_lossy().as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    Ok(lock_dir.join(format!("{hash}.lock")))
}

impl ProjectLock {
    pub fn acquire(lock_dir: &Path, project: &Path) -> Result<Self, LockError> {
        std::fs::create_dir_all(lock_dir).map_err(LockError::Io)?;
        let path = lock_path(lock_dir, project).map_err(LockError::Io)?;
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(LockError::Io)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file, path }),
            Err(TryLockError::WouldBlock) => Err(LockError::Held),
            Err(TryLockError::Error(e)) => Err(LockError::Io(e)),
        }
    }
}
