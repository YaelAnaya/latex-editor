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
    AlreadyExists,
    /// The root of the Project Folder itself cannot be renamed or deleted.
    Root,
    TooMany,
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
        std::io::ErrorKind::AlreadyExists => FsError::AlreadyExists,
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

/// One Explorer entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Project-relative path.
    pub path: String,
    pub kind: Kind,
}

/// Entries the Explorer never shows: VCS internals, build output, OS metadata.
pub const HIDDEN: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "_latex-editor-out",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
];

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

    /// The root directory handle, for walks that apply their own policy (the Build snapshot).
    pub(crate) fn root_dir(&self) -> &Dir {
        &self.root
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
        self.write_atomic_guarded(rel, bytes, || Ok(()))
    }

    /// Like [`Self::write_atomic`], keeping the replaced file's permissions;
    /// `guard` runs after the temp file is durable and right before the rename,
    /// so a compare-and-swap check leaves the smallest window (FR-12).
    pub fn write_atomic_guarded(
        &self,
        rel: &str,
        bytes: &[u8],
        guard: impl FnOnce() -> Result<(), FsError>,
    ) -> Result<(), FsError> {
        let comps = validate(rel).map_err(FsError::Path)?;
        self.check_dirs(&comps)?;
        let parent = self.parent_dir(&comps)?;
        let name = comps[comps.len() - 1];
        let existing = parent.symlink_metadata(name).ok();
        if let Some(m) = &existing {
            if m.file_type().is_symlink() {
                return Err(FsError::Symlink);
            }
            if !m.is_file() {
                return Err(FsError::NotAFile);
            }
        }
        let tmp = format!(
            ".{name}.tmp-{}-{}",
            std::process::id(),
            TMP.fetch_add(1, Ordering::Relaxed)
        );
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true).follow(FollowSymlinks::No);
        let mut f = parent.open_with(&tmp, &opts).map_err(io)?;
        let r = existing
            .map_or(Ok(()), |m| f.set_permissions(m.permissions()))
            .and_then(|_| f.write_all(bytes))
            .and_then(|_| f.sync_all());
        drop(f);
        if let Err(e) = r {
            let _ = parent.remove_file(&tmp);
            return Err(io(e));
        }
        if let Err(e) = guard() {
            let _ = parent.remove_file(&tmp);
            return Err(e);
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

    /// Opens a directory of the Project ("" = root) without following symlinks.
    fn dir(&self, rel: &str) -> Result<Dir, FsError> {
        if rel.is_empty() {
            return self.root.try_clone().map_err(io);
        }
        let comps = validate(rel).map_err(FsError::Path)?;
        self.check_dirs(&comps)?;
        let parent = self.parent_dir(&comps)?;
        let name = comps[comps.len() - 1];
        if parent
            .symlink_metadata(name)
            .map_err(io)?
            .file_type()
            .is_symlink()
        {
            return Err(FsError::Symlink);
        }
        parent.open_dir_nofollow(name).map_err(io)
    }

    /// Lazy Explorer listing of one directory: folders first, then files,
    /// case-insensitive; symlinks listed (non-editable) but never followed.
    pub fn list_dir(&self, rel: &str) -> Result<Vec<Entry>, FsError> {
        let dir = self.dir(rel)?;
        let mut out = Vec::new();
        for e in dir.entries().map_err(io)? {
            let e = e.map_err(io)?;
            let name = e.file_name().to_string_lossy().into_owned();
            if HIDDEN.contains(&name.as_str()) {
                continue;
            }
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if validate(&path).is_err() {
                continue; // names the app could never address (e.g. a trailing space) are not shown
            }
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
            out.push(Entry { name, path, kind });
        }
        out.sort_by(|a, b| {
            (a.kind != Kind::Dir, a.name.to_lowercase())
                .cmp(&(b.kind != Kind::Dir, b.name.to_lowercase()))
        });
        Ok(out)
    }

    pub fn create_dir(&self, rel: &str) -> Result<(), FsError> {
        let comps = validate(rel).map_err(FsError::Path)?;
        self.check_dirs(&comps)?;
        self.parent_dir(&comps)?
            .create_dir(comps[comps.len() - 1])
            .map_err(io)
    }

    /// Renames or moves within the Project. Never replaces an existing target; symlinks are not touched.
    pub fn rename(&self, from: &str, to: &str) -> Result<(), FsError> {
        let fc = validate(from).map_err(FsError::Path)?;
        let tc = validate(to).map_err(FsError::Path)?;
        self.check_dirs(&fc)?;
        self.check_dirs(&tc)?;
        let from_parent = self.parent_dir(&fc)?;
        let to_parent = self.parent_dir(&tc)?;
        let (fname, tname) = (fc[fc.len() - 1], tc[tc.len() - 1]);
        if from_parent
            .symlink_metadata(fname)
            .map_err(io)?
            .file_type()
            .is_symlink()
        {
            return Err(FsError::Symlink);
        }
        // Allow a case-only rename of the same entry on case-insensitive volumes.
        let same_entry = from.eq_ignore_ascii_case(to) && from != to;
        if !same_entry && to_parent.symlink_metadata(tname).is_ok() {
            return Err(FsError::AlreadyExists);
        }
        if to.starts_with(&format!("{from}/")) {
            return Err(FsError::Path(PathError::Invalid(
                "cannot move a folder into itself",
            )));
        }
        from_parent.rename(fname, &to_parent, tname).map_err(io)
    }

    /// Paths a delete of `rel` would remove (the entry and, for folders, everything inside), capped.
    pub fn delete_preview(&self, rel: &str, cap: usize) -> Result<Vec<String>, FsError> {
        let comps = validate(rel).map_err(FsError::Path)?;
        self.check_dirs(&comps)?;
        let parent = self.parent_dir(&comps)?;
        let meta = parent
            .symlink_metadata(comps[comps.len() - 1])
            .map_err(io)?;
        let mut out = vec![rel.to_owned()];
        if meta.is_dir() {
            let mut stack = vec![(self.dir(rel)?, rel.to_owned())];
            while let Some((d, prefix)) = stack.pop() {
                for e in d.entries().map_err(io)? {
                    let e = e.map_err(io)?;
                    let name = e.file_name().to_string_lossy().into_owned();
                    let path = format!("{prefix}/{name}");
                    if out.len() >= cap {
                        return Err(FsError::TooMany);
                    }
                    out.push(path.clone());
                    if e.file_type().map_err(io)?.is_dir() {
                        stack.push((d.open_dir_nofollow(&name).map_err(io)?, path));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Deletes a file or a folder tree (symlinks inside are removed, never followed).
    /// `expected` is the count the user confirmed; a different count aborts.
    pub fn delete(&self, rel: &str, expected: usize, cap: usize) -> Result<usize, FsError> {
        let now = self.delete_preview(rel, cap)?.len();
        if now != expected {
            return Err(FsError::Io(format!(
                "contents changed since confirmation ({expected} → {now})"
            )));
        }
        let comps = validate(rel).map_err(FsError::Path)?;
        let parent = self.parent_dir(&comps)?;
        let name = comps[comps.len() - 1];
        let meta = parent.symlink_metadata(name).map_err(io)?;
        if meta.file_type().is_symlink() {
            return Err(FsError::Symlink);
        }
        if meta.is_dir() {
            parent.remove_dir_all(name).map_err(io)?
        } else {
            parent.remove_file(name).map_err(io)?
        }
        Ok(now)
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

    fn tree() -> (tempfile::TempDir, ProjectFs) {
        let tmp = tempfile::tempdir().unwrap();
        for (p, t) in [
            ("main.tex", "m"),
            ("Zeta.tex", "z"),
            ("capítulos/intro.tex", "i"),
            ("capítulos/fig/a.png", "png"),
            (".git/HEAD", "x"),
            ("_latex-editor-out/main.aux", "x"),
            ("b dir/x.bib", "b"),
        ] {
            let f = tmp.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        }
        std::os::unix::fs::symlink("/etc", tmp.path().join("etc-link")).unwrap();
        let fs = ProjectFs::open(tmp.path()).unwrap();
        (tmp, fs)
    }

    #[test]
    fn lists_lazily_hides_internals_and_sorts() {
        let (_tmp, fs) = tree();
        let root: Vec<(String, Kind)> = fs
            .list_dir("")
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.kind))
            .collect();
        assert_eq!(
            root,
            [
                ("b dir".into(), Kind::Dir),
                ("capítulos".into(), Kind::Dir),
                ("etc-link".into(), Kind::Symlink),
                ("main.tex".into(), Kind::File),
                ("Zeta.tex".into(), Kind::File),
            ]
        );
        let sub: Vec<String> = fs
            .list_dir("capítulos")
            .unwrap()
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(sub, ["capítulos/fig", "capítulos/intro.tex"]);
        assert_eq!(
            fs.list_dir("etc-link").unwrap_err(),
            FsError::Symlink,
            "never descends into a link"
        );
        assert!(matches!(fs.list_dir("../"), Err(FsError::Path(_))));
    }

    #[test]
    fn create_rename_and_delete_with_preview() {
        let (tmp, fs) = tree();
        fs.create_dir("nuevo").unwrap();
        assert_eq!(fs.create_dir("nuevo").unwrap_err(), FsError::AlreadyExists);
        fs.create_new("nuevo/notas.tex", b"").unwrap();
        assert_eq!(
            fs.rename("main.tex", "Zeta.tex").unwrap_err(),
            FsError::AlreadyExists,
            "never replaces"
        );
        fs.rename("nuevo/notas.tex", "capítulos/notas.tex").unwrap();
        assert!(tmp.path().join("capítulos/notas.tex").exists());
        fs.rename("main.tex", "Main.tex").unwrap();
        assert!(
            fs.list_dir("")
                .unwrap()
                .iter()
                .any(|e| e.name == "Main.tex"),
            "case-only rename"
        );
        assert!(matches!(
            fs.rename("capítulos", "capítulos/sub"),
            Err(FsError::Path(_))
        ));
        assert_eq!(fs.rename("etc-link", "x"), Err(FsError::Symlink));

        let preview = fs.delete_preview("capítulos", 1000).unwrap();
        assert_eq!(preview.len(), 5, "{preview:?}");
        std::fs::write(
            tmp.path().join("capítulos/late.tex"),
            "added after confirmation",
        )
        .unwrap();
        assert!(
            fs.delete("capítulos", preview.len(), 1000).is_err(),
            "contents changed since confirmation"
        );
        assert_eq!(fs.delete("capítulos", preview.len() + 1, 1000).unwrap(), 6);
        assert!(!tmp.path().join("capítulos").exists());
        assert!(matches!(
            fs.delete_preview("b dir", 1),
            Err(FsError::TooMany)
        ));
        assert_eq!(fs.delete("etc-link", 1, 10), Err(FsError::Symlink));
        assert!(std::path::Path::new("/etc").exists());
    }

    #[test]
    fn deleting_a_folder_never_follows_symlinks_inside() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "keep").unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(project.join("dir")).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("dir/link")).unwrap();
        let fs = ProjectFs::open(&project).unwrap();
        let n = fs.delete_preview("dir", 100).unwrap().len();
        fs.delete("dir", n, 100).unwrap();
        assert_eq!(
            std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn listing_1000_files_is_fast() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..1000 {
            std::fs::write(tmp.path().join(format!("f{i:04}.tex")), "x").unwrap();
        }
        let fs = ProjectFs::open(tmp.path()).unwrap();
        let t = std::time::Instant::now();
        assert_eq!(fs.list_dir("").unwrap().len(), 1000);
        let ms = t.elapsed().as_millis();
        println!("PROBE list_dir 1000 entries: {ms} ms");
        assert!(ms < 500, "{ms} ms");
    }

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
