//! Build orchestration (FR-06, ADR-05, TRD §5): the request gate (Trust,
//! toolchain, Main Document and engine resolution), Build settings, and the
//! per-Workspace scheduler.
//!
//! The scheduler is sans-IO: it receives requests, executor reports and the
//! current time (milliseconds on a monotonic clock, virtual in tests) and
//! answers with effects for a driver to perform (start or cancel a Build,
//! persist a durable status, arm the timer, publish the state). The tokio
//! driver lives in `infrastructure::build`.

use crate::error::AppErrorKind;
use crate::ports::{
    BuildJob, BuildPlan, BuildToolchain, IdGenerator, MainDocumentRepository, ProjectFolders,
    ProjectSettingsRepository, SourceReader, ToolReadiness, ToolVersions, TrustRepository,
};
use domain::build::{
    BuildSettings, BuildSettingsChange, MainSource, Outcome, Phase, ResolveError, Status, Trigger,
    resolve_engine, resolve_main,
};
use domain::ids::ProjectId;
use domain::magic::Engine;
use domain::toolchain::ToolState;
use domain::trust::{ShellEscape, Trust};
use std::path::Path;
use std::time::Duration;

/// Milliseconds on the driver's monotonic clock.
pub type Millis = u64;

/// Re-runs the request gate for a pending request when it is about to start:
/// settings, Trust, the Main Document or the toolchain may have changed while
/// it waited. `None` drops the request.
pub type Replan<'a> = &'a dyn Fn(Trigger, &BuildPlan) -> Option<BuildPlan>;

/// The Build being executed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Active {
    pub build_id: String,
    pub trigger: Trigger,
    pub plan: BuildPlan,
    pub phase: Phase,
    /// Cancel was requested; the executor is stopping it.
    pub canceling: bool,
}

/// The single coalesced request waiting to run (runtime `queued`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub trigger: Trigger,
    pub plan: BuildPlan,
    /// When it may start: now for a manual request, after the debounce for an automatic one.
    pub due: Millis,
}

/// The last Build that ended in this Workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub build_id: String,
    pub trigger: Trigger,
    pub main_document: String,
    pub engine: Engine,
    pub status: Status,
    pub error_code: Option<String>,
    /// The tool that is missing or could not run, for `TOOL_MISSING`/`TOOL_FAILED`.
    pub failed_tool: Option<String>,
}

/// What the UI shows (`build_status` and `workspace://build-state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewState {
    Idle,
    /// A request waits for its debounce, with nothing running.
    Queued,
    Preparing,
    Running,
    Validating,
    Canceling,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub state: ViewState,
    pub active: Option<Active>,
    pub pending: Option<Trigger>,
    pub last: Option<Finished>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Insert the `build` row (`preparing`) and run the executor.
    Start(BuildJob),
    /// Signal the executor of this Build to stop.
    Cancel { build_id: String },
    /// Persist a durable status; terminal ones also set `finished_at`. Never
    /// `succeeded`: only the viewer's ack writes it (M4-05).
    Record {
        build_id: String,
        status: Status,
        error_code: Option<String>,
    },
    /// A Build ended normally in an open Workspace: a succeeded one has an
    /// Artifact candidate to announce (M4-05). Never emitted for canceled
    /// Builds or after close.
    Completed { build_id: String, outcome: Outcome },
    /// The next deadline changed: re-arm the timer.
    Wake { at: Millis },
    /// The view changed: publish it.
    Changed,
}

/// Answer to `build_request`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// It became the active Build.
    Accepted,
    /// It waits (behind the active Build, or for the debounce), replacing any earlier pending request.
    Queued,
}

/// The Workspace closed: nothing new is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

/// Policy (TRD §5, ADR-05): one active Build; a single pending request, the
/// most recent; automatic requests are debounced (trailing) and a manual one
/// skips the debounce; cancel discards the pending request; after close no
/// result is promoted. It holds no lock and runs nothing itself.
#[derive(Debug)]
pub struct Scheduler {
    debounce: Millis,
    active: Option<Active>,
    pending: Option<Pending>,
    last: Option<Finished>,
    closed: bool,
}

impl Scheduler {
    pub fn new(debounce_ms: u32) -> Self {
        Self {
            debounce: Millis::from(debounce_ms),
            active: None,
            pending: None,
            last: None,
            closed: false,
        }
    }

    /// New debounce for later automatic requests (settings changed).
    pub fn set_debounce(&mut self, debounce_ms: u32) {
        self.debounce = Millis::from(debounce_ms);
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn request(
        &mut self,
        trigger: Trigger,
        plan: BuildPlan,
        now: Millis,
        ids: &dyn IdGenerator,
    ) -> Result<(Disposition, Vec<Effect>), Closed> {
        if self.closed {
            return Err(Closed);
        }
        let mut fx = Vec::new();
        // A requested "Clean and rebuild" survives coalescing until a Build runs it.
        let plan = BuildPlan {
            clean: plan.clean || self.pending.as_ref().is_some_and(|p| p.plan.clean),
            ..plan
        };
        let disposition = match (trigger, &self.active) {
            (Trigger::Manual, None) => {
                // A manual Build supersedes a debounced automatic one: it compiles the same disk.
                self.pending = None;
                self.start(Trigger::Manual, plan, ids, &mut fx);
                Disposition::Accepted
            }
            (Trigger::Manual, Some(_)) => {
                self.pending = Some(Pending {
                    trigger: Trigger::Manual,
                    plan,
                    due: now,
                });
                Disposition::Queued
            }
            (Trigger::Auto, _) => {
                let pending = match self.pending.take() {
                    // A waiting manual request keeps its priority; the latest plan wins.
                    Some(p) if p.trigger == Trigger::Manual => Pending { plan, ..p },
                    _ => Pending {
                        trigger: Trigger::Auto,
                        plan,
                        due: now + self.debounce,
                    },
                };
                if self.active.is_none() {
                    fx.push(Effect::Wake { at: pending.due });
                }
                self.pending = Some(pending);
                Disposition::Queued
            }
        };
        fx.push(Effect::Changed);
        Ok((disposition, fx))
    }

    /// The timer fired: start the pending request (re-planned) if it is due and nothing runs.
    pub fn wake(&mut self, now: Millis, ids: &dyn IdGenerator, replan: Replan) -> Vec<Effect> {
        let mut fx = Vec::new();
        if self.start_due(now, ids, replan, &mut fx) {
            fx.push(Effect::Changed);
        }
        fx
    }

    /// Auto build was turned off: a waiting automatic request must not run.
    pub fn drop_pending_auto(&mut self) -> Vec<Effect> {
        if self
            .pending
            .take_if(|p| p.trigger == Trigger::Auto)
            .is_some()
            && !self.closed
        {
            vec![Effect::Changed]
        } else {
            Vec::new()
        }
    }

    /// The executor reports a new phase of its Build.
    pub fn progress(&mut self, build_id: &str, phase: Phase) -> Vec<Effect> {
        let Some(a) = self.active.as_mut().filter(|a| a.build_id == build_id) else {
            return Vec::new();
        };
        if a.canceling || !a.phase.can_advance_to(phase) {
            return Vec::new();
        }
        a.phase = phase;
        let mut fx = vec![Effect::Record {
            build_id: build_id.to_owned(),
            status: Status::of_phase(phase),
            error_code: None,
        }];
        if !self.closed {
            fx.push(Effect::Changed);
        }
        fx
    }

    /// The executor finished. A canceled Build, or one that outlived its
    /// Workspace, is recorded as canceled and never promoted.
    pub fn finished(
        &mut self,
        build_id: &str,
        outcome: Outcome,
        now: Millis,
        ids: &dyn IdGenerator,
        replan: Replan,
    ) -> Vec<Effect> {
        let Some(a) = self.active.take_if(|a| a.build_id == build_id) else {
            return Vec::new(); // not ours (or already finished): dropped
        };
        let outcome = if a.canceling || self.closed {
            Outcome::Canceled
        } else {
            outcome
        };
        let status = Status::of_outcome(&outcome);
        let (error_code, failed_tool) = match &outcome {
            Outcome::Failed { error_code, tool } => (Some(error_code.clone()), tool.clone()),
            _ => (None, None),
        };
        // A run that succeeded has published an Artifact candidate: its row
        // stays `validating` until the viewer's ack promotes it to `succeeded`
        // (or fails it), in the same transaction as the Last Good Artifact
        // (M4-05). Every other end is recorded now.
        let mut fx = Vec::new();
        if status != Status::Succeeded {
            fx.push(Effect::Record {
                build_id: a.build_id.clone(),
                status,
                error_code: error_code.clone(),
            });
        }
        if self.closed {
            return fx;
        }
        if outcome != Outcome::Canceled {
            fx.push(Effect::Completed {
                build_id: a.build_id.clone(),
                outcome,
            });
        }
        self.last = Some(Finished {
            build_id: a.build_id,
            trigger: a.trigger,
            main_document: a.plan.main_document,
            engine: a.plan.engine,
            status,
            error_code,
            failed_tool,
        });
        self.start_due(now, ids, replan, &mut fx);
        if let (None, Some(p)) = (&self.active, &self.pending) {
            fx.push(Effect::Wake { at: p.due });
        }
        fx.push(Effect::Changed);
        fx
    }

    /// The viewer rejected the candidate of a Build that already ended (M4-05):
    /// if it is the last one shown, it now reads as failed with `ARTIFACT_INVALID`.
    pub fn artifact_rejected(&mut self, build_id: &str) -> Vec<Effect> {
        match self.last.as_mut().filter(|l| l.build_id == build_id) {
            Some(l) if !self.closed => {
                l.status = Status::Failed;
                l.error_code = Some("ARTIFACT_INVALID".into());
                l.failed_tool = None;
                vec![Effect::Changed]
            }
            _ => Vec::new(),
        }
    }

    /// Cancels the active Build and discards the pending request. With
    /// `build_id`, only if that Build is still the active one: a stale cancel
    /// (the Build already ended) leaves the queue alone. Empty when nothing changed.
    pub fn cancel(&mut self, build_id: Option<&str>) -> Vec<Effect> {
        let mut fx = Vec::new();
        let current =
            build_id.is_none_or(|id| self.active.as_ref().is_some_and(|a| a.build_id == id));
        if !current {
            return fx;
        }
        let dropped = self.pending.take().is_some();
        if let Some(a) = self
            .active
            .as_mut()
            .filter(|a| !a.canceling && build_id.is_none_or(|id| id == a.build_id))
        {
            a.canceling = true;
            fx.push(Effect::Cancel {
                build_id: a.build_id.clone(),
            });
        }
        if (dropped || !fx.is_empty()) && !self.closed {
            fx.push(Effect::Changed);
        }
        fx
    }

    /// The Workspace closed (or another Project opened): cancel everything; any
    /// result that still arrives is dropped.
    pub fn close(&mut self) -> Vec<Effect> {
        let fx = self.cancel(None);
        self.closed = true;
        fx.into_iter()
            .filter(|e| !matches!(e, Effect::Changed))
            .collect()
    }

    /// When the timer must fire next.
    pub fn next_wake(&self) -> Option<Millis> {
        match (&self.active, &self.pending) {
            (None, Some(p)) if !self.closed => Some(p.due),
            _ => None,
        }
    }

    pub fn view(&self) -> View {
        let state = match &self.active {
            Some(a) if a.canceling => ViewState::Canceling,
            Some(a) => match a.phase {
                Phase::Preparing => ViewState::Preparing,
                Phase::Running => ViewState::Running,
                Phase::Validating => ViewState::Validating,
            },
            None if self.pending.is_some() => ViewState::Queued,
            None => ViewState::Idle,
        };
        View {
            state,
            active: self.active.clone(),
            pending: self.pending.as_ref().map(|p| p.trigger),
            last: self.last.clone(),
        }
    }

    /// Starts the due pending request with a fresh plan. True when the view
    /// changed (started, or dropped because the gate now refuses it).
    fn start_due(
        &mut self,
        now: Millis,
        ids: &dyn IdGenerator,
        replan: Replan,
        fx: &mut Vec<Effect>,
    ) -> bool {
        if self.closed || self.active.is_some() {
            return false;
        }
        let Some(p) = self.pending.take_if(|p| p.due <= now) else {
            return false;
        };
        if let Some(plan) = replan(p.trigger, &p.plan) {
            self.start(p.trigger, plan, ids, fx);
        }
        true
    }

    fn start(
        &mut self,
        trigger: Trigger,
        plan: BuildPlan,
        ids: &dyn IdGenerator,
        fx: &mut Vec<Effect>,
    ) {
        let build_id = ids.new_id();
        self.active = Some(Active {
            build_id: build_id.clone(),
            trigger,
            plan: plan.clone(),
            phase: Phase::Preparing,
            canceling: false,
        });
        fx.push(Effect::Start(BuildJob {
            build_id,
            trigger,
            plan,
        }));
    }
}

/// What the gate needs to decide a request.
pub struct RequestDeps<'a> {
    pub trust: &'a dyn TrustRepository,
    pub main_doc: &'a dyn MainDocumentRepository,
    pub settings: &'a dyn ProjectSettingsRepository,
    pub folders: &'a dyn ProjectFolders,
    pub sources: &'a dyn SourceReader,
    pub tools: &'a dyn ToolReadiness,
    pub executor_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    ProjectNotFound,
    NotTrusted,
    /// latexmk or the engine is missing or broken.
    ToolMissing {
        tool: &'static str,
    },
    /// No runner can enforce the process policy on this platform.
    Unavailable,
    /// "Choose a Main Document".
    NoMainDocument,
    /// `% !TEX root` is invalid or names a file that does not exist.
    InvalidRoot {
        root: Option<String>,
        reason: String,
    },
    InvalidActivePath,
    /// The Main Document's name can't be passed to latexmk safely
    /// ([`crate::latexmk::check_main_document`]): the user must rename it.
    UnsafeMainDocument {
        path: String,
        reason: crate::latexmk::UnsafeName,
    },
    Storage(AppErrorKind),
}

impl From<AppErrorKind> for RequestError {
    fn from(e: AppErrorKind) -> Self {
        Self::Storage(e)
    }
}

/// A request that passed the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
// One value per request, moved straight into the scheduler: boxing the plan buys nothing.
#[allow(clippy::large_enum_variant)]
pub enum Gate {
    /// An automatic request while Auto build is off: nothing to do.
    Ignored,
    Ready {
        plan: BuildPlan,
        /// `% !TEX root` changed the active Main Document (now persisted).
        main_changed: bool,
        /// A `% !TEX program` outside the allowlist: reported, ignored.
        rejected_program: Option<String>,
        settings: BuildSettings,
    },
}

/// Decides whether a Build may be requested and what it compiles. Nothing is
/// started here; on success a `% !TEX root` Main Document is persisted.
pub fn prepare(
    d: &RequestDeps,
    id: &ProjectId,
    root: &Path,
    trigger: Trigger,
    active_path: Option<&str>,
) -> Result<Gate, RequestError> {
    let trust = d.trust.get(id)?.ok_or(RequestError::ProjectNotFound)?;
    let Trust::Trusted {
        restricted_shell_escape,
    } = trust
    else {
        return Err(RequestError::NotTrusted);
    };
    let settings = d.settings.get(id)?.sanitized();
    if trigger == Trigger::Auto && !settings.auto_build_effective(true) {
        return Ok(Gate::Ignored);
    }
    if let Some(p) = active_path {
        domain::paths::validate(p).map_err(|_| RequestError::InvalidActivePath)?;
    }
    let active_text = active_path
        .filter(|p| domain::magic::is_tex_source(p))
        .and_then(|p| d.sources.head(root, p).map(|t| (p, t)));
    let configured = d.main_doc.get(id)?.filter(|m| d.folders.is_file(root, m));
    let (main, source) = resolve_main(
        active_text.as_ref().map(|(p, t)| (*p, t.as_str())),
        configured.as_deref(),
    )
    .map_err(|e| match e {
        ResolveError::NoMainDocument => RequestError::NoMainDocument,
        ResolveError::InvalidRoot(r) => RequestError::InvalidRoot {
            root: None,
            reason: format!("{r:?}"),
        },
    })?;
    if source == MainSource::Magic
        && (domain::paths::validate(&main).is_err() || !d.folders.is_file(root, &main))
    {
        return Err(RequestError::InvalidRoot {
            root: Some(main),
            reason: "not an existing .tex file".into(),
        });
    }
    // Before anything else can use it: latexmk would hand an unsafe name to `sh`.
    if let Err(reason) = crate::latexmk::check_main_document(&main) {
        return Err(RequestError::UnsafeMainDocument { path: main, reason });
    }
    let main_text = d.sources.head(root, &main).unwrap_or_default();
    let (engine, rejected_program) = resolve_engine(&main_text, settings.engine);
    let texbin = d
        .tools
        .texbin()
        .ok_or(RequestError::ToolMissing { tool: "latexmk" })?;
    let mut versions = [None, None];
    for (slot, tool) in versions.iter_mut().zip(["latexmk", engine.as_str()]) {
        match d.tools.state(tool) {
            ToolState::Ready { version } => *slot = Some(version).filter(|v| !v.is_empty()),
            _ => return Err(RequestError::ToolMissing { tool }),
        }
    }
    let [latexmk_version, engine_version] = versions;
    if !d.executor_available {
        return Err(RequestError::Unavailable);
    }
    let main_changed = source == MainSource::Magic && configured.as_deref() != Some(main.as_str());
    if main_changed {
        d.main_doc.set(id, Some(&main))?;
    }
    Ok(Gate::Ready {
        plan: BuildPlan {
            project_id: id.clone(),
            project_root: root.to_path_buf(),
            main_document: main,
            active_path: active_path.map(str::to_owned),
            engine,
            shell_escape: if restricted_shell_escape {
                ShellEscape::Restricted
            } else {
                ShellEscape::Off
            },
            timeout: Duration::from_secs(u64::from(settings.timeout_seconds)),
            clean: false,
            toolchain: BuildToolchain {
                texbin,
                versions: ToolVersions {
                    latexmk: latexmk_version,
                    engine: engine_version,
                },
            },
        },
        main_changed,
        rejected_program,
        settings,
    })
}

/// The gate again for a queued request about to start (see [`Replan`]): the
/// same checks with the same active file, so a changed engine, Main Document,
/// timeout, shell-escape, Auto build or Trust applies. A requested "Clean and
/// rebuild" is kept. `None` when it is now refused or ignored.
pub fn replan(d: &RequestDeps, trigger: Trigger, plan: &BuildPlan) -> Option<BuildPlan> {
    match prepare(
        d,
        &plan.project_id,
        &plan.project_root,
        trigger,
        plan.active_path.as_deref(),
    ) {
        Ok(Gate::Ready { plan: next, .. }) => Some(BuildPlan {
            clean: plan.clean,
            ..next
        }),
        Ok(Gate::Ignored) | Err(_) => None,
    }
}

/// The Project's Build settings (defaults when none are stored).
pub fn settings(
    repo: &dyn ProjectSettingsRepository,
    id: &ProjectId,
) -> Result<BuildSettings, AppErrorKind> {
    Ok(repo.get(id)?.sanitized())
}

/// `project_update_settings`: applies the patch, clamping numbers into range.
pub fn update_settings(
    repo: &dyn ProjectSettingsRepository,
    id: &ProjectId,
    change: BuildSettingsChange,
) -> Result<BuildSettings, AppErrorKind> {
    let next = settings(repo, id)?.apply(change);
    repo.set(id, &next)?;
    Ok(next)
}

#[cfg(test)]
mod tests;
