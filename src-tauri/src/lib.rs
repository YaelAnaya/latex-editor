//! Composition root: builds adapters, registers IPC commands. No business
//! logic lives here (TRD §1: IPC composes adapters).

mod artifact_cmds;
mod build_cmds;
mod build_log_cmds;
mod dto;
mod errors;
mod files_cmds;
mod lsp_cmds;
mod session_cmds;
mod sync_cmds;
mod system_cmds;
mod workspace_cmds;

use application::app_info::app_info as describe;
use application::ports::{
    BuildExecutor, BuildRepository, Clock, DraftRepository, FolderLocks, IdGenerator,
    MainDocumentRepository, ProcessRunner, ProjectFolders, ProjectRepository,
    ProjectSettingsRepository, SessionRepository, SourceReader, ToolchainConfig, TrustRepository,
};
use application::settings::{self as settings_uc, SettingsRepository};
use contract::error::AppError;
use contract::settings::{Settings, SettingsPatch};
use contract::system::{AppInfo, CspViolation};
use contract::toolchain::{TexbinSource, ToolchainReport, ToolchainSetPath};
use contract::trust::{Capabilities, ProjectSetTrust};
use domain::ids::ProjectId;
use infrastructure::artifacts::Artifacts;
use infrastructure::build::SnapshotExecutor;
use infrastructure::buildlog::BuildLogs;
use infrastructure::clock::SystemClock;
use infrastructure::db::artifacts::SqliteArtifacts;
use infrastructure::db::builds::SqliteBuilds;
use infrastructure::db::drafts::SqliteDrafts;
use infrastructure::db::project_settings::{SqliteMainDocument, SqliteProjectSettings};
use infrastructure::db::projects::SqliteProjects;
use infrastructure::db::sessions::SqliteSessions;
use infrastructure::db::settings::SqliteSettings;
use infrastructure::db::toolchain::SqliteToolchainConfig;
use infrastructure::db::trust::SqliteTrust;
use infrastructure::db::{Database, builds};
use infrastructure::folders::{DiskFolders, DiskLocks, UuidV4};
use infrastructure::latexmk::LatexmkRunner;
use infrastructure::process::Supervisor;
use infrastructure::snapshot::{OperationLocks, SnapshotStore};
use infrastructure::synctex::{LopdfPageBoxes, SyncService, SyncTexCli};
use infrastructure::version::CrateVersion;
use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};
use tauri::{Manager, RunEvent, State, WindowEvent};

/// A toolchain detection: the TeX bin directory probed and each tool's state.
pub(crate) type Detected = (
    Option<std::path::PathBuf>,
    Vec<(String, domain::toolchain::ToolState)>,
);

pub(crate) struct AppState {
    settings: Box<dyn SettingsRepository>,
    pub(crate) projects: Box<dyn ProjectRepository>,
    pub(crate) main_doc: Box<dyn MainDocumentRepository>,
    pub(crate) folders: Box<dyn ProjectFolders>,
    pub(crate) locks: Box<dyn FolderLocks>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdGenerator>,
    /// The open Workspace and what lives as long as it: the Project Folder lock
    /// and the watcher.
    pub(crate) open: Mutex<Option<(ProjectId, Box<dyn Any + Send>)>>,
    /// Bumped each time a Workspace opens; stamps its events (BACKEND_SCHEMA §5).
    pub(crate) generation: AtomicU32,
    pub(crate) sessions: Box<dyn SessionRepository>,
    pub(crate) drafts: Box<dyn DraftRepository>,
    /// The frontend was asked to resolve a close request at this time.
    pub(crate) close_pending: Mutex<Option<std::time::Instant>>,
    /// Closing for real: further close/exit requests are not held back.
    pub(crate) exiting: AtomicBool,
    pub(crate) toolchain: Box<dyn ToolchainConfig>,
    /// The open Workspace's TexLab (M3-01).
    pub(crate) lsp: Mutex<Option<lsp_cmds::LspSlot>>,
    pub(crate) trust: Box<dyn TrustRepository>,
    runner: Box<dyn ProcessRunner>,
    /// Serializes read-modify-write of settings.
    settings_lock: Mutex<()>,
    /// Build settings per Project (M4-01).
    pub(crate) project_settings: Box<dyn ProjectSettingsRepository>,
    pub(crate) sources: Box<dyn SourceReader>,
    pub(crate) builds: Arc<dyn BuildRepository>,
    /// Snapshot store + latexmk runner (M4-02/M4-03).
    pub(crate) build_executor: Arc<dyn BuildExecutor>,
    /// Build logs (in memory, kept on disk) and their diagnostics (M4-04).
    pub(crate) build_logs: Arc<BuildLogs>,
    /// The open Workspace's Build scheduler (M4-01).
    pub(crate) build: Mutex<Option<build_cmds::BuildSlot>>,
    /// The last toolchain detection and the TeX bin directory it probed.
    pub(crate) detected: Mutex<Option<Detected>>,
    /// Held while a toolchain detection runs: a Build request waits for one in flight.
    pub(crate) detecting: tokio::sync::Mutex<()>,
    /// Closed Build schedulers whose canceled Build may still be stopping
    /// (another Project opened, Locate): waited for on close and on exit.
    pub(crate) stopping: Mutex<Vec<infrastructure::build::BuildService>>,
    /// Artifact candidates, Last Good Artifacts and the PDF commands (M4-05).
    pub(crate) artifact: artifact_cmds::ArtifactState,
    /// SyncTeX forward/inverse and page boxes on Artifacts (M5-03).
    pub(crate) sync: SyncService,
}

#[tauri::command]
fn app_info() -> AppInfo {
    let i = describe(&CrateVersion(env!("CARGO_PKG_VERSION")));
    AppInfo {
        name: i.name,
        identifier: i.identifier,
        version: i.version,
    }
}

#[tauri::command]
fn settings_get(state: State<AppState>) -> Result<Settings, AppError> {
    settings_uc::get(state.settings.as_ref())
        .map(dto::settings_to_dto)
        .map_err(errors::to_app_error)
}

#[tauri::command]
fn settings_update(state: State<AppState>, patch: serde_json::Value) -> Result<Settings, AppError> {
    let patch: SettingsPatch = errors::parse_payload(patch, "patch", 4096)?;
    let _guard = state
        .settings_lock
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    settings_uc::update(state.settings.as_ref(), dto::patch_from_dto(patch))
        .map(dto::settings_to_dto)
        .map_err(errors::to_app_error)
}

/// Configured directory if it still exists, else the first platform default.
pub(crate) fn resolve_texbin(
    cfg: &dyn ToolchainConfig,
) -> Result<(Option<std::path::PathBuf>, TexbinSource), AppError> {
    if let Some(dir) = cfg.texbin().map_err(errors::to_app_error)? {
        return Ok((Some(dir.into()), TexbinSource::Configured));
    }
    Ok(
        match application::toolchain::default_texbin_candidates()
            .into_iter()
            .find(|d| d.is_dir())
        {
            Some(d) => (Some(d), TexbinSource::Default),
            None => (None, TexbinSource::None),
        },
    )
}

/// A fresh detection; detections never overlap (`AppState::detecting`).
pub(crate) async fn detect_report(state: &AppState) -> Result<ToolchainReport, AppError> {
    let _one = state.detecting.lock().await;
    detect_unlocked(state).await
}

/// Detects unless the last detection already covers the current TeX bin
/// directory. A caller that finds one in flight waits for it and uses it.
pub(crate) async fn ensure_detected(state: &AppState) {
    build_cmds::detect_once(
        &state.detecting,
        || build_cmds::detected_here(state),
        || async {
            if let Err(e) = detect_unlocked(state).await {
                eprintln!("toolchain: detection failed: {}", e.message_key);
            }
        },
    )
    .await;
}

async fn detect_unlocked(state: &AppState) -> Result<ToolchainReport, AppError> {
    let (dir, source) = resolve_texbin(state.toolchain.as_ref())?;
    let tools = match &dir {
        Some(d) => application::toolchain::detect(state.runner.as_ref(), d).await,
        None => domain::toolchain::TOOLS
            .iter()
            .map(|(t, _)| (*t, domain::toolchain::ToolState::Missing))
            .collect(),
    };
    *state.detected.lock().unwrap_or_else(|p| p.into_inner()) = Some((
        dir.clone(),
        tools
            .iter()
            .map(|(n, s)| ((*n).to_owned(), s.clone()))
            .collect(),
    ));
    Ok(ToolchainReport {
        texbin_dir: dir.map(|d| d.to_string_lossy().into_owned()),
        source,
        tools: tools
            .into_iter()
            .map(|(n, s)| dto::tool_status(n, s))
            .collect(),
    })
}

/// Runs each TeX tool with fixed arguments and reports ready / missing / invalid (TRD §5).
#[tauri::command]
async fn toolchain_detect(state: State<'_, AppState>) -> Result<ToolchainReport, AppError> {
    detect_report(&state).await
}

/// Sets (or, with null, clears) the TeX bin directory, then re-detects.
#[tauri::command]
async fn toolchain_set_path(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<ToolchainReport, AppError> {
    let input: ToolchainSetPath = errors::parse_payload(input, "input", 8192)?;
    let dir = match input.path.as_deref() {
        Some(p) => Some(application::toolchain::validate_texbin(p).map_err(errors::to_app_error)?),
        None => None,
    };
    state
        .toolchain
        .set_texbin(dir.as_deref().and_then(|d| d.to_str()))
        .map_err(errors::to_app_error)?;
    detect_report(&state).await
}

#[tauri::command]
fn project_capabilities(
    state: State<AppState>,
    project_id: String,
) -> Result<Capabilities, AppError> {
    let id = ProjectId::parse(&project_id).map_err(|_| errors::invalid_project_id())?;
    application::trust::capabilities(state.trust.as_ref(), &id)
        .map(dto::capabilities_to_dto)
        .map_err(errors::trust_error)
}

/// Grant/revoke Trust and toggle restricted shell-escape (needs Trust + `confirmed`).
/// Revoking Trust, or restricted shell-escape, cancels the active Build and clears the queue.
#[tauri::command]
fn project_set_trust(
    app: tauri::AppHandle,
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<Capabilities, AppError> {
    let input: ProjectSetTrust = errors::parse_payload(input, "input", 4096)?;
    let id = ProjectId::parse(&input.project_id).map_err(|_| errors::invalid_project_id())?;
    let caps = application::trust::apply(
        state.trust.as_ref(),
        &id,
        dto::trust_event(input.change, input.confirmed),
    )
    .map_err(errors::trust_error)?;
    if build_cmds::trust_change_cancels(input.change, caps.build) {
        build_cmds::cancel_for(&app, &id);
    }
    Ok(dto::capabilities_to_dto(caps))
}

/// CSP violations reported by the WebView. Goes to the app log (stderr until
/// the rotating log exists); never includes document content.
#[tauri::command]
fn log_csp_violation(violation: CspViolation) {
    let clip = |s: &str| s.chars().take(200).collect::<String>();
    eprintln!(
        "csp-violation directive={} blocked={} source={}",
        clip(&violation.directive),
        clip(&violation.blocked),
        clip(&violation.source)
    );
}

/// BACKEND_SCHEMA §6 startup: Builds left preparing, running or validating
/// become interrupted (here, before any new Build). Then, in the background
/// (`ArtifactState::start_recovery`), candidates never validated are dropped,
/// each Last Good Artifact is re-validated and each Project's cache is swept;
/// the PDF commands wait for it. Never rebuilds.
fn startup_recovery(db: &Arc<Database>, clock: &dyn Clock) -> Vec<ProjectId> {
    match builds::mark_interrupted(db, &clock.now_utc()) {
        Ok(0) => {}
        Ok(n) => eprintln!("startup: {n} interrupted build(s)"),
        Err(e) => eprintln!("startup: could not mark interrupted builds: {e}"),
    }
    SqliteProjects::new(db.clone())
        .list_recent(10_000)
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.id)
        .collect()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be the first plugin (M0-05): a second launch focuses this window and exits.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data = app.path().app_data_dir()?;
            let cache = app.path().app_cache_dir()?;
            let clock: Arc<dyn Clock> = Arc::new(SystemClock);
            let db = Arc::new(
                Database::open(&data.join("workspace.sqlite3"))
                    .map_err(|e| format!("database: {e}"))?,
            );
            let settings = SqliteSettings::new(db.clone(), clock.clone());
            if let Err(e) = settings.import_legacy_json(&data.join("settings.json")) {
                eprintln!("settings import skipped: {e}");
            }
            let builds: Arc<dyn BuildRepository> = Arc::new(SqliteBuilds::new(db.clone()));
            // One workspace operation lock per Project, shared by everything
            // that prepares snapshots (TRD §2); never held while compiling.
            let operation_locks = Arc::new(OperationLocks::default());
            let snapshots = Arc::new(SnapshotStore::new(cache.clone(), operation_locks.clone()));
            let artifacts = Arc::new(
                Artifacts::new(
                    cache.clone(),
                    Arc::new(SqliteArtifacts::new(db.clone())),
                    snapshots.clone(),
                    clock.clone(),
                    Arc::new(UuidV4),
                )
                .with_locks(operation_locks),
            );
            let recent = startup_recovery(&db, clock.as_ref());
            let artifact_state = artifact_cmds::ArtifactState::new(artifacts.clone());
            let sync = SyncService::new(
                artifacts.clone(),
                Arc::new(SyncTexCli::new(Arc::new(Supervisor))),
                Arc::new(LopdfPageBoxes),
            );
            artifact_state.start_recovery(recent);
            // Build logs (M4-04) are kept in the same cache, beside the artifacts.
            let build_logs = Arc::new(BuildLogs::persistent(cache.clone(), builds.clone()));
            let build_executor = Arc::new(
                SnapshotExecutor::new(
                    snapshots,
                    Arc::new(
                        LatexmkRunner::new(Arc::new(Supervisor)).with_logs(build_logs.clone()),
                    ),
                    builds.clone(),
                )
                .with_candidates(artifacts.clone()),
            );
            app.manage(AppState {
                settings: Box::new(settings),
                projects: Box::new(SqliteProjects::new(db.clone())),
                main_doc: Box::new(SqliteMainDocument::new(db.clone())),
                folders: Box::new(DiskFolders),
                locks: Box::new(DiskLocks(data.join("locks"))),
                clock: clock.clone(),
                ids: Arc::new(UuidV4),
                open: Mutex::new(None),
                generation: AtomicU32::new(0),
                sessions: Box::new(SqliteSessions::new(db.clone())),
                drafts: Box::new(SqliteDrafts::new(db.clone())),
                close_pending: Mutex::new(None),
                exiting: AtomicBool::new(false),
                toolchain: Box::new(SqliteToolchainConfig::new(db.clone(), clock.clone())),
                lsp: Mutex::new(None),
                trust: Box::new(SqliteTrust::new(db.clone())),
                runner: Box::new(Supervisor),
                settings_lock: Mutex::new(()),
                project_settings: Box::new(SqliteProjectSettings::new(db.clone())),
                sources: Box::new(DiskFolders),
                builds,
                build_executor,
                build_logs,
                build: Mutex::new(None),
                detected: Mutex::new(None),
                detecting: tokio::sync::Mutex::new(()),
                stopping: Mutex::new(Vec::new()),
                artifact: artifact_state,
                sync,
            });
            // An unbundled binary started from a terminal opens behind other windows otherwise (M0-01).
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            settings_get,
            settings_update,
            log_csp_violation,
            toolchain_detect,
            toolchain_set_path,
            project_capabilities,
            project_set_trust,
            workspace_cmds::project_list,
            workspace_cmds::project_open_dialog,
            workspace_cmds::project_open_recent,
            workspace_cmds::project_create_dialog,
            workspace_cmds::project_locate_dialog,
            workspace_cmds::project_set_main_document,
            workspace_cmds::project_close,
            files_cmds::fs_list,
            files_cmds::fs_create,
            files_cmds::fs_rename,
            files_cmds::fs_delete_preview,
            files_cmds::fs_delete,
            files_cmds::fs_reveal,
            files_cmds::fs_read_text,
            files_cmds::fs_convert_utf8,
            files_cmds::fs_save,
            files_cmds::fs_save_all,
            session_cmds::session_get,
            session_cmds::session_put,
            session_cmds::draft_put,
            session_cmds::draft_list,
            session_cmds::draft_discard,
            session_cmds::app_close_resolve,
            lsp_cmds::lsp_start,
            lsp_cmds::lsp_stop,
            lsp_cmds::lsp_restart,
            lsp_cmds::lsp_connect,
            lsp_cmds::lsp_send,
            build_cmds::project_update_settings,
            build_cmds::build_request,
            build_cmds::build_cancel,
            build_cmds::build_status,
            artifact_cmds::artifact_status,
            artifact_cmds::artifact_get,
            artifact_cmds::artifact_read_pdf,
            artifact_cmds::artifact_ack,
            build_log_cmds::build_logs,
            sync_cmds::sync_forward,
            sync_cmds::sync_inverse,
            sync_cmds::artifact_page_boxes,
            artifact_cmds::artifact_export,
            session_cmds::viewer_state_get,
            session_cmds::viewer_state_put,
            system_cmds::system_open_url
        ])
        // Closing the window or quitting first lets the frontend resolve unsaved
        // changes and flush Recovery Drafts and the session (APP_FLOW §7).
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && session_cmds::hold_close(window.app_handle())
            {
                api.prevent_close();
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building the application")
        .run(|app, event| match event {
            RunEvent::ExitRequested {
                code: None, api, ..
            } if session_cmds::hold_close(app) => api.prevent_exit(),
            // However the app ends, a running Build's process tree is stopped
            // first: nothing outlives the app (M4-03).
            RunEvent::Exit => tauri::async_runtime::block_on(build_cmds::stop_and_wait(
                app,
                build_cmds::STOP_WAIT,
            )),
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    /// The handler list above and the contract's command list must agree.
    #[test]
    fn registered_commands_match_the_contract() {
        let src = include_str!("lib.rs");
        let start = src.find("generate_handler![").unwrap() + "generate_handler![".len();
        let end = start + src[start..].find(']').unwrap();
        let mut registered: Vec<&str> = src[start..end]
            .split(',')
            .map(|s| s.trim().rsplit("::").next().unwrap_or(""))
            .filter(|s| !s.is_empty())
            .collect();
        let mut contract: Vec<&str> = contract::COMMANDS.to_vec();
        registered.sort_unstable();
        contract.sort_unstable();
        assert_eq!(registered, contract);
    }
}
