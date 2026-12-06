//! Explorer commands (FR-01, M2-02). Every path is Project-relative and goes
//! through `ProjectFs` (lexical rules + capability handles, no symlinks); every
//! command requires the Project to be the open Workspace.

use crate::AppState;
use contract::documents as cd;
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::files as cf;
use domain::document::{Eol, MAX_TEXT_BYTES};
use domain::ids::ProjectId;
use domain::paths::PathError;
use infrastructure::documents::{self as docs, DocError, SaveRequest, Snapshot};
use infrastructure::project_fs::{FsError, Kind, ProjectFs};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

/// Deletes larger than this must be done outside the app.
const DELETE_CAP: usize = 10_000;
const PREVIEW_SHOWN: usize = 200;

pub fn fs_error(e: FsError) -> AppError {
    let denied = |reason: &str| {
        AppError::new(ErrorCode::PathDenied, "error.pathDenied")
            .detail("reason", DetailValue::Text(reason.into()))
    };
    match e {
        FsError::Path(PathError::Invalid(r)) => denied(r),
        FsError::Path(PathError::Denied) => denied("protected location"),
        FsError::Path(p) => denied(match p {
            PathError::Empty => "empty",
            PathError::Absolute => "absolute",
            PathError::ParentDir => "outside the Project",
            _ => "invalid",
        }),
        FsError::Symlink => denied("symbolic link"),
        FsError::Escape => denied("outside the Project"),
        FsError::Root => denied("the Project Folder itself"),
        FsError::NotFound => AppError::new(ErrorCode::NotFound, "error.notFound"),
        FsError::NotAFile => AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument"),
        FsError::AlreadyExists => AppError::new(ErrorCode::Conflict, "error.alreadyExists"),
        FsError::TooMany => AppError::new(ErrorCode::LimitExceeded, "error.tooManyToDelete")
            .detail("max", DetailValue::Number(DELETE_CAP as f64)),
        FsError::Io(m) if m.starts_with("contents changed") => {
            AppError::new(ErrorCode::Conflict, "error.contentsChanged")
        }
        FsError::Io(m) => {
            eprintln!("fs io error: {m}");
            AppError::new(ErrorCode::IoError, "error.io").retryable()
        }
    }
}

/// The open Project's filesystem; any other projectId is refused.
fn project_fs(state: &AppState, project_id: &str) -> Result<ProjectFs, AppError> {
    let id = ProjectId::parse(project_id).map_err(|_| crate::errors::invalid_project_id())?;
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
        .map_err(crate::errors::to_app_error)?
        .ok_or_else(|| AppError::new(ErrorCode::NotFound, "error.notFound"))?;
    ProjectFs::open(std::path::Path::new(&project.root_path)).map_err(fs_error)
}

fn kind(k: Kind) -> cf::FileKind {
    match k {
        Kind::File => cf::FileKind::File,
        Kind::Dir => cf::FileKind::Dir,
        Kind::Symlink => cf::FileKind::Symlink,
        Kind::Other => cf::FileKind::Other,
    }
}

fn parse<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T, AppError> {
    crate::errors::parse_payload(v, "input", 16 * 1024)
}

#[tauri::command]
pub fn fs_list(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<Vec<cf::FileEntry>, AppError> {
    let input: cf::FsPathInput = parse(input)?;
    let fs = project_fs(&state, &input.project_id)?;
    let entries = fs.list_dir(&input.path).map_err(fs_error)?;
    Ok(entries
        .into_iter()
        .map(|e| cf::FileEntry {
            name: e.name,
            path: e.path,
            kind: kind(e.kind),
        })
        .collect())
}

#[tauri::command]
pub fn fs_create(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<cf::FileEntry, AppError> {
    let input: cf::FsCreateInput = parse(input)?;
    let fs = project_fs(&state, &input.project_id)?;
    match input.kind {
        cf::NewEntryKind::File => fs.create_new(&input.path, b"").map_err(fs_error)?,
        cf::NewEntryKind::Dir => fs.create_dir(&input.path).map_err(fs_error)?,
    }
    let name = input.path.rsplit('/').next().unwrap_or_default().to_owned();
    let k = if input.kind == cf::NewEntryKind::Dir {
        cf::FileKind::Dir
    } else {
        cf::FileKind::File
    };
    Ok(cf::FileEntry {
        name,
        path: input.path,
        kind: k,
    })
}

#[tauri::command]
pub fn fs_rename(state: State<AppState>, input: serde_json::Value) -> Result<(), AppError> {
    let input: cf::FsRenameInput = parse(input)?;
    let fs = project_fs(&state, &input.project_id)?;
    fs.rename(&input.from, &input.to).map_err(fs_error)
}

#[tauri::command]
pub fn fs_delete_preview(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<cf::DeletePreview, AppError> {
    let input: cf::FsPathInput = parse(input)?;
    let fs = project_fs(&state, &input.project_id)?;
    if fs.kind(&input.path).map_err(fs_error)? == Kind::Symlink {
        return Err(fs_error(FsError::Symlink));
    }
    let all = fs
        .delete_preview(&input.path, DELETE_CAP)
        .map_err(fs_error)?;
    Ok(cf::DeletePreview {
        total: all.len() as u32,
        paths: all.into_iter().take(PREVIEW_SHOWN).collect(),
    })
}

#[tauri::command]
pub fn fs_delete(state: State<AppState>, input: serde_json::Value) -> Result<u32, AppError> {
    let input: cf::FsDeleteInput = parse(input)?;
    let fs = project_fs(&state, &input.project_id)?;
    fs.delete(&input.path, input.expected_entries as usize, DELETE_CAP)
        .map(|n| n as u32)
        .map_err(fs_error)
}

/// Shows the entry in Finder (or the platform file manager).
#[tauri::command]
pub fn fs_reveal(
    app: AppHandle,
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<(), AppError> {
    let input: cf::FsPathInput = parse(input)?;
    let fs = project_fs(&state, &input.project_id)?;
    let target = if input.path.is_empty() {
        fs.root_path().to_path_buf()
    } else {
        if fs.kind(&input.path).map_err(fs_error)? == Kind::Symlink {
            return Err(fs_error(FsError::Symlink));
        }
        fs.root_path().join(&input.path)
    };
    app.opener()
        .reveal_item_in_dir(target)
        .map_err(|_| AppError::new(ErrorCode::IoError, "error.io"))
}

fn doc_error(e: DocError) -> AppError {
    match e {
        DocError::Fs(f) => fs_error(f),
        DocError::Binary => AppError::new(ErrorCode::EncodingUnsupported, "error.binaryFile"),
        DocError::TooLarge => AppError::new(ErrorCode::LimitExceeded, "error.fileTooLarge")
            .detail("maxBytes", DetailValue::Number(MAX_TEXT_BYTES as f64)),
        DocError::Changed => AppError::new(ErrorCode::Conflict, "error.fileChanged"),
        DocError::AlreadyUtf8 => AppError::new(ErrorCode::InvalidArgument, "error.alreadyUtf8"),
        DocError::NotUtf8 => AppError::new(ErrorCode::EncodingUnsupported, "error.saveNotUtf8"),
    }
}

fn eol_to_dto(e: Eol) -> cd::Eol {
    match e {
        Eol::Lf => cd::Eol::Lf,
        Eol::Crlf => cd::Eol::Crlf,
        Eol::Mixed => cd::Eol::Mixed,
    }
}

fn eol_from_dto(e: cd::Eol) -> Eol {
    match e {
        cd::Eol::Lf => Eol::Lf,
        cd::Eol::Crlf => Eol::Crlf,
        cd::Eol::Mixed => Eol::Mixed,
    }
}

fn snapshot(s: Snapshot) -> cd::DocumentSnapshot {
    cd::DocumentSnapshot {
        read_only: (!s.utf8).then_some(cd::ReadOnlyReason::NonUtf8),
        eol: eol_to_dto(s.eol),
        path: s.path,
        text: s.text,
        disk_hash: s.disk_hash,
        bom: s.bom,
        encoding: s.encoding.into(),
    }
}

/// Opens a text file for the editor: UTF-8 with BOM/EOL/hash; binaries refused;
/// other encodings decoded read-only (TRD §3).
#[tauri::command]
pub fn fs_read_text(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<cd::DocumentSnapshot, AppError> {
    let input: cf::FsPathInput = parse(input)?;
    let fs = project_fs(&state, &input.project_id)?;
    docs::read(&fs, &input.path)
        .map(snapshot)
        .map_err(doc_error)
}

/// "Convert to UTF-8" after the user confirmed (only that file, only if unchanged).
#[tauri::command]
pub fn fs_convert_utf8(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<cd::DocumentSnapshot, AppError> {
    let input: cd::ConvertUtf8Input = parse(input)?;
    let fs = project_fs(&state, &input.project_id)?;
    docs::convert_to_utf8(&fs, &input.path, &input.expected_disk_hash)
        .map(snapshot)
        .map_err(doc_error)
}

/// JSON escaping can double LaTeX text (every backslash), plus the envelope.
const SAVE_PAYLOAD_MAX: usize = 2 * MAX_TEXT_BYTES + 64 * 1024;
const SAVE_ALL_MAX_FILES: usize = 500;
const SAVE_ALL_PAYLOAD_MAX: usize = 64 * 1024 * 1024;

fn save_one(fs: &ProjectFs, input: cd::SaveInput) -> Result<cd::SaveResult, AppError> {
    let saved = docs::save(
        fs,
        SaveRequest {
            path: &input.path,
            text: &input.text,
            expected_hash: input.expected_disk_hash.as_deref(),
            eol: eol_from_dto(input.eol),
            bom: input.bom,
        },
    )
    .map_err(doc_error)?;
    Ok(cd::SaveResult {
        path: input.path,
        disk_hash: saved.disk_hash,
        buffer: input.buffer,
        eol: eol_to_dto(saved.eol),
        eol_normalized: saved.normalized,
    })
}

/// Compare-and-swap atomic save (FR-01/FR-12): `CONFLICT` if the disk no longer
/// has `expectedDiskHash`; nothing is written then.
#[tauri::command]
pub fn fs_save(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<cd::SaveResult, AppError> {
    let input: cd::SaveInput = crate::errors::parse_payload(input, "input", SAVE_PAYLOAD_MAX)?;
    let fs = project_fs(&state, &input.project_id)?;
    save_one(&fs, input)
}

/// Saves each file independently (each one atomic); a failure never touches the
/// others and is reported in its own entry.
#[tauri::command]
pub fn fs_save_all(
    state: State<AppState>,
    inputs: serde_json::Value,
) -> Result<Vec<cd::SaveOutcome>, AppError> {
    let inputs: Vec<cd::SaveInput> =
        crate::errors::parse_payload(inputs, "inputs", SAVE_ALL_PAYLOAD_MAX)?;
    if inputs.len() > SAVE_ALL_MAX_FILES {
        return Err(
            AppError::new(ErrorCode::LimitExceeded, "error.limitExceeded")
                .detail("field", DetailValue::Text("inputs".into()))
                .detail("max", DetailValue::Number(SAVE_ALL_MAX_FILES as f64)),
        );
    }
    let Some(first) = inputs.first() else {
        return Ok(Vec::new());
    };
    if inputs.iter().any(|i| i.project_id != first.project_id) {
        return Err(
            AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                .detail("field", DetailValue::Text("projectId".into())),
        );
    }
    let fs = project_fs(&state, &first.project_id)?;
    Ok(inputs
        .into_iter()
        .map(|input| {
            let path = input.path.clone();
            match save_one(&fs, input) {
                Ok(r) => cd::SaveOutcome {
                    path,
                    result: Some(r),
                    error: None,
                },
                Err(e) => cd::SaveOutcome {
                    path,
                    result: None,
                    error: Some(e),
                },
            }
        })
        .collect())
}
