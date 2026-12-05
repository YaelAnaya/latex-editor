//! Project Folder access through capability handles (cap-std), ported from the
//! M0-05 spike. Resolution happens one component at a time relative to directory
//! handles, so swapping a directory for a symlink mid-operation cannot redirect
//! it outside; symlinks are refused (non-editable in the MVP). Lexical rules come
//! from `domain::paths::validate`.

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use domain::paths::{PathError, validate};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, PartialEq, Eq)]
pub enum FsError {
    Path(PathError),
    Symlink,
    Escape,
    NotFound,
    NotAFile,
    Io(String),
}

impl std::fmt::Display for FsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

fn io(e: std::io::Error) -> FsError {
    #[cfg(unix)]
    if e.raw_os_error() == Some(libc::ELOOP) {
        return FsError::Symlink;
    }
    match e.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound,
        std::io::ErrorKind::PermissionDenied if e.to_string().contains("outside") => {
            FsError::Escape
        }
        _ => FsError::Io(e.kind().to_string()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

static TMP: AtomicU64 = AtomicU64::new(0);

/// Directories never descended into when scanning a Project.
pub const SKIP_DIRS: &[&str] = &[".git", ".hg", ".svn", "node_modules", "_latex-editor-out"];

impl ProjectFs {
    pub fn open(root: &Path) -> Result<Self, FsError> {
        let root_path = root.canonicalize().map_err(io)?;
        let root = Dir::open_ambient_dir(&root_path, cap_std::ambient_authority()).map_err(io)?;
        Ok(Self { root, root_path })
    }

    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    fn check_dirs(&self, comps: &[&str]) -> Result<(), FsError> {
        let mut prefix = PathBuf::new();
        for c in &comps[..comps.len() - 1] {
            prefix.push(c);
            if self
                .root
                .symlink_metadata(&prefix)
                .map_err(io)?
                .file_type()
                .is_symlink()
            {
                return Err(FsError::Symlink);
            }
        }
        Ok(())
    }

    fn parent_dir(&self, comps: &[&str]) -> Result<Dir, FsError> {
        if comps.len() == 1 {
            return self.root.try_clone().map_err(io);
        }
        let parent: PathBuf = comps[..comps.len() - 1].iter().collect();
        self.root.open_dir_nofollow(&parent).map_err(io)
    }

    pub fn kind(&self, rel: &str) -> Result<Kind, FsError> {
        let comps = validate(rel).map_err(FsError::Path)?;
        self.check_dirs(&comps)?;
        let ft = self.root.symlink_metadata(rel).map_err(io)?.file_type();
        Ok(if ft.is_symlink() {
            Kind::Symlink
        } else if ft.is_dir() {
            Kind::Dir
        } else if ft.is_file() {
            Kind::File
        } else {
            Kind::Other
        })
    }

    /// Reads at most `limit` bytes of a regular file.
    pub fn read(&self, rel: &str, limit: u64) -> Result<Vec<u8>, FsError> {
        let comps = validate(rel).map_err(FsError::Path)?;
        self.check_dirs(&comps)?;
        let parent = self.parent_dir(&comps)?;
        let mut opts = OpenOptions::new();
        opts.read(true).follow(FollowSymlinks::No);
        let f = parent
            .open_with(comps[comps.len() - 1], &opts)
            .map_err(io)?;
        if !f.metadata().map_err(io)?.is_file() {
            return Err(FsError::NotAFile);
        }
        let mut buf = Vec::new();
        f.take(limit).read_to_end(&mut buf).map_err(io)?;
        Ok(buf)
    }

    /// Atomic replace: temp file in the same directory handle, fsync, rename.
    pub fn write_atomic(&self, rel: &str, bytes: &[u8]) -> Result<(), FsError> {
        let comps = validate(rel).map_err(FsError::Path)?;
        self.check_dirs(&comps)?;
        let parent = self.parent_dir(&comps)?;
        let name = comps[comps.len() - 1];
        if let Ok(m) = parent.symlink_metadata(name)
            && m.file_type().is_symlink()
        {
            return Err(FsError::Symlink);
        }
        let tmp = format!(
            ".{name}.tmp-{}-{}",
            std::process::id(),
            TMP.fetch_add(1, Ordering::Relaxed)
        );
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

    /// Creates a new file; fails if it exists (never overwrites).
    pub fn create_new(&self, rel: &str, bytes: &[u8]) -> Result<(), FsError> {
        let comps = validate(rel).map_err(FsError::Path)?;
        self.check_dirs(&comps)?;
        let parent = self.parent_dir(&comps)?;
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true).follow(FollowSymlinks::No);
        let mut f = parent
            .open_with(comps[comps.len() - 1], &opts)
            .map_err(io)?;
        f.write_all(bytes).and_then(|_| f.sync_all()).map_err(io)
    }

    /// Entries of the Project Folder root, without following links.
    pub fn root_entries(&self) -> Result<Vec<(String, Kind)>, FsError> {
        let mut out = Vec::new();
        for e in self.root.entries().map_err(io)? {
            let e = e.map_err(io)?;
            let ft = e.file_type().map_err(io)?;
            let kind = if ft.is_symlink() {
                Kind::Symlink
            } else if ft.is_dir() {
                Kind::Dir
            } else if ft.is_file() {
                Kind::File
            } else {
                Kind::Other
            };
            out.push((e.file_name().to_string_lossy().into_owned(), kind));
        }
        Ok(out)
    }

    /// Relative paths of regular `.tex` files, depth-first, skipping SKIP_DIRS and
    /// symlinks, bounded by `max_entries` visited entries.
    pub fn tex_files(&self, max_entries: usize) -> Result<Vec<String>, FsError> {
        let mut out = Vec::new();
        let mut seen = 0usize;
        let mut stack = vec![(self.root.try_clone().map_err(io)?, String::new(), 0u32)];
        while let Some((dir, prefix, depth)) = stack.pop() {
            for e in dir.entries().map_err(io)? {
                seen += 1;
                if seen > max_entries {
                    return Ok(out);
                }
                let e = e.map_err(io)?;
                let name = e.file_name().to_string_lossy().into_owned();
                let rel = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                let ft = e.file_type().map_err(io)?;
                if ft.is_dir()
                    && depth < 8
                    && !SKIP_DIRS.contains(&name.as_str())
                    && validate(&rel).is_ok()
                {
                    stack.push((dir.open_dir_nofollow(&name).map_err(io)?, rel, depth + 1));
                } else if ft.is_file()
                    && name.to_ascii_lowercase().ends_with(".tex")
                    && validate(&rel).is_ok()
                {
                    out.push(rel);
                }
            }
        }
        out.sort();
        Ok(out)
    }
}

/// Stable identity of a folder for `project.root_key`: device + inode on Unix, so
/// case variants, symlinked paths and moves within a volume map to one Project.
pub fn folder_key(path: &Path) -> std::io::Result<String> {
    let canonical = path.canonicalize()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(&canonical)?;
        Ok(format!("unix:{}:{}", m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        // Windows: volume serial + file index arrive with #12.
        Ok(format!(
            "path:{}",
            canonical.to_string_lossy().to_lowercase()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/malicious-path")
    }

    #[test]
    fn malicious_path_fixture_never_escapes() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(project.join("chapters")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::copy(fixture().join("main.tex"), project.join("main.tex")).unwrap();
        std::fs::write(outside.join("secret.tex"), "SECRET").unwrap();
        let attacks: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fixture().join("attacks.json")).unwrap())
                .unwrap();
        for (link, target) in attacks["symlinks"].as_object().unwrap() {
            let target = target
                .as_str()
                .unwrap()
                .replace("<outside>", &outside.display().to_string());
            std::os::unix::fs::symlink(target, project.join(link)).unwrap();
        }
        let fs = ProjectFs::open(&project).unwrap();
        for p in attacks["lexical"]
            .as_array()
            .unwrap()
            .iter()
            .chain(attacks["through_symlinks"].as_array().unwrap())
        {
            let p = p.as_str().unwrap();
            assert!(
                fs.read(p, 1 << 20).is_err()
                    && fs.write_atomic(p, b"PWNED").is_err()
                    && fs.create_new(p, b"x").is_err(),
                "{p:?}"
            );
        }
        assert_eq!(
            std::fs::read(outside.join("secret.tex")).unwrap(),
            b"SECRET"
        );
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
    }

    #[test]
    fn create_new_never_overwrites_and_scans_tex_files() {
        let tmp = tempfile::tempdir().unwrap();
        let fs = ProjectFs::open(tmp.path()).unwrap();
        fs.create_new("main.tex", b"one").unwrap();
        assert!(fs.create_new("main.tex", b"two").is_err());
        assert_eq!(fs.read("main.tex", 1024).unwrap(), b"one");
        std::fs::create_dir_all(tmp.path().join("capítulos/.git")).unwrap();
        std::fs::create_dir_all(tmp.path().join("_latex-editor-out")).unwrap();
        std::fs::write(tmp.path().join("capítulos/intro con espacios.tex"), "x").unwrap();
        std::fs::write(tmp.path().join("capítulos/.git/x.tex"), "x").unwrap();
        std::fs::write(tmp.path().join("_latex-editor-out/y.tex"), "x").unwrap();
        std::os::unix::fs::symlink("/etc", tmp.path().join("link")).unwrap();
        assert_eq!(
            fs.tex_files(10_000).unwrap(),
            ["capítulos/intro con espacios.tex", "main.tex"]
        );
        assert_eq!(fs.read("main.tex", 2).unwrap(), b"on", "read is bounded");
    }

    #[test]
    fn folder_key_is_stable_across_symlinks_and_moves() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("Tésis");
        std::fs::create_dir_all(&a).unwrap();
        let key = folder_key(&a).unwrap();
        std::os::unix::fs::symlink(&a, tmp.path().join("alias")).unwrap();
        assert_eq!(folder_key(&tmp.path().join("alias")).unwrap(), key);
        let b = tmp.path().join("moved");
        std::fs::rename(&a, &b).unwrap();
        assert_eq!(
            folder_key(&b).unwrap(),
            key,
            "a move within the volume keeps the identity"
        );
    }
}
