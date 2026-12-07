//! `artifact_export` (M5-02, FR-07): a copy of the Last Good Artifact's PDF
//! written where the user chose in the native save dialog (inside the
//! Project Folder too, owner decision D4). The destination never comes from
//! the renderer, and it is checked again here: absolute, a `.pdf` name, an
//! existing folder, never inside the app cache (where Artifacts live, also
//! when a symlinked folder leads there), never a folder.
//!
//! The write never leaves a half-written or wrong file: the bytes go to a
//! temp file created next to the destination (same folder, so the final
//! rename is atomic), are fsynced, read back and compared with the Artifact's
//! `pdf_sha256` and length, then renamed over the destination. On any failure
//! the temp file is removed and an existing destination stays as it was. A
//! symlink at the destination is replaced by the rename (the link itself),
//! never written through. The source is read through the Artifact's
//! recorded key, read-only, and is never modified.

use super::{ArtifactStore, Artifacts, read_opts};
use application::artifact::{self as uc, ArtifactRecord, ExportError};
use application::ports::{Cancel, SaveDestination};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use domain::ids::ProjectId;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Temp files are `.<name>.export-<pid>-<random>.tmp`; this much of the
/// name is kept so the temp name stays well under the 255-byte limit.
const TMP_NAME_PART: usize = 64;

fn failed(operation: &'static str) -> impl Fn(std::io::Error) -> ExportError {
    move |e| ExportError::Failed(format!("{operation}: {}", e.kind()))
}

/// A destination that passed the checks: its folder (with symlinks resolved)
/// and the file name in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Destination {
    pub(crate) dir: PathBuf,
    pub(crate) name: String,
}

/// Component-wise prefix test, ignoring case: the app cache usually sits on
/// a case-insensitive volume, where a differently cased path is the same.
fn within(path: &Path, root: &Path) -> bool {
    let fold = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let (p, r) = (fold(path), fold(root));
    !r.is_empty() && p.len() >= r.len() && p[..r.len()] == r[..]
}

/// Whether `dir` is the cache root or inside it, by file identity (device
/// and inode of each ancestor): immune to case, Unicode normalization and
/// links. Only where identities are available (Unix).
#[cfg(unix)]
fn under_by_identity(dir: &Path, cache_root: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(root) = std::fs::metadata(cache_root) else {
        return false;
    };
    dir.ancestors()
        .any(|a| std::fs::metadata(a).is_ok_and(|m| m.dev() == root.dev() && m.ino() == root.ino()))
}

#[cfg(not(unix))]
fn under_by_identity(_dir: &Path, _cache_root: &Path) -> bool {
    false
}

/// Checks the path the dialog answered (see the module docs).
pub(crate) fn destination(chosen: &Path, cache_root: &Path) -> Result<Destination, ExportError> {
    let text = chosen
        .to_str()
        .ok_or(ExportError::InvalidPath("the path is not UTF-8"))?;
    if !chosen.is_absolute() {
        return Err(ExportError::InvalidPath("the path is not absolute"));
    }
    // The last component as written: `Path` would quietly drop a trailing `.`.
    let name = text
        .rsplit(|c: char| c == '/' || std::path::is_separator(c))
        .next()
        .unwrap_or_default();
    if name.is_empty() || name == "." || name == ".." || name.contains('\0') {
        return Err(ExportError::InvalidPath("no file name"));
    }
    if !Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    {
        return Err(ExportError::Extension);
    }
    let parent = chosen
        .parent()
        .ok_or(ExportError::InvalidPath("no folder"))?;
    let cache_canonical = cache_root.canonicalize().ok();
    let roots: Vec<&Path> = [Some(cache_root), cache_canonical.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let in_cache = |p: &Path| roots.iter().any(|r| within(p, r));
    if in_cache(chosen) {
        return Err(ExportError::Denied("appCache"));
    }
    let dir = match parent.canonicalize() {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ExportError::InvalidPath("the folder does not exist"));
        }
        Err(e) => return Err(failed("resolve the destination folder")(e)),
    };
    if !std::fs::metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return Err(ExportError::InvalidPath("the folder does not exist"));
    }
    // A symlinked folder that leads into the cache is the cache.
    if in_cache(&dir.join(name)) || under_by_identity(&dir, cache_root) {
        return Err(ExportError::Denied("appCache"));
    }
    Ok(Destination {
        dir,
        name: name.to_owned(),
    })
}

fn temp_name(name: &str) -> String {
    let mut end = name.len().min(TMP_NAME_PART);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        ".{}.export-{}-{}.tmp",
        &name[..end],
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Reads the temp file back: its length and SHA-256 must be the Artifact's.
fn verify(dir: &Dir, tmp: &str, sha256: &str, len: u64) -> Result<(), ExportError> {
    let f = dir
        .open_with(tmp, &read_opts())
        .map_err(failed("reopen temp file"))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; super::CHUNK];
    let mut total = 0u64;
    let mut f = f.take(len + 1);
    loop {
        let n = f.read(&mut buf).map_err(failed("read temp file back"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
    }
    if total != len || super::hex(&h.finalize()) != sha256 {
        return Err(ExportError::HashMismatch);
    }
    Ok(())
}

/// Writes `src` as `dir/name` through a temp file in `dir` (see the module
/// docs). At most `len + 1` bytes are read from `src`; the result must have
/// exactly `len` bytes hashing to `sha256`. On failure nothing is left behind
/// and an existing `name` is untouched.
pub(crate) fn safe_write(
    dir: &Dir,
    name: &str,
    src: &mut dyn Read,
    sha256: &str,
    len: u64,
) -> Result<(), ExportError> {
    let tmp = temp_name(name);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    let mut f = dir
        .open_with(&tmp, &opts)
        .map_err(failed("create temp file"))?;
    let written = std::io::copy(&mut src.take(len + 1), &mut f)
        .and_then(|_| f.sync_all())
        .map_err(failed("write temp file"));
    drop(f);
    let r = written
        .and_then(|()| verify(dir, &tmp, sha256, len))
        .and_then(|()| {
            dir.rename(&tmp, dir, name)
                .map_err(failed("rename temp file"))
        });
    match r {
        Ok(()) => {
            // Makes the rename durable where the folder can be synced.
            if let Ok(d) = dir.open(".") {
                let _ = d.sync_all();
            }
            Ok(())
        }
        Err(e) => {
            let _ = dir.remove_file(&tmp);
            Err(e)
        }
    }
}

impl ArtifactStore {
    /// Copies the Artifact's PDF to `chosen` (checked with [`destination`])
    /// and returns `chosen`. Blocking.
    pub fn export_to(&self, a: &ArtifactRecord, chosen: &Path) -> Result<PathBuf, ExportError> {
        let d = destination(chosen, self.cache.root())?;
        let dir = Dir::open_ambient_dir(&d.dir, cap_std::ambient_authority())
            .map_err(failed("open the destination folder"))?;
        if dir.symlink_metadata(&d.name).is_ok_and(|m| m.is_dir()) {
            return Err(ExportError::Denied("directory"));
        }
        let mut src = self
            .open_key(a, &a.pdf_key)
            .map_err(failed("open Artifact"))?;
        safe_write(&dir, &d.name, &mut src, &a.pdf_sha256, a.byte_length)?;
        Ok(chosen.to_path_buf())
    }
}

impl Artifacts {
    /// `artifact_export`: only the current Last Good Artifact of its Main
    /// Document; the dialog proposes `<Main Document stem>.pdf`. `None` when
    /// it was canceled (nothing is written). Blocking: it waits for the user.
    ///
    /// The check runs before the dialog (nothing to choose a place for) and
    /// again after it, because the user can take any time: a Build promoted
    /// meanwhile makes it `NotLastGood`, an Artifact dropped meanwhile
    /// `Unknown`. The second check and the copy run under the Project's
    /// operation lock, which the cache sweep takes too, so the files can't
    /// be swept between the check and the last byte read.
    pub fn export(
        &self,
        project: &ProjectId,
        artifact_id: &str,
        destination: &dyn SaveDestination,
    ) -> Result<Option<PathBuf>, ExportError> {
        let a = uc::exportable(self.repo.as_ref(), project, artifact_id)?;
        let Some(chosen) = destination.choose(&uc::export_file_name(&a.root_tex)) else {
            return Ok(None);
        };
        let _guard = self
            .locks
            .acquire(project.as_str(), &Cancel::default())
            .ok_or_else(|| ExportError::Failed("operation lock: canceled".into()))?;
        let a = uc::exportable(self.repo.as_ref(), project, artifact_id)?;
        self.files.export_to(&a, &chosen).map(Some)
    }
}
