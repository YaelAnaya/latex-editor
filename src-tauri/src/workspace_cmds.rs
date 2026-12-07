//! Workspace commands (FR-01). Folders are always chosen in native dialogs shown
//! from Rust or come from the database (recents): the renderer never supplies a
//! filesystem path (TRD §9).

use crate::{AppState, dto, errors};
use application::workspace::{self, Deps, Opened, WorkspaceError, WorkspaceState};
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::event::EventEnvelope;
use contract::files as cf;
use contract::workspace as cw;
use domain::ids::ProjectId;
use domain::project::Project;
use domain::template::{TemplateLanguage, TemplateOptions};
use infrastructure::watcher::{Batch, ChangeKind, ProjectWatcher};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

fn deps(state: &AppState) -> Deps<'_> {
    Deps {
        projects: state.projects.as_ref(),
        main_doc: state.main_doc.as_ref(),
        trust: state.trust.as_ref(),
        folders: state.folders.as_ref(),
        locks: state.locks.as_ref(),
        clock: state.clock.as_ref(),
        ids: state.ids.as_ref(),
    }
}

pub fn workspace_error(e: WorkspaceError) -> AppError {
    let text = |k: &str| AppError::new(ErrorCode::Conflict, k);
    match e {
        WorkspaceError::FolderNotFound => {
            AppError::new(ErrorCode::NotFound, "error.folderNotFound")
        }
        WorkspaceError::NotADirectory => {
            AppError::new(ErrorCode::InvalidArgument, "error.notADirectory")
        }
        WorkspaceError::Locked => AppError::new(ErrorCode::ProjectBusy, "error.projectLocked"),
        WorkspaceError::NotEmpty => text("error.folderNotEmpty"),
        WorkspaceError::FolderInUse => text("error.folderInUse"),
        WorkspaceError::FolderReplaced => text("error.folderReplaced"),
        WorkspaceError::ProjectNotFound => AppError::new(ErrorCode::NotFound, "error.notFound")
            .detail("what", DetailValue::Text("project".into())),
        WorkspaceError::InvalidMainDocument(reason) => {
            AppError::new(ErrorCode::InvalidArgument, "error.invalidMainDocument")
                .detail("reason", DetailValue::Text(reason))
        }
        WorkspaceError::Storage(k) => errors::to_app_error(k),
    }
}

fn summary(p: &Project, missing: bool, recovery_drafts: u32) -> cw::ProjectSummary {
    cw::ProjectSummary {
        id: p.id.as_str().into(),
        display_name: p.display_name.clone(),
        root_path: p.root_path.clone(),
        last_opened_at: p.last_opened_at.clone(),
        trusted: p.trusted,
        missing,
        recovery_drafts,
    }
}

fn drafts_of(state: &AppState, id: &ProjectId) -> u32 {
    state
        .drafts
        .counts()
        .ok()
        .and_then(|c| c.get(id.as_str()).copied())
        .unwrap_or(0)
}

fn to_dto(state: &AppState, s: WorkspaceState) -> Result<cw::WorkspaceState, AppError> {
    let caps = application::trust::capabilities(state.trust.as_ref(), &s.project.id)
        .map_err(errors::trust_error)?;
    Ok(cw::WorkspaceState {
        project: summary(&s.project, false, drafts_of(state, &s.project.id)),
        main_document: s.main_document,
        candidates: s.candidates,
        trust_prompt: s.trust_prompt,
        capabilities: dto::capabilities_to_dto(caps),
        settings: dto::project_settings_to_dto(
            application::build::settings(state.project_settings.as_ref(), &s.project.id)
                .map_err(errors::to_app_error)?,
        ),
    })
}

fn fs_changed(b: Batch) -> cf::FsChanged {
    cf::FsChanged {
        rescan: b.rescan,
        changes: b
            .changes
            .into_iter()
            .map(|c| {
                let (kind, disk_hash) = match c.kind {
                    ChangeKind::File { disk_hash } => (cf::FsChangeKind::File, disk_hash),
                    ChangeKind::Dir => (cf::FsChangeKind::Dir, None),
                    ChangeKind::Removed => (cf::FsChangeKind::Removed, None),
                    ChangeKind::Other => (cf::FsChangeKind::Other, None),
                };
                cf::FsChange {
                    path: c.path,
                    kind,
                    disk_hash,
                }
            })
            .collect(),
    }
}

/// Watches the Project Folder and emits `workspace://fs-changed` with a sequence
/// per Workspace generation. Batches that outlive their Workspace are dropped.
/// Without a watcher the editor still works: saving is compare-and-swap.
fn watch(app: &AppHandle, id: &ProjectId, root: &Path, generation: u32) -> Option<ProjectWatcher> {
    let app = app.clone();
    let project_id = id.as_str().to_owned();
    let mut sequence = 0u32;
    let started = ProjectWatcher::start(root, move |batch| {
        let state = app.state::<AppState>();
        if state.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        let envelope = EventEnvelope {
            project_id: Some(project_id.clone()),
            workspace_generation: generation,
            sequence,
            emitted_at: state.clock.now_utc(),
            payload: fs_changed(batch),
        };
        sequence = sequence.wrapping_add(1);
        if let Err(e) = app.emit(cf::FS_CHANGED_EVENT, envelope) {
            eprintln!("watcher: emit failed: {e}");
        }
    });
    started
        .inspect_err(|e| eprintln!("watcher: not started: {e}"))
        .ok()
}

/// Keeps the new Workspace's lock and watcher; opening another Project releases
/// the previous ones.
fn activate(app: &AppHandle, state: &AppState, o: Opened) -> Result<cw::WorkspaceState, AppError> {
    let id = o.state.project.id.clone();
    let generation = state.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let root = Path::new(&o.state.project.root_path);
    let watcher = watch(app, &id, root, generation);
    *state.open.lock().unwrap_or_else(|p| p.into_inner()) =
        Some((id.clone(), Box::new((o.lock, watcher))));
    crate::lsp_cmds::start(app, &id, root, generation, o.state.project.trusted);
    crate::build_cmds::start(app, &id, generation);
    to_dto(state, o.state)
}

fn parse_id(s: &str) -> Result<ProjectId, AppError> {
    ProjectId::parse(s).map_err(|_| errors::invalid_project_id())
}

/// Native folder dialog, off the main thread.
async fn pick_folder(
    app: &AppHandle,
    title: String,
    can_create: bool,
) -> Result<Option<PathBuf>, AppError> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut d = app.dialog().file().set_title(title);
        if can_create {
            d = d.set_can_create_directories(true);
        }
        d.blocking_pick_folder().and_then(|p| p.into_path().ok())
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal, "error.internal"))
}

/// Before opening another folder, release the current lock and stop its
/// watcher and TexLab; its un-acked Artifact candidates are discarded.
fn release_current(app: &AppHandle, state: &AppState) {
    state.generation.fetch_add(1, Ordering::SeqCst);
    let previous = state
        .open
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
        .map(|(id, _)| id);
    crate::lsp_cmds::stop(app);
    crate::build_cmds::stop(app);
    if let Some(id) = previous {
        crate::artifact_cmds::workspace_closed(app, &id);
    }
}

#[tauri::command]
pub fn project_list(state: State<AppState>) -> Result<Vec<cw::ProjectSummary>, AppError> {
    let r = workspace::recents(&deps(&state), 50).map_err(workspace_error)?;
    let counts = state.drafts.counts().unwrap_or_default();
    Ok(r.iter()
        .map(|(p, missing)| {
            let n = counts.get(p.id.as_str()).copied().unwrap_or(0);
            summary(p, *missing, n)
        })
        .collect())
}

#[tauri::command]
pub async fn project_open_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    title: String,
) -> Result<Option<cw::WorkspaceState>, AppError> {
    let Some(path) = pick_folder(&app, title.chars().take(120).collect(), false).await? else {
        return Ok(None);
    };
    release_current(&app, &state);
    let o = workspace::open_folder(&deps(&state), &path).map_err(workspace_error)?;
    activate(&app, &state, o).map(Some)
}

#[tauri::command]
pub fn project_open_recent(
    app: AppHandle,
    state: State<AppState>,
    project_id: String,
) -> Result<cw::WorkspaceState, AppError> {
    let id = parse_id(&project_id)?;
    release_current(&app, &state);
    let o = workspace::open_recent(&deps(&state), &id).map_err(workspace_error)?;
    activate(&app, &state, o)
}

#[tauri::command]
pub async fn project_create_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    input: serde_json::Value,
    title: String,
) -> Result<Option<cw::WorkspaceState>, AppError> {
    let input: cw::CreateProjectInput = errors::parse_payload(input, "input", 4096)?;
    let Some(path) = pick_folder(&app, title.chars().take(120).collect(), true).await? else {
        return Ok(None);
    };
    let options = TemplateOptions {
        language: match input.language {
            cw::TemplateLanguage::Es => TemplateLanguage::Spanish,
            cw::TemplateLanguage::En => TemplateLanguage::English,
        },
        bibliography: input.bibliography,
        git: input.git,
    };
    release_current(&app, &state);
    let o =
        workspace::create(&deps(&state), &path, &input.title, options).map_err(workspace_error)?;
    activate(&app, &state, o).map(Some)
}

#[tauri::command]
pub async fn project_locate_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    title: String,
) -> Result<Option<cw::WorkspaceState>, AppError> {
    let id = parse_id(&project_id)?;
    let Some(path) = pick_folder(&app, title.chars().take(120).collect(), false).await? else {
        return Ok(None);
    };
    release_current(&app, &state);
    let o = workspace::locate(&deps(&state), &id, &path).map_err(workspace_error)?;
    activate(&app, &state, o).map(Some)
}

#[tauri::command]
pub fn project_set_main_document(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<cw::WorkspaceState, AppError> {
    let input: cw::SetMainDocumentInput = errors::parse_payload(input, "input", 8192)?;
    let id = parse_id(&input.project_id)?;
    let s =
        workspace::set_main_document(&deps(&state), &id, &input.path).map_err(workspace_error)?;
    to_dto(&state, s)
}

#[tauri::command]
pub async fn project_close(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<(), AppError> {
    let id = parse_id(&project_id)?;
    let closed = {
        let mut open = state.open.lock().unwrap_or_else(|p| p.into_inner());
        let closed = open.as_ref().is_some_and(|(current, _)| *current == id);
        if closed {
            state.generation.fetch_add(1, Ordering::SeqCst);
            *open = None; // drops the folder lock and the watcher
        }
        closed
    };
    if closed {
        crate::lsp_cmds::stop(&app);
        // An active Build is canceled and its process tree stopped before
        // the close answers (APP_FLOW §7): nothing keeps running behind Welcome.
        crate::build_cmds::stop_and_wait(&app, crate::build_cmds::STOP_WAIT).await;
        // Never promoted from a closed Workspace; then the cache is swept (TRD §5).
        crate::artifact_cmds::workspace_closed(&app, &id);
    }
    Ok(())
}
