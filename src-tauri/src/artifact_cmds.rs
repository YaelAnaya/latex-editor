//! PDF commands and Artifact events (M4-05, BACKEND_SCHEMA §4–§5): the
//! candidate of a successful Build is announced on
//! `workspace://artifact-candidate`; the viewer reads it in ranges
//! (`artifact_read_pdf`, raw bytes) and answers `artifact_ack`, which promotes
//! it to Last Good Artifact (`workspace://artifact-ready`) or fails its Build.
//! Every command is scoped to the open Workspace; file access goes only
//! through registered Artifacts. `artifact_export` (M5-02) writes a copy of
//! the Last Good Artifact's PDF where the user chose in the native save
//! dialog.

use crate::{AppState, errors};
use application::artifact::{AckError, AckOutcome, ArtifactRecord, ExportError, Verdict};
use application::ports::SaveDestination;
use contract::artifact::{
    ARTIFACT_CANDIDATE_EVENT, ARTIFACT_READY_EVENT, Artifact, ArtifactAck, ArtifactGetInput,
    ArtifactReadInput, ArtifactStatus, ArtifactStatusInput, ArtifactVerdict, ExportResult,
};
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::event::EventEnvelope;
use domain::ids::ProjectId;
use infrastructure::artifacts::Artifacts;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

/// What the PDF commands share.
pub(crate) struct ArtifactState {
    pub(crate) artifacts: Arc<Artifacts>,
    /// Per event stream: the Workspace generation and the next sequence.
    sequences: Mutex<HashMap<&'static str, (u32, u32)>>,
    /// Build ids of Artifacts the viewer has read, per Project: never swept.
    open: Mutex<HashMap<String, HashSet<String>>>,
    /// True once the startup re-validation of the Last Good Artifacts ended:
    /// until then no command serves an Artifact.
    recovered: Arc<tokio::sync::watch::Sender<bool>>,
}

impl ArtifactState {
    pub(crate) fn new(artifacts: Arc<Artifacts>) -> Self {
        Self {
            artifacts,
            sequences: Mutex::default(),
            open: Mutex::default(),
            recovered: Arc::new(tokio::sync::watch::channel(false).0),
        }
    }

    /// Startup (BACKEND_SCHEMA §6), off the setup path so the window isn't
    /// held: drops never-validated candidates, re-validates every Last Good
    /// Artifact (full hash) and sweeps each Project; then the PDF commands
    /// start answering. `mark_interrupted` has already run.
    pub(crate) fn start_recovery(&self, projects: Vec<ProjectId>) {
        let (artifacts, done) = (self.artifacts.clone(), self.recovered.clone());
        std::thread::spawn(move || {
            match artifacts.startup(&projects) {
                Ok(r) if !r.dropped.is_empty() || r.discarded > 0 || !r.unverified.is_empty() => {
                    eprintln!(
                        "startup: {} Last Good Artifact(s) restored, {} dropped (gone or changed), {} unreadable kept, {} candidate(s) discarded",
                        r.restored.len(),
                        r.dropped.len(),
                        r.unverified.len(),
                        r.discarded
                    );
                }
                Ok(_) => {}
                Err(e) => eprintln!("startup: could not restore Artifacts: {e}"),
            }
            done.send_replace(true);
        });
    }

    /// Waits until the startup re-validation has ended.
    pub(crate) async fn recovered(&self) {
        let mut rx = self.recovered.subscribe();
        let _ = rx.wait_for(|done| *done).await;
    }

    fn next_sequence(&self, event: &'static str, generation: u32) -> u32 {
        let mut s = self.sequences.lock().unwrap_or_else(|p| p.into_inner());
        let entry = s.entry(event).or_insert((generation, 0));
        if entry.0 != generation {
            *entry = (generation, 0);
        }
        let n = entry.1;
        entry.1 = entry.1.wrapping_add(1);
        n
    }

    pub(crate) fn opened(&self, project: &ProjectId, build_id: &str) {
        self.open
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(project.as_str().to_owned())
            .or_default()
            .insert(build_id.to_owned());
    }

    fn take_open(&self, project: &ProjectId) -> HashSet<String> {
        self.open
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(project.as_str())
            .unwrap_or_default()
    }
}

fn to_dto(a: &ArtifactRecord, stale: bool) -> Artifact {
    Artifact {
        id: a.id.clone(),
        build_id: a.build_id.clone(),
        main_document: a.root_tex.clone(),
        byte_length: u32::try_from(a.byte_length).unwrap_or(u32::MAX),
        has_sync_tex: a.synctex_key.is_some(),
        viewer_validated: a.viewer_validated,
        stale,
        built_at: a.created_at.clone(),
    }
}

/// Runs blocking Artifact work (hashing, file reads, SQLite) off the async runtime.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal, "error.internal"))?
}

fn not_found() -> AppError {
    AppError::new(ErrorCode::NotFound, "artifact.notFound")
        .detail("what", DetailValue::Text("artifact".into()))
}

fn status_of(
    artifacts: &Artifacts,
    id: &ProjectId,
    root: &std::path::Path,
    main: Option<String>,
) -> Result<ArtifactStatus, AppError> {
    let Some(main) = main else {
        return Ok(ArtifactStatus {
            main_document: None,
            last_good: None,
            candidate: None,
        });
    };
    let (last_good, candidate) = artifacts.current(id, &main).map_err(errors::to_app_error)?;
    let dto = |a: Option<ArtifactRecord>| a.map(|a| to_dto(&a, artifacts.stale(&a, root)));
    Ok(ArtifactStatus {
        main_document: Some(main),
        last_good: dto(last_good),
        candidate: dto(candidate),
    })
}

/// Emits an Artifact event for the Workspace `generation`, unless it moved on.
fn emit(app: &AppHandle, event: &'static str, project: &ProjectId, generation: u32, a: Artifact) {
    let state = app.state::<AppState>();
    if state.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    let envelope = EventEnvelope {
        project_id: Some(project.as_str().to_owned()),
        workspace_generation: generation,
        sequence: state.artifact.next_sequence(event, generation),
        emitted_at: state.clock.now_utc(),
        payload: a,
    };
    if let Err(e) = app.emit(event, envelope) {
        eprintln!("artifact: emit failed: {e}");
    }
}

/// A Build of the open Workspace ended with a candidate (called by the Build
/// sink, with the scheduler's lock held: the work runs in the background).
pub(crate) fn announce_candidate(app: &AppHandle, project: &str, generation: u32, build_id: &str) {
    let Ok(id) = ProjectId::parse(project) else {
        return;
    };
    let (app, build_id) = (app.clone(), build_id.to_owned());
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let root = match state.projects.get(&id) {
            Ok(Some(p)) => PathBuf::from(p.root_path),
            _ => return,
        };
        let artifacts = state.artifact.artifacts.clone();
        match artifacts.by_build(&id, &build_id) {
            Ok(Some(a)) if !a.viewer_validated => {
                let dto = to_dto(&a, artifacts.stale(&a, &root));
                emit(&app, ARTIFACT_CANDIDATE_EVENT, &id, generation, dto);
            }
            Ok(_) => {}
            Err(e) => eprintln!("artifact: candidate lookup failed: {e}"),
        }
    });
}

/// The Workspace of `project` closed, or another Project opened: its
/// un-acked candidates are discarded at once (never promoted), then its
/// Artifacts are swept in the background, keeping the ones its viewer read.
pub(crate) fn workspace_closed(app: &AppHandle, project: &ProjectId) {
    let state = app.state::<AppState>();
    let artifacts = state.artifact.artifacts.clone();
    if let Err(e) = artifacts.discard_candidates(project) {
        eprintln!("artifact: could not discard candidates: {e}");
    }
    let open = state.artifact.take_open(project);
    let project = project.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = artifacts.close(&project, &open) {
            eprintln!("artifact: cache sweep failed: {e}");
        }
    });
}

/// The Last Good Artifact and the pending candidate of a Main Document (the
/// active one unless `mainDocument` is given): the snapshot taken after
/// subscribing to the Artifact events. The UI shows `lastGood` with its
/// `builtAt` as "Last successful build" when a later Build fails.
#[tauri::command]
pub async fn artifact_status(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<ArtifactStatus, AppError> {
    let input: ArtifactStatusInput = errors::parse_payload(input, "input", 8192)?;
    let (id, _, root, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    state.artifact.recovered().await;
    let main = match input.main_document {
        Some(m) => {
            domain::paths::validate(&m).map_err(|_| {
                AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                    .detail("field", DetailValue::Text("mainDocument".into()))
            })?;
            Some(m)
        }
        None => state.main_doc.get(&id).map_err(errors::to_app_error)?,
    };
    let artifacts = state.artifact.artifacts.clone();
    blocking(move || status_of(&artifacts, &id, &root, main)).await
}

/// Metadata of one Artifact of the open Workspace (`stale` computed now).
#[tauri::command]
pub async fn artifact_get(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<Artifact, AppError> {
    let input: ArtifactGetInput = errors::parse_payload(input, "input", 4096)?;
    let (id, _, root, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    state.artifact.recovered().await;
    let artifacts = state.artifact.artifacts.clone();
    blocking(move || {
        let a = artifacts
            .get(&id, &input.artifact_id)
            .map_err(errors::to_app_error)?
            .ok_or_else(not_found)?;
        Ok(to_dto(&a, artifacts.stale(&a, &root)))
    })
    .await
}

/// TRD §6 `pdf_range`: bytes `begin..end` of a registered Artifact's PDF as
/// a raw `ArrayBuffer` (no JSON, no base64). Only Artifacts of the open
/// Workspace, through their recorded keys; at most 16 MiB per call.
#[tauri::command]
pub async fn artifact_read_pdf(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<tauri::ipc::Response, AppError> {
    let input: ArtifactReadInput = errors::parse_payload(input, "input", 4096)?;
    let (id, _, _, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    state.artifact.recovered().await;
    let artifacts = state.artifact.artifacts.clone();
    let (project, artifact_id) = (id.clone(), input.artifact_id.clone());
    let (a, bytes) = blocking(move || {
        let a = artifacts
            .get(&project, &artifact_id)
            .map_err(errors::to_app_error)?
            .ok_or_else(not_found)?;
        let bytes = artifacts
            .read_pdf(&a, u64::from(input.begin), u64::from(input.end))
            .map_err(errors::to_app_error)?;
        Ok((a, bytes))
    })
    .await?;
    state.artifact.opened(&id, &a.build_id);
    Ok(tauri::ipc::Response::new(bytes))
}

/// The viewer's answer about a candidate. `valid`: promoted to Last Good
/// Artifact in one transaction (after re-checking it is still the active
/// candidate of its Main Document and that its files are unchanged), then
/// `workspace://artifact-ready`. `invalid`: its Build fails with
/// `ARTIFACT_INVALID` and the previous Last Good Artifact stays. Answers the
/// Main Document's Artifacts afterwards. A superseded, canceled or already
/// answered candidate is `CONFLICT` (`artifact.notCandidate`), an unknown one
/// `NOT_FOUND`; nothing changes.
#[tauri::command]
pub async fn artifact_ack(
    app: AppHandle,
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<ArtifactStatus, AppError> {
    let input: ArtifactAck = errors::parse_payload(input, "input", 4096)?;
    let (id, generation, root, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    state.artifact.recovered().await;
    let verdict = match input.verdict {
        ArtifactVerdict::Valid => Verdict::Valid,
        ArtifactVerdict::Invalid => Verdict::Invalid,
    };
    let artifacts = state.artifact.artifacts.clone();
    let (project, artifact_id) = (id.clone(), input.artifact_id.clone());
    let outcome = blocking(move || Ok(artifacts.ack(&project, &artifact_id, verdict))).await?;
    let rejected = |build_id: &str| {
        if let Some(s) = crate::build_cmds::service_for(&state, &id, generation) {
            s.artifact_rejected(build_id);
        }
    };
    let main = match outcome {
        Ok(AckOutcome::Promoted(a)) => {
            let artifacts = state.artifact.artifacts.clone();
            let (r, a2) = (root.clone(), a.clone());
            let dto = blocking(move || Ok(to_dto(&a2, artifacts.stale(&a2, &r)))).await?;
            emit(&app, ARTIFACT_READY_EVENT, &id, generation, dto);
            a.root_tex
        }
        Ok(AckOutcome::Rejected(a)) => {
            rejected(&a.build_id);
            a.root_tex
        }
        Err(AckError::Unknown) => return Err(not_found()),
        Err(AckError::NotCandidate) => {
            return Err(AppError::new(ErrorCode::Conflict, "artifact.notCandidate"));
        }
        Err(AckError::FilesChanged(a)) => {
            rejected(&a.build_id);
            return Err(
                AppError::new(ErrorCode::ArtifactInvalid, "artifact.invalid")
                    .detail("buildId", DetailValue::Text(a.build_id)),
            );
        }
        Err(AckError::Storage(k)) => return Err(errors::to_app_error(k)),
    };
    let artifacts = state.artifact.artifacts.clone();
    blocking(move || status_of(&artifacts, &id, &root, Some(main))).await
}

/// The native save dialog (application port [`SaveDestination`]): proposes
/// the name, filters on PDF. Blocks until the user answers, so it runs off
/// the main thread and off the async runtime, like `pick_folder`.
struct SaveDialog(AppHandle);

impl SaveDestination for SaveDialog {
    fn choose(&self, suggested_name: &str) -> Option<PathBuf> {
        self.0
            .dialog()
            .file()
            .set_file_name(suggested_name)
            .add_filter("PDF", &["pdf"])
            .blocking_save_file()
            .and_then(|p| p.into_path().ok())
    }
}

/// The single mapping of export failures to `AppError`. None is retryable:
/// trying again without changing the destination fails the same way.
pub(crate) fn export_error(e: ExportError) -> AppError {
    let failed = || AppError::new(ErrorCode::IoError, "artifact.exportFailed");
    match e {
        ExportError::Unknown => not_found(),
        ExportError::NotLastGood => AppError::new(ErrorCode::Conflict, "artifact.notLastGood"),
        ExportError::Extension => {
            AppError::new(ErrorCode::InvalidArgument, "artifact.exportExtension")
                .detail("field", DetailValue::Text("destination".into()))
        }
        ExportError::InvalidPath(reason) => {
            AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                .detail("field", DetailValue::Text("destination".into()))
                .detail("reason", DetailValue::Text(reason.into()))
        }
        ExportError::Denied(reason) => {
            AppError::new(ErrorCode::PathDenied, "artifact.exportDenied")
                .detail("reason", DetailValue::Text(reason.into()))
        }
        ExportError::HashMismatch => {
            eprintln!("export: the copy did not match the Artifact; nothing was written");
            failed().detail("reason", DetailValue::Text("hashMismatch".into()))
        }
        ExportError::Failed(message) => {
            eprintln!("export: {message}");
            failed()
        }
        ExportError::Storage(k) => errors::to_app_error(k),
    }
}

/// Writes a copy of the Last Good Artifact's PDF where the user chooses in
/// the native save dialog (proposed: `<Main Document stem>.pdf`); null when
/// the dialog was canceled. Only the current Last Good Artifact of its Main
/// Document is exported (`CONFLICT` `artifact.notLastGood` otherwise, checked
/// before the dialog and again after it; `NOT_FOUND` if it went meanwhile).
/// The destination never comes from the renderer; a
/// `.pdf` name is required (`artifact.exportExtension`), and the app cache or
/// a folder are refused (`PATH_DENIED` `artifact.exportDenied`). The copy is
/// hashed against the Artifact before it replaces anything (`IO_ERROR`
/// `artifact.exportFailed`, `reason: hashMismatch` when it differed).
#[tauri::command]
pub async fn artifact_export(
    app: AppHandle,
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<Option<ExportResult>, AppError> {
    let input: ArtifactGetInput = errors::parse_payload(input, "input", 4096)?;
    let (id, _, _, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    state.artifact.recovered().await;
    // Held like the viewer's PDF for as long as the Workspace is open: a
    // sweep while the dialog is up keeps its files (the export re-checks
    // that it is still the Last Good Artifact after the dialog anyway).
    crate::sync_cmds::pin(&state, &id, &input.artifact_id).await;
    let artifacts = state.artifact.artifacts.clone();
    let dialog = SaveDialog(app);
    let written = blocking(move || {
        artifacts
            .export(&id, &input.artifact_id, &dialog)
            .map_err(export_error)
    })
    .await?;
    written
        .map(|p| {
            p.to_str()
                .map(|path| ExportResult {
                    path: path.to_owned(),
                })
                .ok_or_else(|| export_error(ExportError::InvalidPath("the path is not UTF-8")))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use contract::error::DetailValue::Text;

    #[test]
    fn export_errors_map_to_the_contract() {
        for (err, code, key) in [
            (
                ExportError::Unknown,
                ErrorCode::NotFound,
                "artifact.notFound",
            ),
            (
                ExportError::NotLastGood,
                ErrorCode::Conflict,
                "artifact.notLastGood",
            ),
            (
                ExportError::Extension,
                ErrorCode::InvalidArgument,
                "artifact.exportExtension",
            ),
            (
                ExportError::InvalidPath("the folder does not exist"),
                ErrorCode::InvalidArgument,
                "error.invalidArgument",
            ),
            (
                ExportError::Denied("appCache"),
                ErrorCode::PathDenied,
                "artifact.exportDenied",
            ),
            (
                ExportError::HashMismatch,
                ErrorCode::IoError,
                "artifact.exportFailed",
            ),
            (
                ExportError::Failed("write temp file: StorageFull".into()),
                ErrorCode::IoError,
                "artifact.exportFailed",
            ),
        ] {
            let e = export_error(err);
            assert_eq!((e.code, e.message_key.as_str()), (code, key));
            assert!(!e.retryable, "{key}");
        }
        let d = export_error(ExportError::HashMismatch).details.unwrap();
        assert_eq!(d["reason"], Text("hashMismatch".into()));
        let d = export_error(ExportError::Denied("appCache"))
            .details
            .unwrap();
        assert_eq!(d["reason"], Text("appCache".into()));
        let e = export_error(ExportError::Failed("/Users/someone/secret: x".into()));
        assert!(
            !serde_json::to_string(&e).unwrap().contains("secret"),
            "OS messages and paths stay out of the payload"
        );
    }
}
