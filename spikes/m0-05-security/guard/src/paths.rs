//! Path policy for the Project Folder (TRD §3).
//!
//! Two layers:
//! 1. `validate` — lexical: a normalized relative path with no `..`, no
//!    absolute/drive/UNC forms, no `.git` component (any case), no NUL,
//!    control characters, backslashes, `:` or Windows device names.
//! 2. `ProjectFs` — every filesystem operation goes through a capability
//!    handle on the Project Folder (cap-std). Resolution happens one component
//!    at a time relative to directory handles, so swapping a directory for a
//!    symlink mid-operation cannot redirect it outside (TOCTOU). Symlinks are
//!    additionally refused (non-editable in the MVP), best effort for
//!    intermediate components and with O_NOFOLLOW for the final one.

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, PartialEq, Eq)]
pub enum PathError {
    Empty,
    Absolute,
    ParentDir,
    Invalid(&'static str),
    /// `.git` and other protected locations.
    Denied,
    Symlink,
    /// The OS-level resolution would leave the Project Folder.
    Escape,
    NotFound,
    Io(String),
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for PathError {}

fn io(e: std::io::Error) -> PathError {
    match e.kind() {
        std::io::ErrorKind::NotFound => PathError::NotFound,
        // cap-std reports sandbox escapes as PermissionDenied ("a path led outside of the filesystem").
        std::io::ErrorKind::PermissionDenied if e.to_string().contains("outside") => PathError::Escape,
        _ if e.raw_os_error() == Some(libc_eloop()) => PathError::Symlink,
        _ => PathError::Io(e.to_string()),
    }
}

#[cfg(unix)]
fn libc_eloop() -> i32 {
    libc::ELOOP
}
#[cfg(not(unix))]
fn libc_eloop() -> i32 {
    -1
}

const DEVICE_NAMES: &[&str] = &["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"];

/// Lexical validation of a Project-relative path (`/`-separated).
pub fn validate(rel: &str) -> Result<Vec<&str>, PathError> {
    if rel.is_empty() {
        return Err(PathError::Empty);
    }
    if rel.starts_with('/') || rel.starts_with("\\\\") {
        return Err(PathError::Absolute);
    }
    if rel.contains('\\') {
        return Err(PathError::Invalid("backslash"));
    }
    if rel.contains(':') {
        return Err(PathError::Invalid("colon (drive letter or alternate data stream)"));
    }
    if rel.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(PathError::Invalid("control character"));
    }
    let comps: Vec<&str> = rel.split('/').collect();
    for c in &comps {
        match *c {
            "" => return Err(PathError::Invalid("empty component")),
            "." => return Err(PathError::Invalid("dot component")),
            ".." => return Err(PathError::ParentDir),
            _ => {}
        }
        if c.eq_ignore_ascii_case(".git") {
            return Err(PathError::Denied);
        }
        if c.ends_with('.') || c.ends_with(' ') {
            return Err(PathError::Invalid("trailing dot or space"));
        }
        let stem = c.split('.').next().unwrap_or("");
        if DEVICE_NAMES.iter().any(|d| d.eq_ignore_ascii_case(stem)) {
            return Err(PathError::Invalid("device name"));
        }
    }
    Ok(comps)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    /// Listed, never opened or edited (MVP).
    Symlink,
    Other,
}

pub struct ProjectFs {
    root: Dir,
    root_path: PathBuf,
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl ProjectFs {
    pub fn open(root: &Path) -> Result<Self, PathError> {
        let root_path = root.canonicalize().map_err(io)?;
        let root = Dir::open_ambient_dir(&root_path, cap_std::ambient_authority()).map_err(io)?;
        Ok(Self { root, root_path })
    }

    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    /// Refuses symlinks among the intermediate components (best effort; the
    /// capability handle still prevents escapes if this races).
    fn check_dirs(&self, comps: &[&str]) -> Result<(), PathError> {
        let mut prefix = PathBuf::new();
        for c in &comps[..comps.len() - 1] {
            prefix.push(c);
            let m = self.root.symlink_metadata(&prefix).map_err(io)?;
            if m.file_type().is_symlink() {
                return Err(PathError::Symlink);
            }
        }
        Ok(())
    }

    fn parent_dir(&self, comps: &[&str]) -> Result<Dir, PathError> {
        if comps.len() == 1 {
            return self.root.try_clone().map_err(io);
        }
        let parent: PathBuf = comps[..comps.len() - 1].iter().collect();
        self.root.open_dir_nofollow(&parent).map_err(io)
    }

    pub fn kind(&self, rel: &str) -> Result<Kind, PathError> {
        let comps = validate(rel)?;
        self.check_dirs(&comps)?;
        let ft = self.root.symlink_metadata(rel).map_err(io)?.file_type();
        Ok(if ft.is_symlink() { Kind::Symlink } else if ft.is_dir() { Kind::Dir } else if ft.is_file() { Kind::File } else { Kind::Other })
    }

    pub fn read(&self, rel: &str) -> Result<Vec<u8>, PathError> {
        let comps = validate(rel)?;
        self.check_dirs(&comps)?;
        let parent = self.parent_dir(&comps)?;
        let mut opts = OpenOptions::new();
        opts.read(true).follow(FollowSymlinks::No);
        let mut f = parent.open_with(comps[comps.len() - 1], &opts).map_err(io)?;
        if !f.metadata().map_err(io)?.is_file() {
            return Err(PathError::Invalid("not a regular file"));
        }
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).map_err(io)?;
        Ok(buf)
    }

    /// Atomic replace: temp file in the same directory handle, fsync, rename.
    pub fn write_atomic(&self, rel: &str, bytes: &[u8]) -> Result<(), PathError> {
        let comps = validate(rel)?;
        self.check_dirs(&comps)?;
        let parent = self.parent_dir(&comps)?;
        let name = comps[comps.len() - 1];
        if let Ok(m) = parent.symlink_metadata(name) {
            if m.file_type().is_symlink() {
                return Err(PathError::Symlink);
            }
        }
        let tmp = format!(".{name}.tmp-{}-{}", std::process::id(), TMP_COUNTER.fetch_add(1, Ordering::Relaxed));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true).follow(FollowSymlinks::No);
        let mut f = parent.open_with(&tmp, &opts).map_err(io)?;
        let r = f.write_all(bytes).and_then(|_| f.sync_all());
        drop(f);
        if let Err(e) = r {
            let _ = parent.remove_file(&tmp);
            return Err(io(e));
        }
        parent.rename(&tmp, &parent, name).map_err(|e| {
            let _ = parent.remove_file(&tmp);
            io(e)
        })
    }

    /// Lists regular files, directories and symlinks without following links.
    pub fn list(&self) -> Result<Vec<(String, Kind)>, PathError> {
        let mut out = Vec::new();
        let mut stack = vec![(self.root.try_clone().map_err(io)?, String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            for e in dir.entries().map_err(io)? {
                let e = e.map_err(io)?;
                let name = e.file_name().to_string_lossy().into_owned();
                if name == ".git" {
                    continue;
                }
                let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
                let ft = e.file_type().map_err(io)?;
                if ft.is_symlink() {
                    out.push((rel, Kind::Symlink));
                } else if ft.is_dir() {
                    stack.push((dir.open_dir_nofollow(&name).map_err(io)?, rel.clone()));
                    out.push((rel, Kind::Dir));
                } else if ft.is_file() {
                    out.push((rel, Kind::File));
                } else {
                    out.push((rel, Kind::Other));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
}

/// The check-then-use pattern this module replaces: canonicalize, compare the
/// prefix, then operate on the path string. Kept only to measure the race.
pub mod naive {
    use std::path::Path;

    pub fn write(root: &Path, rel: &str, bytes: &[u8]) -> std::io::Result<()> {
        write_with(root, rel, bytes, || {})
    }

    /// `between` runs after the check and before the use: the TOCTOU window.
    pub fn write_with(root: &Path, rel: &str, bytes: &[u8], between: impl FnOnce()) -> std::io::Result<()> {
        let root = root.canonicalize()?;
        let p = root.join(rel);
        let parent = p.parent().unwrap().canonicalize()?;
        if !parent.starts_with(&root) {
            return Err(std::io::Error::other("outside"));
        }
        between();
        std::fs::write(p, bytes)
    }

    pub fn read(root: &Path, rel: &str) -> std::io::Result<Vec<u8>> {
        let root = root.canonicalize()?;
        let p = root.join(rel).canonicalize()?;
        if !p.starts_with(&root) {
            return Err(std::io::Error::other("outside"));
        }
        std::fs::read(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_policy() {
        assert!(validate("chapters/intro.tex").is_ok());
        assert!(validate("capítulos/sección con espacios.tex").is_ok());
        for (p, e) in [
            ("", PathError::Empty),
            ("/etc/hosts", PathError::Absolute),
            ("\\\\server\\share", PathError::Absolute),
            ("../x.tex", PathError::ParentDir),
            ("a/../../x.tex", PathError::ParentDir),
            (".git/config", PathError::Denied),
            ("sub/.GIT/hooks/pre-commit", PathError::Denied),
        ] {
            assert_eq!(validate(p).unwrap_err(), e, "{p}");
        }
        for p in ["C:/Windows/win.ini", "main.tex:stream", "a\\b.tex", "a//b.tex", "./a.tex", "a/./b.tex", "nul", "con.tex", "aux.aux", "x\0y", "new\nline.tex", "dot.", "space "] {
            assert!(matches!(validate(p), Err(PathError::Invalid(_))), "{p:?} accepted");
        }
    }
}
