//! Workspace commands (FR-01). Folders are always chosen in native dialogs shown
//! from Rust or come from the database (recents): the renderer never supplies a
//! filesystem path (TRD §9).

use crate::{AppState, dto, errors};
use application::workspace::{self, Deps, Opened, WorkspaceError, WorkspaceState};
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::workspace as cw;
use domain::ids::ProjectId;
use domain::project::Project;
use domain::template::{TemplateLanguage, TemplateOptions};
use std::path::PathBuf;
use tauri::{AppHandle, State};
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

fn summary(p: &Project, missing: bool) -> cw::ProjectSummary {
    cw::ProjectSummary {
        id: p.id.as_str().into(),
        display_name: p.display_name.clone(),
        root_path: p.root_path.clone(),
        last_opened_at: p.last_opened_at.clone(),
        trusted: p.trusted,
        missing,
    }
}

fn to_dto(state: &AppState, s: WorkspaceState) -> Result<cw::WorkspaceState, AppError> {
    let caps = application::trust::capabilities(state.trust.as_ref(), &s.project.id)
        .map_err(errors::trust_error)?;
    Ok(cw::WorkspaceState {
        project: summary(&s.project, false),
        main_document: s.main_document,
        candidates: s.candidates,
        trust_prompt: s.trust_prompt,
        capabilities: dto::capabilities_to_dto(caps),
    })
}

/// Keeps the new Workspace's lock; opening another Project releases the previous one.
fn activate(state: &AppState, o: Opened) -> Result<cw::WorkspaceState, AppError> {
    let id = o.state.project.id.clone();
    *state.open.lock().unwrap_or_else(|p| p.into_inner()) = Some((id, o.lock));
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

/// Before opening another folder, release the current lock unless it is the same Project.
fn release_current(state: &AppState) {
    *state.open.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

#[tauri::command]
pub fn project_list(state: State<AppState>) -> Result<Vec<cw::ProjectSummary>, AppError> {
    let r = workspace::recents(&deps(&state), 50).map_err(workspace_error)?;
    Ok(r.iter().map(|(p, missing)| summary(p, *missing)).collect())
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
    release_current(&state);
    let o = workspace::open_folder(&deps(&state), &path).map_err(workspace_error)?;
    activate(&state, o).map(Some)
}

#[tauri::command]
pub fn project_open_recent(
    state: State<AppState>,
    project_id: String,
) -> Result<cw::WorkspaceState, AppError> {
    let id = parse_id(&project_id)?;
    release_current(&state);
    let o = workspace::open_recent(&deps(&state), &id).map_err(workspace_error)?;
    activate(&state, o)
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
    release_current(&state);
    let o =
        workspace::create(&deps(&state), &path, &input.title, options).map_err(workspace_error)?;
    activate(&state, o).map(Some)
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
    release_current(&state);
    let o = workspace::locate(&deps(&state), &id, &path).map_err(workspace_error)?;
    activate(&state, o).map(Some)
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
pub fn project_close(state: State<AppState>, project_id: String) -> Result<(), AppError> {
    let id = parse_id(&project_id)?;
    let mut open = state.open.lock().unwrap_or_else(|p| p.into_inner());
    if open.as_ref().is_some_and(|(current, _)| *current == id) {
        *open = None; // drops the folder lock
    }
    Ok(())
}
