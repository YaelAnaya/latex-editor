//! Explorer commands (FR-01, M2-02). Every path is Project-relative and goes
//! through `ProjectFs` (lexical rules + capability handles, no symlinks); every
//! command requires the Project to be the open Workspace.

use crate::AppState;
use contract::documents as cd;
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::files as cf;
use domain::ids::ProjectId;
use domain::paths::PathError;
use infrastructure::documents::{self as docs, DocError, Snapshot};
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
        DocError::TooLarge => AppError::new(ErrorCode::LimitExceeded, "error.fileTooLarge").detail(
            "maxBytes",
            DetailValue::Number(domain::document::MAX_TEXT_BYTES as f64),
        ),
        DocError::Changed => AppError::new(ErrorCode::Conflict, "error.fileChanged"),
        DocError::AlreadyUtf8 => AppError::new(ErrorCode::InvalidArgument, "error.alreadyUtf8"),
    }
}

fn snapshot(s: Snapshot) -> cd::DocumentSnapshot {
    cd::DocumentSnapshot {
        read_only: (!s.utf8).then_some(cd::ReadOnlyReason::NonUtf8),
        eol: match s.eol {
            domain::document::Eol::Lf => cd::Eol::Lf,
            domain::document::Eol::Crlf => cd::Eol::Crlf,
            domain::document::Eol::Mixed => cd::Eol::Mixed,
        },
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
