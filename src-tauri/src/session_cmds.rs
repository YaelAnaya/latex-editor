//! Session and Recovery Draft commands (FR-12, NFR-04). Both only work on the
//! open Workspace; paths follow the same lexical rules as the files commands.

use crate::{AppState, errors};
use contract::documents::{DocumentVersion, Eol};
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::session as cs;
use domain::document::MAX_TEXT_BYTES;
use domain::ids::ProjectId;
use domain::project::{Draft, Session, SessionTab};
use domain::viewer;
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
    let session = Session {
        project_id: id,
        active_path: input.active_path,
        layout_json: serde_json::to_string(&input.layout)
            .map_err(|_| AppError::new(ErrorCode::Internal, "error.internal"))?,
        // The viewer state is `viewer_state_put`'s: the repository never
        // overwrites a stored one, this only seeds a new session row.
        viewer_json: "{}".to_owned(),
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

/// The viewer state payload, derived from the validation bounds so that
/// every map the validation accepts fits: per entry, a key of at most
/// 1024 bytes is at most twice that in JSON (`"` is escaped; `\` and control
/// characters are not valid in a key) plus at most 160 bytes for the quotes
/// and the position object; plus the envelope (`projectId`). About 553 KiB.
const VIEWER_PAYLOAD_MAX: usize = viewer::MAX_ENTRIES * (2 * viewer::MAX_KEY_BYTES + 160) + 1024;

fn to_position(p: &cs::ViewerPosition) -> viewer::Position {
    viewer::Position {
        page: p.page,
        offset: p.offset,
        zoom: match p.zoom {
            cs::ViewerZoom::Fit(cs::FitMode::FitWidth) => viewer::Zoom::FitWidth,
            cs::ViewerZoom::Fit(cs::FitMode::FitPage) => viewer::Zoom::FitPage,
            cs::ViewerZoom::Scale(s) => viewer::Zoom::Scale(s),
        },
    }
}

/// `viewer_state_put`'s input, parsed under the size cap and validated
/// (`domain::viewer`). JSON has no NaN or Infinity: a non-finite number never
/// parses (`1e999` overflows, the renderer's `JSON.stringify` sends `null`),
/// and the domain check refuses one anyway.
fn parse_viewer_put(input: serde_json::Value) -> Result<cs::ViewerStatePut, AppError> {
    let input: cs::ViewerStatePut = errors::parse_payload(input, "input", VIEWER_PAYLOAD_MAX)?;
    let positions: Vec<(&str, viewer::Position)> = input
        .viewers
        .iter()
        .map(|(k, p)| (k.as_str(), to_position(p)))
        .collect();
    viewer::validate(positions.iter().map(|(k, p)| (*k, p)))
        .map_err(|e| invalid(e.field, e.reason))?;
    Ok(input)
}

/// What is stored, entry by entry: an entry that no longer passes the checks
/// (an older or damaged row) or whose Main Document is no longer a file of
/// the Project (`exists`) is dropped, never served; unreadable JSON is no
/// state at all.
fn read_viewers(stored: Option<&str>, exists: &dyn Fn(&str) -> bool) -> cs::ViewerState {
    let Some(map) = stored
        .and_then(|s| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(s).ok())
    else {
        return cs::ViewerState::default();
    };
    let viewers = map
        .into_iter()
        .filter_map(|(k, v)| {
            let p: cs::ViewerPosition = serde_json::from_value(v).ok()?;
            viewer::check_key(&k).ok()?;
            viewer::check_position(&to_position(&p)).ok()?;
            Some((k, p))
        })
        .take(viewer::MAX_ENTRIES)
        .filter(|(k, _)| exists(k))
        .collect();
    cs::ViewerState { viewers }
}

/// The PDF viewer's page, offset and zoom per Main Document of the open
/// Project (`{viewers: {}}` when nothing usable is stored). Main Documents
/// that are no longer a regular file of the Project Folder (deleted,
/// renamed, replaced by a link or a folder) are left out.
#[tauri::command]
pub async fn viewer_state_get(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<cs::ViewerState, AppError> {
    let (id, _, root, _) = crate::lsp_cmds::open_workspace(&state, &project_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let stored = state
            .sessions
            .get_viewer(&id)
            .map_err(errors::to_app_error)?;
        // A regular file at the validated path, reached without following
        // links (the Project path policy).
        let exists = |rel: &str| state.folders.is_file(&root, rel);
        Ok(read_viewers(stored.as_deref(), &exists))
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal, "error.internal"))?
}

/// Replaces the open Project's viewer state (`session.viewer_json`). At most
/// 256 Main Documents, keys valid Project `.tex` paths, `page` 1..=100000,
/// `offset` 0..=1, a numeric zoom 0.25..=4, all finite (`INVALID_ARGUMENT`
/// with `field`/`reason` otherwise); the payload is capped (about 553 KiB)
/// so that every map within those bounds fits.
#[tauri::command]
pub fn viewer_state_put(state: State<AppState>, input: serde_json::Value) -> Result<(), AppError> {
    let input = parse_viewer_put(input)?;
    let id = open_project(&state, &input.project_id)?;
    let json = serde_json::to_string(&input.viewers)
        .map_err(|_| AppError::new(ErrorCode::Internal, "error.internal"))?;
    state
        .sessions
        .put_viewer(&id, &json, &state.clock.now_utc())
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const P: &str = "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d";

    /// The command's own path: raw JSON as the IPC layer parses it, then the
    /// command's parsing and validation.
    fn put_raw(raw: &str) -> Result<cs::ViewerStatePut, AppError> {
        let value: serde_json::Value = serde_json::from_str(raw)
            .map_err(|_| AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument"))?;
        parse_viewer_put(value)
    }

    fn put(viewers: serde_json::Value) -> Result<cs::ViewerStatePut, AppError> {
        parse_viewer_put(json!({ "projectId": P, "viewers": viewers }))
    }

    /// Every Main Document still exists.
    const ALL: fn(&str) -> bool = |_| true;

    fn field(r: Result<cs::ViewerStatePut, AppError>) -> Option<DetailValue> {
        let e = r.unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument, "{e:?}");
        e.details.and_then(|d| d.get("field").cloned())
    }

    #[test]
    fn viewer_state_round_trips_fit_modes_and_scales() {
        let viewers = json!({
            "main.tex": { "page": 3, "offset": 0.4, "zoom": "fitWidth" },
            "capítulos/otro.tex": { "page": 1, "offset": 0.0, "zoom": "fitPage" },
            "slides.tex": { "page": 12, "offset": 1.0, "zoom": 1.5 },
        });
        let parsed = put(viewers.clone()).unwrap();
        let stored = serde_json::to_string(&parsed.viewers).unwrap();
        assert_eq!(
            serde_json::to_value(read_viewers(Some(&stored), &ALL)).unwrap(),
            json!({ "viewers": viewers })
        );
        assert_eq!(
            read_viewers(Some(&stored), &ALL).viewers["slides.tex"].zoom,
            cs::ViewerZoom::Scale(1.5)
        );
        assert_eq!(put(json!({})).unwrap().viewers.len(), 0);
    }

    #[test]
    fn viewer_state_rejects_bad_keys_numbers_and_sizes() {
        let ok = json!({ "page": 1, "offset": 0, "zoom": 1 });
        for key in ["../x.tex", "/abs.tex", "main.txt", "", ".git/x.tex"] {
            assert_eq!(
                field(put(json!({ key: ok.clone() }))),
                Some(DetailValue::Text("viewers".into())),
                "{key:?}"
            );
        }
        for (p, f) in [
            (json!({ "page": 0, "offset": 0, "zoom": 1 }), "page"),
            (json!({ "page": 100_001, "offset": 0, "zoom": 1 }), "page"),
            (json!({ "page": 1, "offset": -0.1, "zoom": 1 }), "offset"),
            (json!({ "page": 1, "offset": 1.5, "zoom": 1 }), "offset"),
            (json!({ "page": 1, "offset": 0, "zoom": 0.1 }), "zoom"),
            (json!({ "page": 1, "offset": 0, "zoom": 4.5 }), "zoom"),
        ] {
            assert_eq!(
                field(put(json!({ "main.tex": p.clone() }))),
                Some(DetailValue::Text(f.into())),
                "{p}"
            );
        }
        // Not a viewer state at all: the payload parser refuses it.
        for p in [
            json!({ "page": 1, "offset": 0, "zoom": "fitHeight" }),
            json!({ "page": 1, "offset": 0, "zoom": null }),
            json!({ "page": 1.5, "offset": 0, "zoom": 1 }),
            json!({ "page": 1, "offset": 0 }),
            json!({ "page": 1, "offset": 0, "zoom": 1, "extra": true }),
        ] {
            assert_eq!(
                field(put(json!({ "main.tex": p.clone() }))),
                Some(DetailValue::Text("input".into())),
                "{p}"
            );
        }
        // Non-finite numbers, as raw JSON through the same parsing path.
        for raw in [
            r#"{"projectId":"p","viewers":{"main.tex":{"page":1,"offset":0,"zoom":1e999}}}"#,
            r#"{"projectId":"p","viewers":{"main.tex":{"page":1,"offset":1e999,"zoom":1}}}"#,
            r#"{"projectId":"p","viewers":{"main.tex":{"page":1,"offset":-1e999,"zoom":1}}}"#,
            r#"{"projectId":"p","viewers":{"main.tex":{"page":1,"offset":0,"zoom":NaN}}}"#,
            r#"{"projectId":"p","viewers":{"main.tex":{"page":1,"offset":0,"zoom":Infinity}}}"#,
            r#"{"projectId":"p","viewers":{"main.tex":{"page":1,"offset":null,"zoom":1}}}"#,
        ] {
            let e = put_raw(raw).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidArgument, "{raw}");
        }
        // 257 Main Documents.
        let many: serde_json::Map<String, serde_json::Value> = (0..=viewer::MAX_ENTRIES)
            .map(|i| (format!("d{i}.tex"), ok.clone()))
            .collect();
        assert_eq!(
            field(put(serde_json::Value::Object(many.clone()))),
            Some(DetailValue::Text("viewers".into()))
        );
        let at_cap: serde_json::Map<_, _> = many.into_iter().take(viewer::MAX_ENTRIES).collect();
        assert!(put(serde_json::Value::Object(at_cap)).is_ok());
        // Past the payload cap (more than any valid map needs).
        let huge: serde_json::Map<String, serde_json::Value> = (0..300)
            .map(|i| (format!("{i:03}{}.tex", "\"".repeat(2000)), ok.clone()))
            .collect();
        let e = put(serde_json::Value::Object(huge)).unwrap_err();
        assert_eq!(e.code, ErrorCode::LimitExceeded);
    }

    /// 256 Main Documents with 1024-byte keys, in plain ASCII and in the
    /// longest JSON form a valid key has (every `"` escaped), with the
    /// longest numbers: accepted, never `LIMIT_EXCEEDED`.
    #[test]
    fn a_maximal_valid_map_fits_the_payload_cap() {
        let worst = json!({ "page": viewer::MAX_PAGE, "offset": 0.30000000000000004, "zoom": 0.30000000000000004 });
        for filler in ["a", "\""] {
            let map: serde_json::Map<String, serde_json::Value> = (0..viewer::MAX_ENTRIES)
                .map(|i| {
                    let key = format!("{i:03}{}.tex", filler.repeat(viewer::MAX_KEY_BYTES - 7));
                    assert_eq!(key.len(), viewer::MAX_KEY_BYTES);
                    (key, worst.clone())
                })
                .collect();
            let parsed = put(serde_json::Value::Object(map)).unwrap();
            assert_eq!(parsed.viewers.len(), viewer::MAX_ENTRIES, "{filler}");
        }
    }

    #[test]
    fn main_documents_gone_from_the_project_are_pruned_on_get() {
        use application::ports::ProjectFolders;
        let root = std::env::temp_dir().join(format!(
            "viewer-prune-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("capítulos")).unwrap();
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::create_dir_all(root.join("folder.tex")).unwrap();
        for f in [
            "main.tex",
            "capítulos/tesis.tex",
            "real/x.tex",
            "target.tex",
        ] {
            std::fs::write(root.join(f), "\\documentclass{article}").unwrap();
        }
        std::os::unix::fs::symlink(root.join("target.tex"), root.join("link.tex")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("via")).unwrap();
        let p = json!({ "page": 2, "offset": 0.5, "zoom": "fitWidth" });
        let stored = json!({
            "main.tex": p, "capítulos/tesis.tex": p, "deleted.tex": p,
            "link.tex": p, "via/x.tex": p, "folder.tex": p,
        })
        .to_string();
        let folders = infrastructure::folders::DiskFolders;
        let exists = |rel: &str| folders.is_file(&root, rel);
        let got = read_viewers(Some(&stored), &exists);
        assert_eq!(
            got.viewers.keys().collect::<Vec<_>>(),
            ["capítulos/tesis.tex", "main.tex"],
            "deleted files, links, files behind a linked folder and folders are dropped"
        );
        // A Project Folder that is gone keeps nothing.
        let gone = root.join("nope");
        let none = |rel: &str| folders.is_file(&gone, rel);
        assert!(read_viewers(Some(&stored), &none).viewers.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unreadable_or_invalid_stored_entries_are_dropped() {
        for s in [None, Some("{}"), Some("[1, 2]"), Some("{broken")] {
            assert_eq!(read_viewers(s, &ALL), cs::ViewerState::default(), "{s:?}");
        }
        let stored = json!({
            "main.tex": { "page": 2, "offset": 0.5, "zoom": "fitPage" },
            "../x.tex": { "page": 2, "offset": 0.5, "zoom": 1 },
            "a.tex": { "page": 0, "offset": 0.5, "zoom": 1 },
            "b.tex": { "page": 1, "offset": 0.5, "zoom": 9 },
            "c.tex": { "page": 1, "offset": 0.5, "zoom": "fitHeight" },
            "d.tex": "garbage",
        })
        .to_string();
        let got = read_viewers(Some(&stored), &ALL);
        assert_eq!(got.viewers.keys().collect::<Vec<_>>(), ["main.tex"]);
    }
}
