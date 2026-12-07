//! Build commands and the per-Workspace Build scheduler (M4-01, ADR-05). The
//! scheduler starts with the Workspace and closes with it; closing cancels the
//! active Build and drops the queue, and the close waits (bounded) until the
//! canceled Build's process tree is gone (M4-03). Builds run through the
//! snapshot store and the latexmk runner (`SnapshotExecutor`).

use crate::{AppState, dto, errors};
use application::build::{self as build_uc, Disposition, Gate, RequestDeps, RequestError};
use application::ports::ToolReadiness;
use contract::build::{
    BUILD_STATE_EVENT, BuildCancelInput, BuildDisposition, BuildRequest, BuildRequestOutcome,
    BuildStatus, ProjectSettings, ProjectUpdateSettings,
};
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::event::EventEnvelope;
use domain::build::Trigger;
use domain::ids::ProjectId;
use domain::toolchain::ToolState;
use infrastructure::build::{BuildService, BuildServiceConfig, BuildSink};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

/// How long closing waits for a canceled Build to stop: the supervisor's
/// SIGTERM → SIGKILL grace is 2 s.
pub(crate) const STOP_WAIT: Duration = Duration::from_secs(5);

/// The open Workspace's Build scheduler.
pub(crate) struct BuildSlot {
    project_id: ProjectId,
    generation: u32,
    service: BuildService,
}

fn slot(state: &AppState) -> MutexGuard<'_, Option<BuildSlot>> {
    state.build.lock().unwrap_or_else(|p| p.into_inner())
}

/// Emits `workspace://build-state` for one Workspace generation.
struct EventSink {
    app: AppHandle,
    project_id: String,
    generation: u32,
    available: bool,
}

impl BuildSink for EventSink {
    fn state(&self, sequence: u32, view: &application::build::View) {
        let state = self.app.state::<AppState>();
        if state.generation.load(Ordering::SeqCst) != self.generation {
            return; // the Workspace moved on
        }
        let envelope = EventEnvelope {
            project_id: Some(self.project_id.clone()),
            workspace_generation: self.generation,
            sequence,
            emitted_at: state.clock.now_utc(),
            payload: dto::build_status_to_dto(view, self.available),
        };
        if let Err(e) = self.app.emit(BUILD_STATE_EVENT, envelope) {
            eprintln!("build: emit failed: {e}");
        }
    }

    /// A succeeded Build has an Artifact candidate for the viewer (M4-05).
    fn completed(&self, build_id: &str, outcome: &domain::build::Outcome) {
        if *outcome == domain::build::Outcome::Succeeded {
            crate::artifact_cmds::announce_candidate(
                &self.app,
                &self.project_id,
                self.generation,
                build_id,
            );
        }
    }
}

/// Starts the scheduler for a newly opened Workspace (replacing any previous one).
pub(crate) fn start(app: &AppHandle, id: &ProjectId, generation: u32) {
    let state = app.state::<AppState>();
    stop_slot(&state);
    let debounce_ms = build_uc::settings(state.project_settings.as_ref(), id)
        .unwrap_or_default()
        .debounce_ms;
    let available = state.build_executor.available();
    let gate_app = app.clone();
    let service = BuildService::start(BuildServiceConfig {
        executor: state.build_executor.clone(),
        // A queued request is checked again when it starts (settings, Trust, tools…).
        replan: Arc::new(move |trigger, plan| {
            let state = gate_app.state::<AppState>();
            let tools = Readiness::of(&state);
            build_uc::replan(&deps(&state, &tools), trigger, plan)
        }),
        repo: state.builds.clone(),
        clock: state.clock.clone(),
        ids: state.ids.clone(),
        sink: Arc::new(crate::build_log_cmds::Sinks(vec![
            Arc::new(EventSink {
                app: app.clone(),
                project_id: id.as_str().to_owned(),
                generation,
                available,
            }),
            // M4-04: a Build that ends publishes its diagnostics.
            Arc::new(crate::build_log_cmds::DiagnosticsSink::new(
                app,
                id.as_str(),
                generation,
            )),
        ])),
        debounce_ms,
        runtime: tauri::async_runtime::handle().inner().clone(),
    });
    *slot(&state) = Some(BuildSlot {
        project_id: id.clone(),
        generation,
        service,
    });
    // The gate judges tools by the last detection of the TeX bin directory
    // (which also gives the versions recorded in the manifest): detect in the
    // background if that hasn't happened for the current directory yet.
    if !detected_here(&state) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            crate::ensure_detected(&app.state::<AppState>()).await;
        });
    }
}

/// The last detection probed the current TeX bin directory.
pub(crate) fn detected_here(state: &AppState) -> bool {
    Readiness::of(state).detected_here
}

/// Runs `detect` unless `fresh()` already holds, one at a time: a caller that
/// arrives while a detection runs waits for it, then finds it fresh.
pub(crate) async fn detect_once<Fut: std::future::Future<Output = ()>>(
    lock: &tokio::sync::Mutex<()>,
    fresh: impl Fn() -> bool,
    detect: impl FnOnce() -> Fut,
) {
    let _one = lock.lock().await;
    if !fresh() {
        detect().await;
    }
}

/// How long a Build request waits for a detection in flight before judging
/// the tools by their presence (versions unknown).
const DETECT_WAIT: Duration = Duration::from_secs(20);

/// Closes the open Workspace's scheduler and keeps it with the others still
/// stopping (dropping the ones that are done).
fn stop_slot(state: &AppState) {
    let closed = slot(state).take().map(|s| s.service);
    let mut stopping = state.stopping.lock().unwrap_or_else(|p| p.into_inner());
    stopping.retain(|s| !s.is_idle());
    if let Some(service) = closed {
        service.close();
        stopping.push(service);
    }
}

/// Another Project opened (also after Locate): the old scheduler is closed;
/// its canceled Build stops in the background (a Build of the same Project
/// waits for it in the executor, and close/exit wait for it too).
pub(crate) fn stop(app: &AppHandle) {
    stop_slot(&app.state::<AppState>());
}

/// The Workspace closes or the app exits: cancels the active Build and waits,
/// at most `limit`, until every canceled Build (this Workspace's and earlier
/// ones still stopping) has had its process tree stopped.
pub(crate) async fn stop_and_wait(app: &AppHandle, limit: Duration) {
    let state = app.state::<AppState>();
    stop_slot(&state);
    let services: Vec<BuildService> = state
        .stopping
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let all = async {
        for s in &services {
            s.wait_idle().await;
        }
    };
    if tokio::time::timeout(limit, all).await.is_err() {
        eprintln!("build: a canceled Build was still stopping when the Workspace closed");
    }
    state
        .stopping
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .retain(|s| !s.is_idle());
}

/// Trust was revoked: cancel the active Build and clear the queue.
pub(crate) fn cancel_for(app: &AppHandle, id: &ProjectId) {
    let state = app.state::<AppState>();
    if let Some(s) = slot(&state).as_ref().filter(|s| s.project_id == *id) {
        s.service.cancel(None);
    }
}

/// A Build plan carries the shell-escape mode: losing Trust or restricted
/// shell-escape must stop what runs with the old permissions.
pub(crate) fn trust_change_cancels(
    change: contract::trust::TrustChange,
    build_allowed: bool,
) -> bool {
    !build_allowed || change == contract::trust::TrustChange::DisableRestrictedShellEscape
}

/// The open Workspace's Build being executed, if any (M4-04: a log stream ends with it).
pub(crate) fn active_build_id(state: &AppState) -> Option<String> {
    slot(state)
        .as_ref()
        .and_then(|s| s.service.status().active.map(|a| a.build_id))
}

pub(crate) fn service_for(
    state: &AppState,
    id: &ProjectId,
    generation: u32,
) -> Option<BuildService> {
    slot(state)
        .as_ref()
        .filter(|s| s.project_id == *id && s.generation == generation)
        .map(|s| s.service.clone())
}

/// The absolute path of `tool` in the current TeX bin directory if the last
/// detection of that directory judged it ready (with no detection of it, if
/// it is there); `None` when missing or invalid. Nothing is run (M5-03: `synctex`).
pub(crate) fn ready_tool(state: &AppState, tool: &str) -> Option<PathBuf> {
    let r = Readiness::of(state);
    match r.state(tool) {
        ToolState::Ready { .. } => r.texbin().map(|d| d.join(tool)),
        _ => None,
    }
}

/// latexmk and the engines are judged by the last detection of the same TeX
/// bin directory, or else by the executable being there. Nothing is run.
struct Readiness {
    dir: Option<PathBuf>,
    detected: Vec<(String, ToolState)>,
    /// The last detection probed this directory.
    detected_here: bool,
}

impl Readiness {
    fn of(state: &AppState) -> Self {
        let dir = crate::resolve_texbin(state.toolchain.as_ref())
            .ok()
            .and_then(|(d, _)| d);
        let detected = state
            .detected
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .filter(|(d, _)| *d == dir)
            .map(|(_, tools)| tools.clone());
        Self {
            dir,
            detected_here: detected.is_some(),
            detected: detected.unwrap_or_default(),
        }
    }
}

impl ToolReadiness for Readiness {
    fn texbin(&self) -> Option<PathBuf> {
        self.dir.clone().filter(|d| d.is_absolute())
    }

    fn state(&self, tool: &str) -> ToolState {
        if let Some((_, s)) = self.detected.iter().find(|(t, _)| t == tool) {
            return s.clone();
        }
        match &self.dir {
            Some(d) if d.join(tool).is_file() => ToolState::Ready {
                version: String::new(),
            },
            _ => ToolState::Missing,
        }
    }
}

fn deps<'a>(state: &'a AppState, tools: &'a Readiness) -> RequestDeps<'a> {
    RequestDeps {
        trust: state.trust.as_ref(),
        main_doc: state.main_doc.as_ref(),
        settings: state.project_settings.as_ref(),
        folders: state.folders.as_ref(),
        sources: state.sources.as_ref(),
        tools,
        executor_available: state.build_executor.available(),
    }
}

pub fn request_error(e: RequestError) -> AppError {
    match e {
        RequestError::ProjectNotFound => AppError::new(ErrorCode::NotFound, "error.notFound")
            .detail("what", DetailValue::Text("project".into())),
        RequestError::NotTrusted => AppError::new(ErrorCode::NotTrusted, "error.notTrusted"),
        RequestError::ToolMissing { tool } => {
            AppError::new(ErrorCode::ToolMissing, "build.toolMissing")
                .detail("tool", DetailValue::Text(tool.into()))
        }
        RequestError::Unavailable => AppError::new(ErrorCode::ToolMissing, "build.unavailable")
            .detail("tool", DetailValue::Text("runner".into())),
        RequestError::NoMainDocument => AppError::new(ErrorCode::NotFound, "build.noMainDocument")
            .detail("action", DetailValue::Text("chooseMainDocument".into())),
        RequestError::InvalidRoot { root, reason } => {
            let e = AppError::new(ErrorCode::InvalidArgument, "build.invalidRoot")
                .detail("reason", DetailValue::Text(reason));
            match root {
                Some(r) => e.detail("root", DetailValue::Text(r)),
                None => e,
            }
        }
        RequestError::InvalidActivePath => {
            AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                .detail("field", DetailValue::Text("activePath".into()))
        }
        RequestError::UnsafeMainDocument { path, reason } => {
            use application::latexmk::UnsafeName;
            let reason_text = match reason {
                UnsafeName::Folder => "folder",
                UnsafeName::Character(_) => "character",
                UnsafeName::LeadingDash => "leadingDash",
                UnsafeName::NotTex => "notTex",
            };
            let e = AppError::new(ErrorCode::InvalidArgument, "build.unsafeName")
                .detail("field", DetailValue::Text("mainDocument".into()))
                .detail("path", DetailValue::Text(path))
                .detail("reason", DetailValue::Text(reason_text.into()));
            match reason {
                UnsafeName::Character(c) => e.detail("character", DetailValue::Text(c.into())),
                _ => e,
            }
        }
        RequestError::Storage(k) => errors::to_app_error(k),
    }
}

fn workspace_closed() -> AppError {
    AppError::new(ErrorCode::ProjectBusy, "error.projectNotOpen")
}

/// Manual or automatic Build of the resolved Main Document. Answers at once:
/// `accepted` (it runs now), `queued` (behind the active Build or the
/// debounce) or `ignored` (automatic while Auto build is off). The frontend has
/// already saved every buffer. `clean` ("Clean and rebuild", manual only)
/// empties the output directory in the Build's preparing phase (M4-02).
#[tauri::command]
pub async fn build_request(
    state: State<'_, AppState>,
    input: serde_json::Value,
) -> Result<BuildRequestOutcome, AppError> {
    let input: BuildRequest = errors::parse_payload(input, "input", 8192)?;
    if input.request_id.is_empty() || input.request_id.chars().count() > 64 {
        return Err(
            AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                .detail("field", DetailValue::Text("requestId".into())),
        );
    }
    let trigger = dto::trigger_from_dto(input.trigger);
    let clean = input.clean.unwrap_or(false);
    if clean && trigger != Trigger::Manual {
        // "Clean and rebuild" is an explicit user action, never an automatic Build.
        return Err(
            AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                .detail("field", DetailValue::Text("clean".into())),
        );
    }
    let (id, generation, root, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    // Judge the tools by a finished detection (it also gives the versions for
    // the manifest), waiting for one in flight; bounded, then by presence.
    if tokio::time::timeout(DETECT_WAIT, crate::ensure_detected(&state))
        .await
        .is_err()
    {
        eprintln!("build: toolchain detection is taking long; judging tools by presence");
    }
    let tools = Readiness::of(&state);
    let available = state.build_executor.available();
    let gate = build_uc::prepare(
        &deps(&state, &tools),
        &id,
        &root,
        trigger,
        input.active_path.as_deref(),
    )
    .map_err(request_error)?;
    let service = service_for(&state, &id, generation).ok_or_else(workspace_closed)?;
    match gate {
        Gate::Ignored => Ok(BuildRequestOutcome {
            request_id: input.request_id,
            disposition: BuildDisposition::Ignored,
            main_document: None,
            main_document_changed: false,
            engine: None,
            rejected_program: None,
            status: dto::build_status_to_dto(&service.status(), available),
        }),
        Gate::Ready {
            mut plan,
            main_changed,
            rejected_program,
            ..
        } => {
            plan.clean = clean;
            let main = plan.main_document.clone();
            let engine = dto::engine_to_dto(plan.engine);
            let (d, view) = service
                .request(trigger, plan)
                .map_err(|_| workspace_closed())?;
            Ok(BuildRequestOutcome {
                request_id: input.request_id,
                disposition: match d {
                    Disposition::Accepted => BuildDisposition::Accepted,
                    Disposition::Queued => BuildDisposition::Queued,
                },
                main_document: Some(main),
                main_document_changed: main_changed,
                engine: Some(engine),
                rejected_program,
                status: dto::build_status_to_dto(&view, available),
            })
        }
    }
}

/// Cancels the active Build (only `buildId` if given) and discards the pending request.
#[tauri::command]
pub fn build_cancel(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<BuildStatus, AppError> {
    let input: BuildCancelInput = errors::parse_payload(input, "input", 4096)?;
    let (id, generation, _, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    let available = state.build_executor.available();
    Ok(match service_for(&state, &id, generation) {
        Some(s) => dto::build_status_to_dto(&s.cancel(input.build_id.as_deref()), available),
        None => dto::idle_build_status(available),
    })
}

/// The current Build state: the snapshot taken after subscribing to `workspace://build-state`.
#[tauri::command]
pub fn build_status(state: State<AppState>, project_id: String) -> Result<BuildStatus, AppError> {
    let (id, generation, _, _) = crate::lsp_cmds::open_workspace(&state, &project_id)?;
    let available = state.build_executor.available();
    Ok(match service_for(&state, &id, generation) {
        Some(s) => dto::build_status_to_dto(&s.status(), available),
        None => dto::idle_build_status(available),
    })
}

/// Engine, Auto build, auto-save, debounce and timeout of a Project. Numbers
/// out of range are clamped; restricted shell-escape goes through `project_set_trust`.
#[tauri::command]
pub fn project_update_settings(
    state: State<AppState>,
    input: serde_json::Value,
) -> Result<ProjectSettings, AppError> {
    let input: ProjectUpdateSettings = errors::parse_payload(input, "input", 4096)?;
    let id = ProjectId::parse(&input.project_id).map_err(|_| errors::invalid_project_id())?;
    if state
        .projects
        .get(&id)
        .map_err(errors::to_app_error)?
        .is_none()
    {
        return Err(AppError::new(ErrorCode::NotFound, "error.notFound")
            .detail("what", DetailValue::Text("project".into())));
    }
    let next = build_uc::update_settings(
        state.project_settings.as_ref(),
        &id,
        dto::settings_change_from_dto(input.patch),
    )
    .map_err(errors::to_app_error)?;
    if let Some(s) = slot(&state).as_ref().filter(|s| s.project_id == id) {
        s.service.set_debounce(next.debounce_ms);
        if !next.auto_build {
            s.service.drop_pending_auto();
        }
    }
    Ok(dto::project_settings_to_dto(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_errors_map_to_the_taxonomy() {
        assert_eq!(
            request_error(RequestError::NotTrusted).code,
            ErrorCode::NotTrusted
        );
        let e = request_error(RequestError::ToolMissing { tool: "latexmk" });
        assert_eq!(
            (e.code, e.message_key.as_str()),
            (ErrorCode::ToolMissing, "build.toolMissing")
        );
        assert_eq!(
            e.details.unwrap().get("tool"),
            Some(&DetailValue::Text("latexmk".into()))
        );
        let e = request_error(RequestError::NoMainDocument);
        assert_eq!(
            e.details.unwrap().get("action"),
            Some(&DetailValue::Text("chooseMainDocument".into()))
        );
        assert_eq!(
            request_error(RequestError::Unavailable).code,
            ErrorCode::ToolMissing
        );
        let e = request_error(RequestError::UnsafeMainDocument {
            path: "b`x`.tex".into(),
            reason: application::latexmk::UnsafeName::Character('`'),
        });
        assert_eq!(
            (e.code, e.message_key.as_str()),
            (ErrorCode::InvalidArgument, "build.unsafeName")
        );
        let d = e.details.unwrap();
        assert_eq!(d.get("path"), Some(&DetailValue::Text("b`x`.tex".into())));
        assert_eq!(d.get("character"), Some(&DetailValue::Text("`".into())));
    }

    #[test]
    fn losing_trust_or_restricted_shell_escape_cancels_builds() {
        use contract::trust::TrustChange as C;
        assert!(trust_change_cancels(C::Revoke, false));
        assert!(trust_change_cancels(C::DisableRestrictedShellEscape, true));
        assert!(!trust_change_cancels(C::Grant, true));
        assert!(!trust_change_cancels(C::EnableRestrictedShellEscape, true));
    }

    #[tokio::test]
    async fn concurrent_requests_share_one_detection_and_wait_for_it() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        let lock = tokio::sync::Mutex::new(());
        let done = AtomicBool::new(false);
        let runs = AtomicUsize::new(0);
        let detect = || async {
            runs.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            done.store(true, Ordering::SeqCst);
        };
        let fresh = || done.load(Ordering::SeqCst);
        // The Workspace's background detection and a Build request at once:
        // the request returns only after the detection, which runs once.
        let (a, b) = (detect_once(&lock, fresh, detect), async {
            detect_once(&lock, fresh, detect).await;
            done.load(Ordering::SeqCst)
        });
        let ((), saw_detection) = tokio::join!(a, b);
        assert!(saw_detection);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        detect_once(&lock, fresh, detect).await;
        assert_eq!(runs.load(Ordering::SeqCst), 1, "fresh: not detected again");
    }

    #[test]
    fn readiness_prefers_the_last_detection_of_the_same_directory() {
        let tmp = std::env::temp_dir();
        let r = Readiness {
            dir: Some(tmp.clone()),
            detected: vec![("latexmk".into(), ToolState::Missing)],
            detected_here: true,
        };
        assert_eq!(r.state("latexmk"), ToolState::Missing);
        assert_eq!(r.state("surely-not-a-tool-xyz"), ToolState::Missing);
        assert_eq!(r.texbin(), Some(tmp.clone()));
        let none = Readiness {
            dir: None,
            detected: vec![],
            detected_here: false,
        };
        assert_eq!(none.state("pdflatex"), ToolState::Missing);
        assert_eq!(none.texbin(), None);
    }
}
