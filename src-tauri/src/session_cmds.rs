//! Session and Recovery Draft commands (FR-12, NFR-04). Both only work on the
//! open Workspace; paths follow the same lexical rules as the files commands.

use crate::{AppState, errors};
use contract::documents::{DocumentVersion, Eol};
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::session as cs;
use domain::document::MAX_TEXT_BYTES;
use domain::ids::ProjectId;
use domain::project::{Draft, Session, SessionTab};
use infrastructure::project_fs::FsError;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager, State};

const SESSION_PAYLOAD_MAX: usize = 1024 * 1024;
const SESSION_MAX_TABS: usize = 500;
/// Text up to 5 MiB, escaped in JSON.
const DRAFT_PAYLOAD_MAX: usize = 2 * MAX_TEXT_BYTES + 64 * 1024;
/// A second close request this long after an unanswered one closes anyway
/// (the frontend may be stuck; Recovery Drafts are already on disk).
const CLOSE_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

/// The open Project's id; any other projectId is refused.
fn open_project(state: &AppState, project_id: &str) -> Result<ProjectId, AppError> {
    let id = ProjectId::parse(project_id).map_err(|_| errors::invalid_project_id())?;
    let open = state.open.lock().unwrap_or_else(|p| p.into_inner());
    if open.as_ref().map(|(i, _)| i) != Some(&id) {
        return Err(AppError::new(
            ErrorCode::ProjectBusy,
            "error.projectNotOpen",
        ));
    }
    Ok(id)
}

fn check_path(path: &str) -> Result<(), AppError> {
    domain::paths::validate(path)
        .map(|_| ())
        .map_err(|e| crate::files_cmds::fs_error(FsError::Path(e)))
}

fn invalid(field: &'static str, reason: &str) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
        .detail("field", DetailValue::Text(field.into()))
        .detail("reason", DetailValue::Text(reason.into()))
}

fn check_version(v: &DocumentVersion) -> Result<(), AppError> {
    if v.generation.is_empty() || v.generation.len() > 64 {
        return Err(invalid("buffer", "generation must be 1-64 characters"));
    }
    Ok(())
}

fn eol_str(e: Eol) -> &'static str {
    match e {
        Eol::Lf => "LF",
        Eol::Crlf => "CRLF",
        Eol::Mixed => "MIXED",
    }
}

fn eol_from(s: &str) -> Eol {
    match s {
        "CRLF" => Eol::Crlf,
        "MIXED" => Eol::Mixed,
        _ => Eol::Lf,
    }
}

const DEFAULT_LAYOUT: cs::SessionLayout = cs::SessionLayout {
    sidebar_visible: true,
    pdf_visible: true,
    bottom_visible: true,
    activity: cs::Activity::Explorer,
};

#[tauri::command]
pub fn session_get(
    state: State<AppState>,
    project_id: String,
) -> Result<Option<cs::SessionState>, AppError> {
    let id = open_project(&state, &project_id)?;
    let Some(s) = state.sessions.get(&id).map_err(errors::to_app_error)? else {
        return Ok(None);
    };
    let pos = |line, character| cs::Position { line, character };
    Ok(Some(cs::SessionState {
        project_id,
        active_path: s.active_path,
        layout: serde_json::from_str(&s.layout_json).unwrap_or(DEFAULT_LAYOUT),
        tabs: s
            .tabs
            .into_iter()
            .map(|t| cs::SessionTab {
                path: t.relative_path,
                cursor: pos(t.cursor_line, t.cursor_character),
                anchor: t.anchor.map(|(l, c)| pos(l, c)),
                scroll_top: t.scroll_top,
            })
            .collect(),
    }))
}

#[tauri::command]
pub fn session_put(state: State<AppState>, input: serde_json::Value) -> Result<(), AppError> {
    let input: cs::SessionState = errors::parse_payload(input, "input", SESSION_PAYLOAD_MAX)?;
    let id = open_project(&state, &input.project_id)?;
    if input.tabs.len() > SESSION_MAX_TABS {
        return Err(
            AppError::new(ErrorCode::LimitExceeded, "error.limitExceeded")
                .detail("field", DetailValue::Text("tabs".into()))
                .detail("max", DetailValue::Number(SESSION_MAX_TABS as f64)),
        );
    }
    let mut seen = std::collections::HashSet::new();
    for t in &input.tabs {
        check_path(&t.path)?;
        if !seen.insert(t.path.as_str()) {
            return Err(invalid("tabs", "duplicate path"));
        }
        if !t.scroll_top.is_finite() || t.scroll_top < 0.0 {
            return Err(invalid("scrollTop", "must be a finite number >= 0"));
        }
    }
    if let Some(p) = &input.active_path {
        check_path(p)?;
    }
    // The viewer state belongs to the PDF viewer (M3); keep whatever is stored.
    let viewer_json = state
        .sessions
        .get(&id)
        .map_err(errors::to_app_error)?
        .map_or_else(|| "{}".to_owned(), |s| s.viewer_json);
    let session = Session {
        project_id: id,
        active_path: input.active_path,
        layout_json: serde_json::to_string(&input.layout)
            .map_err(|_| AppError::new(ErrorCode::Internal, "error.internal"))?,
        viewer_json,
        tabs: input
            .tabs
            .into_iter()
            .map(|t| SessionTab {
                relative_path: t.path,
                cursor_line: t.cursor.line,
                cursor_character: t.cursor.character,
                anchor: t.anchor.map(|a| (a.line, a.character)),
                scroll_top: t.scroll_top,
            })
            .collect(),
    };
    state
        .sessions
        .put(&session, &state.clock.now_utc())
        .map_err(errors::to_app_error)
}

#[tauri::command]
pub fn draft_put(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<cs::DraftAck, AppError> {
    let input: cs::DraftPut = errors::parse_payload(input, "input", DRAFT_PAYLOAD_MAX)?;
    let id = open_project(&state, &input.project_id)?;
    check_path(&input.path)?;
    check_version(&input.buffer)?;
    if input.text.len() > MAX_TEXT_BYTES {
        return Err(
            AppError::new(ErrorCode::LimitExceeded, "error.fileTooLarge")
                .detail("maxBytes", DetailValue::Number(MAX_TEXT_BYTES as f64)),
        );
    }
    if input
        .base_hash
        .as_ref()
        .is_some_and(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid("baseHash", "must be a SHA-256 hex digest"));
    }
    let stored = state
        .drafts
        .put(&Draft {
            project_id: id,
            relative_path: input.path.clone(),
            base_hash: input.base_hash,
            content: input.text,
            eol: eol_str(input.eol).into(),
            bom: input.bom,
            editor_generation: input.buffer.generation.clone(),
            buffer_version: input.buffer.version,
            updated_at: state.clock.now_utc(),
        })
        .map_err(errors::to_app_error)?;
    Ok(cs::DraftAck {
        path: input.path,
        buffer: input.buffer,
        stored,
    })
}

#[tauri::command]
pub fn draft_list(
    state: State<AppState>,
    project_id: String,
) -> Result<Vec<cs::RecoveryDraft>, AppError> {
    let id = open_project(&state, &project_id)?;
    Ok(state
        .drafts
        .list(&id)
        .map_err(errors::to_app_error)?
        .into_iter()
        .map(|d| cs::RecoveryDraft {
            eol: eol_from(&d.eol),
            path: d.relative_path,
            text: d.content,
            base_hash: d.base_hash,
            bom: d.bom,
            updated_at: d.updated_at,
        })
        .collect())
}

#[tauri::command]
pub fn draft_discard(state: State<AppState>, input: serde_json::Value) -> Result<bool, AppError> {
    let input: cs::DraftDiscard = errors::parse_payload(input, "input", 16 * 1024)?;
    let id = open_project(&state, &input.project_id)?;
    check_path(&input.path)?;
    if let Some(v) = &input.saved {
        check_version(v)?;
    }
    state
        .drafts
        .discard(
            &id,
            &input.path,
            input
                .saved
                .as_ref()
                .map(|v| (v.generation.as_str(), v.version)),
        )
        .map_err(errors::to_app_error)
}

/// Answer to `app://close-requested`: `proceed` exits the app; false means the
/// user canceled (unsaved changes) and the window stays.
#[tauri::command]
pub fn app_close_resolve(app: AppHandle, state: State<AppState>, proceed: bool) {
    *state
        .close_pending
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = None;
    if proceed {
        state.exiting.store(true, Ordering::SeqCst);
        app.exit(0);
    }
}

/// A window close or app quit request. True when it was held back for the
/// frontend to resolve unsaved changes first (it answers with `app_close_resolve`).
pub fn hold_close(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    if state.exiting.load(Ordering::SeqCst) {
        return false;
    }
    let mut pending = state
        .close_pending
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if pending.is_some_and(|t| t.elapsed() > CLOSE_GRACE) {
        state.exiting.store(true, Ordering::SeqCst);
        return false;
    }
    pending.get_or_insert_with(Instant::now);
    if let Err(e) = app.emit(cs::CLOSE_REQUESTED_EVENT, ()) {
        eprintln!("close: emit failed: {e}");
        state.exiting.store(true, Ordering::SeqCst);
        return false;
    }
    true
}
