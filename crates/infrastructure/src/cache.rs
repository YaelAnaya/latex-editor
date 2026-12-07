//! App cache layout and retention (ADR-0012, TRD §5):
//!
//! ```text
//! <appCache>/projects/<projectId>/main/<mainKey>/src   persistent snapshot (`snapshot.rs`), with
//!                                                      src/<Main Document dir>/_latex-editor-out
//! <appCache>/projects/<projectId>/artifacts/<buildId>/ manifest (written while preparing), then
//!                                                      immutable PDF + SyncTeX
//! ```
//!
//! Sweep: keep every protected Artifact (Last Good per Main Document, the active
//! candidate, anything open, a Build in flight), plus the most recent ones up to
//! `keep_recent`, then delete the oldest unprotected ones until the quota holds.
//! Only directories that hold a PDF count as Artifacts for `keep_recent`; an
//! unprotected directory without one (the manifest of a Build that never
//! produced a PDF, e.g. after a crash) is deleted. It only ever deletes
//! real directories directly under `artifacts/`; symlinks are skipped, so nothing
//! outside the cache (such as a Project Folder) can be reached.

use application::error::AppErrorKind;
use domain::ids::ProjectId;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub struct CacheManager {
    root: PathBuf,
}

#[derive(Debug, Clone, Copy)]
pub struct SweepPolicy {
    pub keep_recent: usize,
    pub quota_bytes: u64,
}

impl Default for SweepPolicy {
    fn default() -> Self {
        Self {
            keep_recent: 3,
            quota_bytes: 1 << 30,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    pub deleted: Vec<String>,
    pub kept: Vec<String>,
    pub bytes_after: u64,
    /// Protected Artifacts alone exceed the quota; nothing more can be freed.
    pub over_quota: bool,
    /// Directories that could not be deleted (the sweep went on without them).
    pub errors: Vec<String>,
}

fn io(operation: &'static str) -> impl Fn(std::io::Error) -> AppErrorKind {
    move |e| AppErrorKind::Io {
        operation,
        message: e.kind().to_string(),
    }
}

/// The directory holds a PDF (a regular file named `*.pdf`).
fn has_pdf(p: &Path) -> bool {
    std::fs::read_dir(p).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            e.file_type().is_ok_and(|t| t.is_file())
                && e.file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".pdf")
        })
    })
}

/// The process that named a temporary `<pid>-<buildId>` may still be using it:
/// this instance, or another live process with that pid. Unparsable names
/// count as owned (left alone).
fn owner_alive(rest: &str) -> bool {
    let Some(pid) = rest
        .split_once('-')
        .and_then(|(p, _)| p.parse::<u32>().ok())
    else {
        return true;
    };
    pid == std::process::id() || i32::try_from(pid).map_or(true, crate::process::process_alive)
}

fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0, // symlinks and specials are not followed or counted
        })
        .sum()
}

impl CacheManager {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The app cache root (`<appCache>`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn project_dir(&self, project: &ProjectId) -> PathBuf {
        self.root.join("projects").join(project.as_str())
    }

    /// `main_key` identifies a Main Document (e.g. a hash of its relative path); it must be a single path component.
    pub fn main_dir(&self, project: &ProjectId, main_key: &str) -> Result<PathBuf, AppErrorKind> {
        Ok(self
            .project_dir(project)
            .join("main")
            .join(component(main_key)?))
    }

    pub fn artifact_dir(
        &self,
        project: &ProjectId,
        build_id: &str,
    ) -> Result<PathBuf, AppErrorKind> {
        Ok(self
            .project_dir(project)
            .join("artifacts")
            .join(component(build_id)?))
    }

    pub fn sweep(
        &self,
        project: &ProjectId,
        policy: SweepPolicy,
        protected: &HashSet<String>,
    ) -> Result<SweepReport, AppErrorKind> {
        self.sweep_with(project, policy, protected, &|_| false)
    }

    /// Like [`CacheManager::sweep`]; `now_protected(name)` is asked again
    /// right before each directory is deleted, so a Build that became
    /// protected after the set was taken (a fast reopen) keeps its directory.
    /// A deletion that fails is reported in `errors` and the sweep goes on.
    pub fn sweep_with(
        &self,
        project: &ProjectId,
        policy: SweepPolicy,
        protected: &HashSet<String>,
        now_protected: &dyn Fn(&str) -> bool,
    ) -> Result<SweepReport, AppErrorKind> {
        let dir = self.project_dir(project).join("artifacts");
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(SweepReport::default()),
            Err(e) => return Err(io("list artifacts")(e)),
        };
        let mut items: Vec<(String, SystemTime, u64, PathBuf)> = Vec::new();
        let mut report = SweepReport::default();
        let mut keep: Vec<(String, u64, bool, PathBuf)> = Vec::new(); // (name, size, protected, path)
        // Deletes one directory; false when it must stay (protected meanwhile, or the deletion failed).
        let delete = |report: &mut SweepReport, name: &str, path: &Path, recheck: bool| {
            if recheck && now_protected(name) {
                return false;
            }
            match std::fs::remove_dir_all(path) {
                Ok(()) => {
                    report.deleted.push(name.to_owned());
                    true
                }
                Err(e) => {
                    report.errors.push(format!("{name}: {}", e.kind()));
                    false
                }
            }
        };
        for e in rd.flatten() {
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if !meta.is_dir() {
                continue; // never follow or delete symlinks/files here
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(rest) = name.strip_prefix(crate::artifacts::TMP_PREFIX) {
                // A candidate being published (`.tmp-<pid>-<buildId>`): removed
                // only when no live instance owns it.
                if !owner_alive(rest) {
                    delete(&mut report, &name, &e.path(), false);
                }
                continue;
            }
            if !has_pdf(&e.path()) {
                if protected.contains(&name) || !delete(&mut report, &name, &e.path(), true) {
                    keep.push((name, dir_size(&e.path()), true, e.path()));
                }
                continue;
            }
            items.push((
                name,
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                dir_size(&e.path()),
                e.path(),
            ));
        }
        items.sort_by_key(|i| std::cmp::Reverse(i.1)); // newest first
        for (i, (name, _, size, path)) in items.into_iter().enumerate() {
            let is_protected = protected.contains(&name);
            if is_protected || i < policy.keep_recent {
                keep.push((name, size, is_protected, path));
            } else if !delete(&mut report, &name, &path, true) {
                keep.push((name, size, true, path));
            }
        }
        let mut total: u64 = keep.iter().map(|k| k.1).sum();
        // Over quota: drop the oldest unprotected Artifacts first.
        while total > policy.quota_bytes {
            // `keep` ends with the PDF Artifacts, newest first: the last unprotected is the oldest.
            let Some(pos) = keep.iter().rposition(|k| !k.2) else {
                report.over_quota = true;
                break;
            };
            let (name, size, path) = (keep[pos].0.clone(), keep[pos].1, keep[pos].3.clone());
            if delete(&mut report, &name, &path, true) {
                keep.remove(pos);
                total -= size;
            } else {
                keep[pos].2 = true; // stays: protected meanwhile, or could not be deleted
            }
        }
        report.kept = keep.into_iter().map(|k| k.0).collect();
        report.bytes_after = total;
        Ok(report)
    }
}

fn component(s: &str) -> Result<&str, AppErrorKind> {
    let ok = !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(s)
    } else {
        Err(AppErrorKind::InvalidArgument {
            field: "cacheKey",
            reason: "must be [A-Za-z0-9_-]{1,128}".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn artifact(cm: &CacheManager, p: &ProjectId, id: &str, bytes: usize, age_secs: u64) {
        let d = cm.artifact_dir(p, id).unwrap();
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("out.pdf"), vec![b'x'; bytes]).unwrap();
        let t = SystemTime::now() - Duration::from_secs(age_secs);
        std::fs::File::open(&d).unwrap().set_modified(t).unwrap();
    }

    fn pid() -> ProjectId {
        ProjectId::parse("00000000-0000-4000-8000-000000000001").unwrap()
    }

    #[test]
    fn keeps_protected_and_recent_then_enforces_quota() {
        let tmp = tempfile::tempdir().unwrap();
        let cm = CacheManager::new(tmp.path().join("cache"));
        let p = pid();
        for (i, id) in ["b1", "b2", "b3", "b4", "b5", "b6"].iter().enumerate() {
            artifact(&cm, &p, id, 100, 600 - i as u64 * 100); // b6 newest
        }
        let protected: HashSet<String> = ["b1".to_string()].into(); // Last Good, oldest
        let r = cm
            .sweep(
                &p,
                SweepPolicy {
                    keep_recent: 3,
                    quota_bytes: 10_000,
                },
                &protected,
            )
            .unwrap();
        assert_eq!(r.deleted, ["b3", "b2"]);
        let mut kept = r.kept.clone();
        kept.sort();
        assert_eq!(kept, ["b1", "b4", "b5", "b6"]);

        // Quota of 250 bytes: drop oldest unprotected (b4, then b5), never b1.
        let r = cm
            .sweep(
                &p,
                SweepPolicy {
                    keep_recent: 3,
                    quota_bytes: 250,
                },
                &protected,
            )
            .unwrap();
        assert_eq!(r.deleted, ["b4", "b5"]);
        assert_eq!(r.bytes_after, 200);

        // Protected alone over quota: reported, not deleted.
        let r = cm
            .sweep(
                &p,
                SweepPolicy {
                    keep_recent: 0,
                    quota_bytes: 50,
                },
                &protected,
            )
            .unwrap();
        assert!(r.over_quota && r.kept == ["b1"]);
    }

    #[test]
    fn never_reaches_outside_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let cm = CacheManager::new(tmp.path().join("cache"));
        let p = pid();
        let project_folder = tmp.path().join("Tésis");
        std::fs::create_dir_all(&project_folder).unwrap();
        std::fs::write(project_folder.join("main.tex"), "precious").unwrap();
        artifact(&cm, &p, "old", 10, 1000);
        // A symlink planted in the artifacts dir pointing at the Project Folder.
        std::os::unix::fs::symlink(&project_folder, cm.project_dir(&p).join("artifacts/evil"))
            .unwrap();
        let r = cm
            .sweep(
                &p,
                SweepPolicy {
                    keep_recent: 0,
                    quota_bytes: 0,
                },
                &HashSet::new(),
            )
            .unwrap();
        assert_eq!(r.deleted, ["old"]);
        assert_eq!(
            std::fs::read_to_string(project_folder.join("main.tex")).unwrap(),
            "precious"
        );
        assert!(cm.artifact_dir(&p, "../escape").is_err() && cm.main_dir(&p, "a/b").is_err());
    }

    #[test]
    fn directories_without_a_pdf_never_count_as_recent_artifacts() {
        let tmp = tempfile::tempdir().unwrap();
        let cm = CacheManager::new(tmp.path().join("cache"));
        let p = pid();
        for (i, id) in ["a1", "a2", "a3"].iter().enumerate() {
            artifact(&cm, &p, id, 10, 900 - i as u64 * 100);
        }
        // Newer manifest-only directories (failed Builds, a crash, one in flight).
        for (i, id) in ["m1", "m2", "m3", "live"].iter().enumerate() {
            let d = cm.artifact_dir(&p, id).unwrap();
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("manifest.json"), "{}").unwrap();
            let t = SystemTime::now() - Duration::from_secs(10 - i as u64);
            std::fs::File::open(&d).unwrap().set_modified(t).unwrap();
        }
        let protected: HashSet<String> = ["live".to_string()].into();
        let r = cm
            .sweep(
                &p,
                SweepPolicy {
                    keep_recent: 3,
                    quota_bytes: 1 << 30,
                },
                &protected,
            )
            .unwrap();
        let mut deleted = r.deleted.clone();
        deleted.sort();
        assert_eq!(deleted, ["m1", "m2", "m3"]);
        let mut kept = r.kept.clone();
        kept.sort();
        assert_eq!(
            kept,
            ["a1", "a2", "a3", "live"],
            "the three Artifacts survive"
        );
    }

    #[test]
    fn a_directory_protected_after_the_set_was_taken_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let cm = CacheManager::new(tmp.path().join("cache"));
        let p = pid();
        artifact(&cm, &p, "old", 10, 900);
        artifact(&cm, &p, "reopened", 10, 800);
        // A new Build's manifest-only directory, created by a fast reopen.
        let fresh = cm.artifact_dir(&p, "fresh").unwrap();
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::write(fresh.join("manifest.json"), "{}").unwrap();
        let now_protected = |n: &str| n == "fresh" || n == "reopened";
        let r = cm
            .sweep_with(
                &p,
                SweepPolicy {
                    keep_recent: 0,
                    quota_bytes: 0,
                },
                &HashSet::new(),
                &now_protected,
            )
            .unwrap();
        assert_eq!(r.deleted, ["old"]);
        assert!(fresh.join("manifest.json").exists());
        assert!(cm.artifact_dir(&p, "reopened").unwrap().exists());
    }

    #[test]
    fn a_deletion_that_fails_is_reported_and_the_sweep_goes_on() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let cm = CacheManager::new(tmp.path().join("cache"));
        let p = pid();
        artifact(&cm, &p, "stuck", 10, 900);
        artifact(&cm, &p, "old", 10, 800);
        let inner = cm.artifact_dir(&p, "stuck").unwrap().join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("x"), "x").unwrap();
        std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o500)).unwrap();
        let r = cm.sweep(
            &p,
            SweepPolicy {
                keep_recent: 0,
                quota_bytes: 1 << 30,
            },
            &HashSet::new(),
        );
        std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o700)).unwrap();
        let r = r.unwrap();
        assert_eq!(r.deleted, ["old"], "the sweep went on");
        assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
        assert!(r.errors[0].starts_with("stuck"));
        assert!(r.kept.contains(&"stuck".to_owned()));
    }
}
