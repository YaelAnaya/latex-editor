//! Per-Project-Folder lock (TRD §1, M0-05): an OS advisory lock on
//! `<appData>/locks/<sha256(folder key)>.lock`, never inside the Project Folder and
//! released automatically when the holder exits or crashes.

use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum LockError {
    Held,
    Io(std::io::Error),
}

#[derive(Debug)]
pub struct FolderLock {
    _file: File,
    pub path: PathBuf,
}

impl FolderLock {
    pub fn acquire(lock_dir: &Path, folder_key: &str) -> Result<Self, LockError> {
        std::fs::create_dir_all(lock_dir).map_err(LockError::Io)?;
        let hash: String = Sha256::digest(folder_key.as_bytes())
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
        let path = lock_dir.join(format!("{hash}.lock"));
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(LockError::Io)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file, path }),
            Err(TryLockError::WouldBlock) => Err(LockError::Held),
            Err(TryLockError::Error(e)) => Err(LockError::Io(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_per_folder_and_released_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let a = FolderLock::acquire(tmp.path(), "unix:1:2").unwrap();
        assert!(matches!(
            FolderLock::acquire(tmp.path(), "unix:1:2"),
            Err(LockError::Held)
        ));
        let _b = FolderLock::acquire(tmp.path(), "unix:1:3").unwrap();
        drop(a);
        assert!(FolderLock::acquire(tmp.path(), "unix:1:2").is_ok());
    }
}
