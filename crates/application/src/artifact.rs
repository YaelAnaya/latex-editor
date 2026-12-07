//! Artifact candidates and the Last Good Artifact per Main Document (M4-05,
//! FR-06/FR-09, ADR-0012, BACKEND_SCHEMA §2).
//!
//! A Build that exits 0 with a structurally valid PDF publishes an immutable
//! candidate (`artifacts/<buildId>/`: PDF, SyncTeX, manifest; `artifact` row
//! with `viewer_validated = 0`; the Build stays `validating`). Only the
//! viewer's ack promotes it, in one transaction: `viewer_validated`, Build
//! `succeeded` and `last_good_artifact` for `(projectId, rootTex)`. The ack is
//! never trusted for permissions: the backend checks that the candidate is
//! still the active one of its Main Document and re-checks its files. A
//! failed, canceled, superseded or rejected Build never touches the Last Good
//! Artifact; one Main Document never touches another's.

use crate::error::AppErrorKind;
use crate::ports::{BuildJob, BuildManifest, ManifestEntry, PreparedSnapshot};
use domain::build::Status;
use domain::ids::ProjectId;
use std::path::Path;

/// An `artifact` row with what it is about (its Build's Main Document and status).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRecord {
    pub id: String,
    pub project_id: ProjectId,
    pub build_id: String,
    /// `build.root_tex` of the Build that produced it.
    pub root_tex: String,
    /// Keys relative to the Project's cache directory (`artifacts/<buildId>/<job>.pdf`).
    pub pdf_key: String,
    pub synctex_key: Option<String>,
    pub pdf_sha256: String,
    pub byte_length: u64,
    pub viewer_validated: bool,
    /// When the candidate was registered (UTC ISO 8601): the Build's timestamp.
    pub created_at: String,
    pub build_status: Status,
}

/// A candidate about to be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewArtifact {
    pub id: String,
    pub project_id: ProjectId,
    pub build_id: String,
    pub pdf_key: String,
    pub synctex_key: Option<String>,
    pub pdf_sha256: String,
    pub byte_length: u64,
    pub created_at: String,
}

/// What the files of a candidate became once copied into the Artifact directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedFiles {
    pub pdf_key: String,
    pub synctex_key: Option<String>,
    pub pdf_sha256: String,
    pub byte_length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishError {
    /// No PDF, or one that is not structurally a PDF (`ARTIFACT_INVALID`).
    Invalid(String),
    /// Copying or recording failed (`IO_ERROR`).
    Io(String),
}

impl PublishError {
    /// The `build.error_code` of a Build whose candidate could not be published.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "ARTIFACT_INVALID",
            Self::Io(_) => "IO_ERROR",
        }
    }
}

/// Port: `artifact` and `last_good_artifact` rows. Every method that changes
/// a Build's status does so only while it is `validating`, in one transaction,
/// so concurrent acks, closes and supersedes have exactly one winner.
pub trait ArtifactRepository: Send + Sync {
    /// Registers a candidate for its Build, which must be `validating`, and
    /// supersedes every older un-acked candidate of the same Main Document
    /// (their Builds become `canceled`, their rows go). Returns the superseded
    /// Build ids, whose files the caller removes.
    fn insert_candidate(&self, a: &NewArtifact, now: &str) -> Result<Vec<String>, AppErrorKind>;
    fn get(
        &self,
        project: &ProjectId,
        artifact_id: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind>;
    /// The Artifact of one Build.
    fn by_build(
        &self,
        project: &ProjectId,
        build_id: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind>;
    /// The un-acked candidate of a Main Document (its Build is `validating`).
    fn candidate(
        &self,
        project: &ProjectId,
        root_tex: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind>;
    fn last_good(
        &self,
        project: &ProjectId,
        root_tex: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind>;
    /// Every Last Good Artifact (of one Project, or of all of them).
    fn last_good_all(
        &self,
        project: Option<&ProjectId>,
    ) -> Result<Vec<ArtifactRecord>, AppErrorKind>;
    /// One transaction: `viewer_validated = 1`, Build `succeeded` (with
    /// `finished_at`), `last_good_artifact` of the Build's `root_tex` points
    /// at it. False, changing nothing, unless it is an un-acked candidate
    /// whose Build is still `validating`.
    fn promote(
        &self,
        project: &ProjectId,
        artifact_id: &str,
        now: &str,
    ) -> Result<bool, AppErrorKind>;
    /// The viewer could not open it (or its files no longer match): its
    /// Build fails with `ARTIFACT_INVALID` and the row goes. False, changing
    /// nothing, unless it is an un-acked candidate still `validating`.
    fn reject(
        &self,
        project: &ProjectId,
        artifact_id: &str,
        now: &str,
    ) -> Result<bool, AppErrorKind>;
    /// Discards un-acked candidates (all of the Project's, or one Build's):
    /// their Builds become `canceled`, their rows go. Returns the Build ids.
    fn discard(
        &self,
        project: &ProjectId,
        build_id: Option<&str>,
        now: &str,
    ) -> Result<Vec<String>, AppErrorKind>;
    /// Rows never validated whose Build is no longer `validating` (canceled
    /// after publishing, interrupted by a crash): deleted. Returns
    /// `(project, build id)` so their files can go too.
    fn drop_unvalidated(
        &self,
        project: Option<&ProjectId>,
    ) -> Result<Vec<(ProjectId, String)>, AppErrorKind>;
    /// Deletes an Artifact whose files are gone; a Last Good pointer to it
    /// goes with it (foreign key cascade).
    fn drop_artifact(&self, project: &ProjectId, artifact_id: &str) -> Result<(), AppErrorKind>;
    /// The Artifact's SyncTeX file is gone: record it without one (`hasSyncTex: false`).
    fn clear_synctex(&self, project: &ProjectId, artifact_id: &str) -> Result<(), AppErrorKind>;
    /// Build ids the cache sweep must keep: every Last Good Artifact, the
    /// un-acked candidates and Builds in flight (`preparing/running/validating`).
    fn protected_builds(&self, project: &ProjectId) -> Result<Vec<String>, AppErrorKind>;
}

/// Port: the immutable files of Artifacts in the cache.
pub trait ArtifactFiles: Send + Sync {
    /// Validates the Build's PDF in its output directory (header, non-empty,
    /// structure), then copies PDF, SyncTeX (if the engine wrote one) and the
    /// manifest into `artifacts/<buildId>/` through a temp directory and a
    /// rename. Blocking.
    fn publish(
        &self,
        job: &BuildJob,
        snapshot: &PreparedSnapshot,
    ) -> Result<PublishedFiles, PublishError>;
    /// The PDF is there with the recorded length and SHA-256, and so is the
    /// SyncTeX file if one was recorded. Blocking.
    fn verify(&self, a: &ArtifactRecord) -> bool {
        self.check(a) == FileCheck::Ok
    }
    /// What is on disk for the Artifact now. Blocking (hashes the PDF).
    fn check(&self, a: &ArtifactRecord) -> FileCheck;
    /// Bytes `begin..end` of the PDF (`end` exclusive, clamped to its length).
    fn read_pdf(&self, a: &ArtifactRecord, begin: u64, end: u64) -> Result<Vec<u8>, AppErrorKind>;
    /// The manifest of the Build that produced it.
    fn manifest(&self, a: &ArtifactRecord) -> Result<BuildManifest, AppErrorKind>;
    /// Deletes `artifacts/<buildId>/` (never anything outside the cache).
    fn remove(&self, project: &ProjectId, build_id: &str);
}

/// The files of an Artifact compared with its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCheck {
    /// The PDF is there with its length and SHA-256, and so is the SyncTeX file if recorded.
    Ok,
    /// The PDF holds, but the recorded SyncTeX file is gone.
    SyncTexMissing,
    /// The PDF (or the Artifact's directory) is not there.
    Gone,
    /// Length or hash differ, or a link or another kind of file is in its place.
    Changed,
    /// It could not be read (permissions, I/O): nothing can be concluded.
    Unreadable,
}

/// Port: what the Project Folder holds now, as the snapshot would copy it
/// (same exclusions), with SHA-256 per file. Blocking.
pub trait ProjectScanner: Send + Sync {
    fn entries(&self, project: &ProjectId, root: &Path)
    -> Result<Vec<ManifestEntry>, AppErrorKind>;
}

/// Port used by the Build executor once latexmk exited 0 (`validating`):
/// registers the Build's candidate, or discards it when the Build was
/// canceled meanwhile. Blocking.
pub trait CandidatePublisher: Send + Sync {
    fn publish(&self, job: &BuildJob, snapshot: &PreparedSnapshot) -> Result<(), PublishError>;
    fn discard(&self, project: &ProjectId, build_id: &str);
}

/// Registers the Build's candidate (executor, `validating` phase). Older
/// un-acked candidates of the same Main Document are superseded and their
/// files removed. On failure nothing of this Build is left in `artifacts/`.
pub fn publish_candidate(
    files: &dyn ArtifactFiles,
    repo: &dyn ArtifactRepository,
    artifact_id: String,
    now: &str,
    job: &BuildJob,
    snapshot: &PreparedSnapshot,
) -> Result<(), PublishError> {
    let published = files.publish(job, snapshot)?;
    let record = NewArtifact {
        id: artifact_id,
        project_id: job.plan.project_id.clone(),
        build_id: job.build_id.clone(),
        pdf_key: published.pdf_key,
        synctex_key: published.synctex_key,
        pdf_sha256: published.pdf_sha256,
        byte_length: published.byte_length,
        created_at: now.to_owned(),
    };
    match repo.insert_candidate(&record, now) {
        Ok(superseded) => {
            for b in superseded {
                files.remove(&job.plan.project_id, &b);
            }
            Ok(())
        }
        Err(e) => {
            files.remove(&job.plan.project_id, &job.build_id);
            Err(PublishError::Io(e.to_string()))
        }
    }
}

/// The viewer's answer about a candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// PDF.js opened it.
    Valid,
    /// PDF.js could not open it.
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AckOutcome {
    /// It is now the Last Good Artifact of its Main Document.
    Promoted(ArtifactRecord),
    /// The viewer rejected it: its Build failed with `ARTIFACT_INVALID`; the
    /// previous Last Good Artifact stays.
    Rejected(ArtifactRecord),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AckError {
    /// No such Artifact in this Project.
    Unknown,
    /// Superseded, canceled, already answered, or its Build ended otherwise:
    /// nothing changes.
    NotCandidate,
    /// A `valid` ack for files that no longer match what was registered: the
    /// Build failed with `ARTIFACT_INVALID` instead.
    FilesChanged(Box<ArtifactRecord>),
    Storage(AppErrorKind),
}

impl From<AppErrorKind> for AckError {
    fn from(e: AppErrorKind) -> Self {
        Self::Storage(e)
    }
}

/// `artifact_ack`: promotes or rejects the active candidate of a Main Document.
pub fn ack(
    repo: &dyn ArtifactRepository,
    files: &dyn ArtifactFiles,
    project: &ProjectId,
    artifact_id: &str,
    verdict: Verdict,
    now: &str,
) -> Result<AckOutcome, AckError> {
    let a = repo.get(project, artifact_id)?.ok_or(AckError::Unknown)?;
    let active = repo
        .candidate(project, &a.root_tex)?
        .is_some_and(|c| c.id == a.id);
    if a.viewer_validated || a.build_status != Status::Validating || !active {
        return Err(AckError::NotCandidate);
    }
    let reject = |a: ArtifactRecord| -> Result<ArtifactRecord, AckError> {
        if !repo.reject(project, &a.id, now)? {
            return Err(AckError::NotCandidate);
        }
        files.remove(project, &a.build_id);
        Ok(a)
    };
    match verdict {
        Verdict::Invalid => reject(a).map(AckOutcome::Rejected),
        Verdict::Valid if !files.verify(&a) => Err(AckError::FilesChanged(Box::new(reject(a)?))),
        Verdict::Valid => {
            if !repo.promote(project, &a.id, now)? {
                return Err(AckError::NotCandidate);
            }
            Ok(AckOutcome::Promoted(ArtifactRecord {
                viewer_validated: true,
                build_status: Status::Succeeded,
                ..a
            }))
        }
    }
}

/// The Workspace closed (or one Build's result must not count): its un-acked
/// candidates are discarded, never promoted, and their files removed.
pub fn discard_candidates(
    repo: &dyn ArtifactRepository,
    files: &dyn ArtifactFiles,
    project: &ProjectId,
    build_id: Option<&str>,
    now: &str,
) -> Result<Vec<String>, AppErrorKind> {
    let gone = repo.discard(project, build_id, now)?;
    for b in &gone {
        files.remove(project, b);
    }
    Ok(gone)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Recovery {
    /// Last Good Artifacts whose PDF is there with its hash (a SyncTeX file
    /// that went missing is dropped from the record, the PDF kept).
    pub restored: Vec<ArtifactRecord>,
    /// Last Good Artifacts that could not be read (I/O, permissions): kept as
    /// they are; reads re-check them.
    pub unverified: Vec<ArtifactRecord>,
    /// Last Good Artifacts dropped because their files are gone or changed.
    pub dropped: Vec<ArtifactRecord>,
    /// Candidates never validated (interrupted, canceled late) that were removed.
    pub discarded: usize,
}

/// Startup (BACKEND_SCHEMA §6), after `mark_interrupted`: candidates that
/// were never validated go; each Last Good Artifact is re-validated
/// (existence, length, `pdf_sha256`). Only a PDF that is gone or differs
/// drops it (and its pointer, cleanly); one that can't be read is kept; a
/// missing SyncTeX file only clears `synctex_key`. Nothing is rebuilt.
pub fn recover(
    repo: &dyn ArtifactRepository,
    files: &dyn ArtifactFiles,
) -> Result<Recovery, AppErrorKind> {
    let mut r = Recovery::default();
    for (project, build) in repo.drop_unvalidated(None)? {
        files.remove(&project, &build);
        r.discarded += 1;
    }
    for a in repo.last_good_all(None)? {
        match files.check(&a) {
            FileCheck::Ok => r.restored.push(a),
            FileCheck::SyncTexMissing => {
                repo.clear_synctex(&a.project_id, &a.id)?;
                r.restored.push(ArtifactRecord {
                    synctex_key: None,
                    ..a
                });
            }
            FileCheck::Gone | FileCheck::Changed => {
                repo.drop_artifact(&a.project_id, &a.id)?;
                r.dropped.push(a);
            }
            FileCheck::Unreadable => r.unverified.push(a),
        }
    }
    Ok(r)
}

/// Stale (FR-09, TRD §5): some Project Folder file differs from what the
/// Build compiled (changed, removed or added). Unsaved buffers never count:
/// only the disk is compared.
pub fn is_stale(manifest: &[ManifestEntry], now: &[ManifestEntry]) -> bool {
    let mut a: Vec<(&str, &str)> = manifest
        .iter()
        .map(|e| (e.path.as_str(), e.sha256.as_str()))
        .collect();
    let mut b: Vec<(&str, &str)> = now
        .iter()
        .map(|e| (e.path.as_str(), e.sha256.as_str()))
        .collect();
    a.sort_unstable();
    b.sort_unstable();
    a != b
}

/// Whether the Artifact is Stale now; when the Project can't be read it is
/// reported Stale (the PDF may not match the disk).
pub fn stale(
    files: &dyn ArtifactFiles,
    scanner: &dyn ProjectScanner,
    a: &ArtifactRecord,
    root: &Path,
) -> bool {
    let Ok(manifest) = files.manifest(a) else {
        return true;
    };
    match scanner.entries(&a.project_id, root) {
        Ok(now) => is_stale(&manifest.entries, &now),
        Err(_) => true,
    }
}

/// Why `artifact_export` (M5-02) wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    /// No such Artifact in this Project (`NOT_FOUND`).
    Unknown,
    /// Not the current Last Good Artifact of its Main Document: a candidate,
    /// a rejected one or one a newer Last Good Artifact replaced (`CONFLICT`).
    NotLastGood,
    /// The chosen name does not end in `.pdf`. Refused rather than appended:
    /// the dialog never confirmed overwriting the appended name.
    Extension,
    /// The chosen path can't be used as given (not absolute, no file name, not
    /// UTF-8, its folder is missing).
    InvalidPath(&'static str),
    /// A destination that must never be written (`PATH_DENIED`): `appCache`
    /// (inside the app cache, where Artifacts live) or `directory`.
    Denied(&'static str),
    /// The copy read back differs from the Artifact's `pdf_sha256` or length.
    HashMismatch,
    /// Writing failed; nothing was left behind and an existing file is intact.
    Failed(String),
    Storage(AppErrorKind),
}

impl From<AppErrorKind> for ExportError {
    fn from(e: AppErrorKind) -> Self {
        Self::Storage(e)
    }
}

/// Only what the viewer shows as the result of the last successful Build can
/// be exported: the current Last Good Artifact of its Main Document, which
/// the viewer validated. Checked before the save dialog is shown.
pub fn exportable(
    repo: &dyn ArtifactRepository,
    project: &ProjectId,
    artifact_id: &str,
) -> Result<ArtifactRecord, ExportError> {
    let a = repo
        .get(project, artifact_id)?
        .ok_or(ExportError::Unknown)?;
    let current = repo
        .last_good(project, &a.root_tex)?
        .is_some_and(|lg| lg.id == a.id);
    if !current || !a.viewer_validated {
        return Err(ExportError::NotLastGood);
    }
    Ok(a)
}

/// The file name the save dialog proposes: `<Main Document stem>.pdf`.
pub fn export_file_name(root_tex: &str) -> String {
    let file = root_tex.rsplit('/').next().unwrap_or_default();
    let stem = match file.rfind('.') {
        Some(i) if i > 0 => &file[..i],
        _ => file,
    };
    if stem.is_empty() {
        "document.pdf".to_owned()
    } else {
        format!("{stem}.pdf")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_export_name_is_the_main_document_stem() {
        assert_eq!(export_file_name("main.tex"), "main.pdf");
        assert_eq!(export_file_name("capítulos/Reporte ñ.tex"), "Reporte ñ.pdf");
        assert_eq!(export_file_name("a.b.tex"), "a.b.pdf");
        assert_eq!(export_file_name("noext"), "noext.pdf");
        assert_eq!(export_file_name(""), "document.pdf");
    }

    fn e(path: &str, sha: &str) -> ManifestEntry {
        ManifestEntry {
            path: path.into(),
            sha256: sha.into(),
        }
    }

    #[test]
    fn stale_when_a_file_changed_was_removed_or_added() {
        let built = [e("main.tex", "a"), e("ch/1.tex", "b")];
        assert!(!is_stale(&built, &[e("ch/1.tex", "b"), e("main.tex", "a")]));
        assert!(is_stale(&built, &[e("main.tex", "a"), e("ch/1.tex", "c")]));
        assert!(is_stale(&built, &[e("main.tex", "a")]));
        assert!(is_stale(
            &built,
            &[e("main.tex", "a"), e("ch/1.tex", "b"), e("new.tex", "d")]
        ));
    }

    #[test]
    fn publish_errors_map_to_build_error_codes() {
        assert_eq!(
            PublishError::Invalid("noEof".into()).error_code(),
            "ARTIFACT_INVALID"
        );
        assert_eq!(PublishError::Io("disk".into()).error_code(), "IO_ERROR");
    }
}
