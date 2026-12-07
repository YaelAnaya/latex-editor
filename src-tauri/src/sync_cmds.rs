//! SyncTeX commands (M5-03, FR-08, BACKEND_SCHEMA §4): `sync_forward`,
//! `sync_inverse` and `artifact_page_boxes` on a registered Artifact of the
//! open Workspace. Coordinates are SyncTeX's (big points from the MediaBox's
//! top-left, y down, owner decision D6); the frontend transforms them with the
//! page boxes. Trust is not required (owner decision D5, ADR-0011): the
//! pinned `synctex` runs read-only on Artifacts, with a closed argv, no
//! environment, a timeout and an output cap (`application::synctex`).

use crate::{AppState, errors};
use application::synctex::SyncError;
use contract::artifact::ArtifactGetInput;
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::sync::{PageBoxes, SyncBox, SyncForwardInput, SyncInverseInput, SyncLocation};
use domain::ids::ProjectId;
use domain::synctex::Freshness;
use infrastructure::synctex::SyncScope;
use std::path::PathBuf;
use std::time::Duration;
use tauri::State;

/// How long a SyncTeX request waits for a toolchain detection in flight
/// before judging `synctex` by its presence.
const DETECT_WAIT: Duration = Duration::from_secs(5);

/// The single mapping of SyncTeX failures to `AppError`.
pub(crate) fn sync_error(e: SyncError) -> AppError {
    match e {
        SyncError::UnknownArtifact => AppError::new(ErrorCode::NotFound, "artifact.notFound")
            .detail("what", DetailValue::Text("artifact".into())),
        SyncError::NoSyncTex => AppError::new(ErrorCode::SyncUnavailable, "sync.noFile"),
        SyncError::ToolMissing => AppError::new(ErrorCode::ToolMissing, "sync.toolMissing")
            .detail("tool", DetailValue::Text("synctex".into())),
        SyncError::ToolFailed => AppError::new(ErrorCode::ToolFailed, "sync.failed")
            .retryable()
            .detail("tool", DetailValue::Text("synctex".into())),
        SyncError::Timeout => AppError::new(ErrorCode::Timeout, "sync.timeout")
            .retryable()
            .detail("tool", DetailValue::Text("synctex".into())),
        SyncError::Stale { path, reason } => {
            let key = if reason == Freshness::NotInBuild {
                "sync.notInBuild"
            } else {
                "sync.stale"
            };
            AppError::new(ErrorCode::StaleVersion, key)
                .detail("path", DetailValue::Text(path))
                .detail("reason", DetailValue::Text(reason.as_str().into()))
        }
        SyncError::InvalidArgument { field, reason } => {
            AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                .detail("field", DetailValue::Text(field.into()))
                .detail("reason", DetailValue::Text(reason.into()))
        }
        SyncError::UnsafePath(why) => {
            eprintln!("synctex: refused a file name for the CLI ({why:?})");
            AppError::new(ErrorCode::InvalidArgument, "sync.unsafePath")
                .detail("field", DetailValue::Text("path".into()))
        }
        SyncError::UnsafeCachePath(why) => {
            eprintln!("synctex: the app cache path can't be given to the CLI ({why:?})");
            AppError::new(ErrorCode::IoError, "sync.unsafeCachePath")
                .detail("field", DetailValue::Text("cache".into()))
        }
        SyncError::Storage(k) => errors::to_app_error(k),
    }
}

/// Marks the Artifact as held by the viewer (as `artifact_read_pdf` does), so
/// the cache sweep keeps it while SyncTeX (or an export) works on it. An
/// unknown one is left to the command to refuse.
pub(crate) async fn pin(state: &AppState, project: &ProjectId, artifact_id: &str) {
    let artifacts = state.artifact.artifacts.clone();
    let (p, id) = (project.clone(), artifact_id.to_owned());
    let found = tauri::async_runtime::spawn_blocking(move || artifacts.get(&p, &id)).await;
    if let Ok(Ok(Some(a))) = found {
        state.artifact.opened(project, &a.build_id);
    }
}

/// `synctex` as the last detection of the current TeX bin directory judged it.
async fn synctex(state: &AppState) -> Option<PathBuf> {
    if tokio::time::timeout(DETECT_WAIT, crate::ensure_detected(state))
        .await
        .is_err()
    {
        eprintln!("synctex: toolchain detection is taking long; judging synctex by presence");
    }
    crate::build_cmds::ready_tool(state, "synctex")
}

/// Source line → boxes in the Artifact's PDF, best first (at most 16; empty
/// when SyncTeX has nothing there). `path` must be a file of the Artifact's
/// Build, unchanged on disk: `STALE_VERSION` (`sync.stale`, `details.path`,
/// `details.reason` = `diskChanged`|`deleted`; `sync.notInBuild` with
/// `notInBuild`) otherwise. `SYNC_UNAVAILABLE` without a SyncTeX file,
/// `TOOL_MISSING` without `synctex`, `TIMEOUT` past 5 s.
#[tauri::command]
pub async fn sync_forward(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<Vec<SyncBox>, AppError> {
    let input: SyncForwardInput = errors::parse_payload(input, "input", 16 * 1024)?;
    let (id, _, root, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    state.artifact.recovered().await;
    pin(&state, &id, &input.artifact_id).await;
    let tool = synctex(&state).await;
    let boxes = state
        .sync
        .forward(
            &SyncScope {
                project: &id,
                root: &root,
                tool,
            },
            &input.artifact_id,
            &input.path,
            input.line,
        )
        .await
        .map_err(sync_error)?;
    Ok(boxes
        .into_iter()
        .map(|b| SyncBox {
            page: b.page,
            x: b.x,
            y: b.y,
            width: b.width,
            height: b.height,
        })
        .collect())
}

/// PDF point → Project lines, best first (at most 16, deduplicated; empty
/// when nothing is there). Only files of the Artifact's Build inside the
/// Project Folder are returned; the best one must be unchanged on disk
/// (`STALE_VERSION` otherwise), alternatives in changed files are dropped.
#[tauri::command]
pub async fn sync_inverse(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<Vec<SyncLocation>, AppError> {
    let input: SyncInverseInput = errors::parse_payload(input, "input", 4096)?;
    let (id, _, root, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    state.artifact.recovered().await;
    pin(&state, &id, &input.artifact_id).await;
    let tool = synctex(&state).await;
    let found = state
        .sync
        .inverse(
            &SyncScope {
                project: &id,
                root: &root,
                tool,
            },
            &input.artifact_id,
            input.page,
            input.x,
            input.y,
        )
        .await
        .map_err(sync_error)?;
    Ok(found
        .into_iter()
        .map(|l| SyncLocation {
            path: l.path,
            line: l.line,
            column: l.column,
        })
        .collect())
}

/// `{ media, crop, rotate }` per page of an Artifact's PDF (read on first
/// request, kept in memory per Artifact): SyncTeX's origin is the MediaBox,
/// which PDF.js does not expose.
#[tauri::command]
pub async fn artifact_page_boxes(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<Vec<PageBoxes>, AppError> {
    let input: ArtifactGetInput = errors::parse_payload(input, "input", 4096)?;
    let (id, _, _, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    state.artifact.recovered().await;
    pin(&state, &id, &input.artifact_id).await;
    let boxes = state
        .sync
        .page_boxes(&id, &input.artifact_id)
        .await
        .map_err(sync_error)?;
    Ok(boxes
        .iter()
        .map(|b| PageBoxes {
            media: b.media,
            crop: b.crop,
            rotate: b.rotate,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use contract::error::DetailValue::Text;

    #[test]
    fn sync_errors_map_to_the_contract() {
        let e = sync_error(SyncError::Stale {
            path: "chapters/method.tex".into(),
            reason: Freshness::DiskChanged,
        });
        assert_eq!(
            (e.code, e.message_key.as_str()),
            (ErrorCode::StaleVersion, "sync.stale")
        );
        let d = e.details.unwrap();
        assert_eq!(d["path"], Text("chapters/method.tex".into()));
        assert_eq!(d["reason"], Text("diskChanged".into()));
        let e = sync_error(SyncError::Stale {
            path: "x.tex".into(),
            reason: Freshness::Deleted,
        });
        assert_eq!(e.details.unwrap()["reason"], Text("deleted".into()));
        let e = sync_error(SyncError::Stale {
            path: "new.tex".into(),
            reason: Freshness::NotInBuild,
        });
        assert_eq!(
            (e.code, e.message_key.as_str()),
            (ErrorCode::StaleVersion, "sync.notInBuild")
        );
        for (err, code, key) in [
            (
                SyncError::NoSyncTex,
                ErrorCode::SyncUnavailable,
                "sync.noFile",
            ),
            (
                SyncError::ToolMissing,
                ErrorCode::ToolMissing,
                "sync.toolMissing",
            ),
            (SyncError::ToolFailed, ErrorCode::ToolFailed, "sync.failed"),
            (SyncError::Timeout, ErrorCode::Timeout, "sync.timeout"),
            (
                SyncError::UnknownArtifact,
                ErrorCode::NotFound,
                "artifact.notFound",
            ),
            (
                SyncError::UnsafePath(application::synctex::UnsafePath::Character('$')),
                ErrorCode::InvalidArgument,
                "sync.unsafePath",
            ),
            (
                SyncError::UnsafeCachePath(application::synctex::UnsafePath::Character('$')),
                ErrorCode::IoError,
                "sync.unsafeCachePath",
            ),
        ] {
            let e = sync_error(err);
            assert_eq!((e.code, e.message_key.as_str()), (code, key));
        }
        assert_eq!(
            sync_error(SyncError::ToolMissing).details.unwrap()["tool"],
            Text("synctex".into())
        );
        assert!(sync_error(SyncError::Timeout).retryable);
    }
}
