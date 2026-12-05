//! Persistent build directory (ADR-0012): the Project Folder is mirrored into
//! `<build_dir>/src` by content hash; auxiliary output lives in
//! `src/_latex-editor-out` and survives between Builds.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Output directory, relative to the snapshot root. It sits *inside* the
/// snapshot so TeX can run with `openin_any=p`/`openout_any=p` (cwd tree only).
pub const OUT_DIR: &str = "_latex-editor-out";
const STATE_FILE: &str = "snapshot-state.json";
const SKIP_DIRS: &[&str] = &[".git", ".hg", ".svn", OUT_DIR, "node_modules"];

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_files: usize,
    pub max_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_files: 10_000, max_bytes: 512 * 1024 * 1024 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct SyncReport {
    pub entries: Vec<Entry>,
    pub copied: usize,
    pub deleted: usize,
    pub unchanged: usize,
    pub skipped: Vec<String>,
}

pub fn sha256_file(p: &Path) -> Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Regular files of the Project Folder (symlinks and special files skipped).
fn scan(project: &Path, limits: Limits, skipped: &mut Vec<String>) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    let mut total = 0u64;
    let walker = WalkDir::new(project).follow_links(false).sort_by_file_name().into_iter().filter_entry(|e| {
        !(e.file_type().is_dir() && e.depth() > 0 && SKIP_DIRS.iter().any(|s| e.file_name() == *s))
    });
    for e in walker {
        let e = e?;
        let rel = e.path().strip_prefix(project)?.to_string_lossy().replace('\\', "/");
        if e.file_type().is_symlink() {
            skipped.push(format!("symlink: {rel}"));
            continue;
        }
        if !e.file_type().is_file() {
            if !e.file_type().is_dir() {
                skipped.push(format!("special file: {rel}"));
            }
            continue;
        }
        let size = e.metadata()?.len();
        total += size;
        if out.len() + 1 > limits.max_files || total > limits.max_bytes {
            bail!("project exceeds snapshot limits ({} files / {} bytes)", limits.max_files, limits.max_bytes);
        }
        out.push(Entry { sha256: sha256_file(e.path())?, path: rel, size });
    }
    Ok(out)
}

/// Mirrors `project` into `src` by hash. Retries once if the project changed
/// while copying; fails if it changes again.
pub fn sync(project: &Path, build_dir: &Path, limits: Limits) -> Result<SyncReport> {
    for attempt in 0..2 {
        let report = sync_once(project, build_dir, limits)?;
        let mut skipped = Vec::new();
        let after = scan(project, limits, &mut skipped)?;
        if after == report.entries {
            return Ok(report);
        }
        if attempt == 1 {
            bail!("the Project Folder kept changing while it was being snapshotted");
        }
    }
    unreachable!()
}

fn sync_once(project: &Path, build_dir: &Path, limits: Limits) -> Result<SyncReport> {
    let src = build_dir.join("src");
    std::fs::create_dir_all(&src)?;
    let state_path = build_dir.join(STATE_FILE);
    let previous: BTreeMap<String, String> = std::fs::read(&state_path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<Entry>>(&b).ok())
        .map(|v| v.into_iter().map(|e| (e.path, e.sha256)).collect())
        .unwrap_or_default();

    let mut report = SyncReport::default();
    let entries = scan(project, limits, &mut report.skipped)?;
    let current: BTreeMap<&str, &Entry> = entries.iter().map(|e| (e.path.as_str(), e)).collect();

    for e in &entries {
        let dst = src.join(&e.path);
        if previous.get(&e.path) == Some(&e.sha256) && dst.is_file() {
            report.unchanged += 1;
            continue;
        }
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = dst.with_extension(format!("{}.tmp-sync", dst.extension().and_then(|x| x.to_str()).unwrap_or("")));
        std::fs::copy(project.join(&e.path), &tmp).with_context(|| format!("copy {}", e.path))?;
        std::fs::rename(&tmp, &dst)?;
        report.copied += 1;
    }
    for old in previous.keys() {
        if !current.contains_key(old.as_str()) {
            let _ = std::fs::remove_file(src.join(old));
            report.deleted += 1;
        }
    }
    std::fs::write(&state_path, serde_json::to_vec(&entries)?)?;
    report.entries = entries;
    Ok(report)
}

pub fn out_dir(build_dir: &Path) -> PathBuf {
    build_dir.join("src").join(OUT_DIR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_sync_copies_only_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("p");
        let build = tmp.path().join("b");
        std::fs::create_dir_all(project.join("chapters")).unwrap();
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::write(project.join("main.tex"), "a").unwrap();
        std::fs::write(project.join("chapters/one.tex"), "b").unwrap();
        std::fs::write(project.join(".git/HEAD"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", project.join("hosts.tex")).unwrap();

        let r = sync(&project, &build, Limits::default()).unwrap();
        assert_eq!((r.copied, r.unchanged, r.deleted), (2, 0, 0));
        assert!(!build.join("src/.git").exists(), ".git excluded");
        #[cfg(unix)]
        assert!(r.skipped.iter().any(|s| s.contains("hosts.tex")) && !build.join("src/hosts.tex").exists(), "symlink skipped");

        std::fs::create_dir_all(out_dir(&build)).unwrap();
        std::fs::write(out_dir(&build).join("main.aux"), "aux").unwrap();
        std::fs::write(project.join("main.tex"), "a2").unwrap();
        std::fs::remove_file(project.join("chapters/one.tex")).unwrap();
        let r = sync(&project, &build, Limits::default()).unwrap();
        assert_eq!((r.copied, r.unchanged, r.deleted), (1, 0, 1));
        assert_eq!(std::fs::read_to_string(build.join("src/main.tex")).unwrap(), "a2");
        assert!(!build.join("src/chapters/one.tex").exists());
        assert!(out_dir(&build).join("main.aux").exists(), "aux files survive between Builds");

        let r = sync(&project, &build, Limits::default()).unwrap();
        assert_eq!((r.copied, r.unchanged), (0, 1));
    }

    #[test]
    fn enforces_limits() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        for i in 0..3 {
            std::fs::write(project.join(format!("{i}.tex")), "x").unwrap();
        }
        let err = sync(&project, &tmp.path().join("b"), Limits { max_files: 2, max_bytes: 1 << 20 }).unwrap_err();
        assert!(err.to_string().contains("limits"));
    }
}
