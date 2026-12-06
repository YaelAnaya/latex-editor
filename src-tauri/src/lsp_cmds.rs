//! TexLab lifecycle per Workspace (M3-01, TRD §4). The bridge starts with the
//! Workspace and stops with it; a missing or failing server never blocks editing.

use crate::{AppState, errors};
use contract::error::{AppError, ErrorCode};
use contract::event::EventEnvelope;
use contract::lsp::{LSP_STATE_EVENT, LspStateKind, LspStatus};
use domain::ids::ProjectId;
use infrastructure::lsp::{Bridge, BridgeConfig, LspState};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, MutexGuard};
use tauri::{AppHandle, Emitter, Manager, State};

/// The Workspace's language server.
pub(crate) struct LspSlot {
    project_id: ProjectId,
    /// The Workspace generation it belongs to (BACKEND_SCHEMA §5).
    generation: u32,
    bridge: Option<Bridge>,
    status: LspStatus,
    sequence: Arc<AtomicU32>,
}

fn slot(state: &AppState) -> MutexGuard<'_, Option<LspSlot>> {
    state.lsp.lock().unwrap_or_else(|p| p.into_inner())
}

fn status(state: LspStateKind, reason: Option<&str>) -> LspStatus {
    LspStatus {
        state,
        reason: reason.map(str::to_owned),
    }
}

fn kind(s: LspState) -> LspStateKind {
    match s {
        LspState::Stopped => LspStateKind::Stopped,
        LspState::Starting => LspStateKind::Starting,
        LspState::Ready => LspStateKind::Ready,
        LspState::Degraded => LspStateKind::Degraded,
        LspState::Failed => LspStateKind::Failed,
    }
}

/// The sidecar next to the app executable (Tauri copies `externalBin` there).
fn texlab_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.join(if cfg!(windows) {
        "texlab.exe"
    } else {
        "texlab"
    });
    p.is_file().then_some(p)
}

/// Records and emits a status, unless the Workspace moved on.
fn publish(app: &AppHandle, generation: u32, next: LspStatus) {
    let state = app.state::<AppState>();
    let (project_id, sequence) = {
        let mut s = slot(&state);
        let Some(cur) = s.as_mut().filter(|c| c.generation == generation) else {
            return;
        };
        cur.status = next.clone();
        (
            cur.project_id.as_str().to_owned(),
            cur.sequence.fetch_add(1, Ordering::SeqCst),
        )
    };
    let envelope = EventEnvelope {
        project_id: Some(project_id),
        workspace_generation: generation,
        sequence,
        emitted_at: state.clock.now_utc(),
        payload: next,
    };
    if let Err(e) = app.emit(LSP_STATE_EVENT, envelope) {
        eprintln!("lsp: emit failed: {e}");
    }
}

/// Starts TexLab for the open Workspace (in the background) and returns at once.
pub(crate) fn start(app: &AppHandle, id: &ProjectId, root: &Path, generation: u32, trusted: bool) {
    let state = app.state::<AppState>();
    stop_slot(&state);
    *slot(&state) = Some(LspSlot {
        project_id: id.clone(),
        generation,
        bridge: None,
        status: status(LspStateKind::Starting, None),
        sequence: Arc::new(AtomicU32::new(0)),
    });
    let Some(texlab) = texlab_path() else {
        eprintln!("lsp: TexLab sidecar not found next to the executable");
        publish(
            app,
            generation,
            status(LspStateKind::Failed, Some("lsp.missing")),
        );
        return;
    };
    publish(app, generation, status(LspStateKind::Starting, None));
    let mut cfg = BridgeConfig::new(texlab, root.to_path_buf());
    // Without Trust TexLab gets an empty PATH: no tool is reachable (ADR-0011).
    cfg.path_env = trusted
        .then(|| crate::resolve_texbin(state.toolchain.as_ref()).ok())
        .flatten()
        .and_then(|(dir, _)| dir)
        .map(PathBuf::into_os_string);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // M3-02 connects the editor to this channel.
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        match Bridge::start(cfg, tx).await {
            Ok(bridge) => {
                let kept = {
                    let state = app.state::<AppState>();
                    let mut s = slot(&state);
                    match s.as_mut().filter(|c| c.generation == generation) {
                        Some(cur) => {
                            cur.bridge = Some(bridge.clone());
                            true
                        }
                        None => false,
                    }
                };
                if !kept {
                    bridge.shutdown().await; // the Workspace closed meanwhile
                    return;
                }
                let mut rx = bridge.state();
                loop {
                    let s = *rx.borrow_and_update();
                    let reason = (s == LspState::Failed).then_some("lsp.failed");
                    publish(&app, generation, status(kind(s), reason));
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("lsp: start failed: {e}");
                publish(
                    &app,
                    generation,
                    status(LspStateKind::Failed, Some("lsp.failed")),
                );
            }
        }
    });
}

/// Stops the current server (if any) in the background.
fn stop_slot(state: &AppState) {
    if let Some(bridge) = slot(state).take().and_then(|s| s.bridge) {
        tauri::async_runtime::spawn(async move { bridge.shutdown().await });
    }
}

/// The Workspace closed or another Project opened.
pub(crate) fn stop(app: &AppHandle) {
    stop_slot(&app.state::<AppState>());
}

/// The open Workspace's id, its generation and root; any other projectId is refused.
fn open_workspace(
    state: &AppState,
    project_id: &str,
) -> Result<(ProjectId, u32, PathBuf, bool), AppError> {
    let id = ProjectId::parse(project_id).map_err(|_| errors::invalid_project_id())?;
    let open = state
        .open
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map(|(i, _)| i.clone());
    if open.as_ref() != Some(&id) {
        return Err(AppError::new(
            ErrorCode::ProjectBusy,
            "error.projectNotOpen",
        ));
    }
    let project = state
        .projects
        .get(&id)
        .map_err(errors::to_app_error)?
        .ok_or_else(|| AppError::new(ErrorCode::NotFound, "error.notFound"))?;
    let generation = state.generation.load(Ordering::SeqCst);
    Ok((
        id,
        generation,
        PathBuf::from(project.root_path),
        project.trusted,
    ))
}

/// Current status, starting the server if it isn't running (subscribe first, then call this).
#[tauri::command]
pub fn lsp_start(
    app: AppHandle,
    state: State<AppState>,
    project_id: String,
) -> Result<LspStatus, AppError> {
    let (id, generation, root, trusted) = open_workspace(&state, &project_id)?;
    if let Some(cur) = slot(&state)
        .as_ref()
        .filter(|c| c.project_id == id && c.generation == generation)
    {
        return Ok(cur.status.clone());
    }
    start(&app, &id, &root, generation, trusted);
    Ok(slot(&state).as_ref().map_or_else(
        || status(LspStateKind::Starting, None),
        |c| c.status.clone(),
    ))
}

#[tauri::command]
pub fn lsp_stop(state: State<AppState>, project_id: String) -> Result<LspStatus, AppError> {
    open_workspace(&state, &project_id)?;
    stop_slot(&state);
    Ok(status(LspStateKind::Stopped, None))
}

/// A fresh server with the open buffers replayed (also after `failed`).
#[tauri::command]
pub fn lsp_restart(
    app: AppHandle,
    state: State<AppState>,
    project_id: String,
) -> Result<LspStatus, AppError> {
    let (id, generation, root, trusted) = open_workspace(&state, &project_id)?;
    let running = slot(&state)
        .as_ref()
        .filter(|c| c.project_id == id && c.generation == generation)
        .and_then(|c| c.bridge.clone());
    match running {
        Some(bridge) => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = bridge.restart().await {
                    eprintln!("lsp: restart failed: {e}");
                }
            });
        }
        None => start(&app, &id, &root, generation, trusted),
    }
    Ok(status(LspStateKind::Starting, None))
}
