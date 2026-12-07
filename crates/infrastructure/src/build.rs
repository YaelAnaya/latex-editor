//! The per-Workspace Build service (ADR-05, TRD §5): drives the sans-IO
//! `application::build::Scheduler` on tokio. It arms the debounce timer, runs
//! Builds through the `BuildExecutor` port, persists durable statuses and
//! publishes every state change with a monotonic sequence. No lock is held
//! while a Build runs: the scheduler's mutex only guards its bookkeeping.

use application::artifact::CandidatePublisher;
use application::build::{Closed, Disposition, Effect, Scheduler, View};
use application::ports::{
    BoxFuture, BuildExecutor, BuildJob, BuildPlan, BuildProgress, BuildRecord, BuildRepository,
    BuildRunner, Cancel, Clock, IdGenerator, SnapshotError, Snapshotter,
};
use domain::build::{Outcome, Phase, Status, Trigger};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::Instant;

/// Where the service publishes. Called with the service's lock held: a sink
/// must not call back into the service.
pub trait BuildSink: Send + Sync {
    /// The view changed. `sequence` starts at 0 and grows by one per call.
    fn state(&self, sequence: u32, view: &View);
    /// A Build of the open Workspace ended normally (never canceled ones).
    /// The Artifact candidate hooks in here (M4-05).
    fn completed(&self, _build_id: &str, _outcome: &Outcome) {}
}

/// The request gate run again when a queued request is about to start
/// (`application::build::replan`); `None` drops it. Called with the service's lock held.
pub type Replanner = Arc<dyn Fn(Trigger, &BuildPlan) -> Option<BuildPlan> + Send + Sync>;

pub struct BuildServiceConfig {
    pub executor: Arc<dyn BuildExecutor>,
    pub replan: Replanner,
    pub repo: Arc<dyn BuildRepository>,
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdGenerator>,
    pub sink: Arc<dyn BuildSink>,
    pub debounce_ms: u32,
    pub runtime: tokio::runtime::Handle,
}

/// One per open Workspace; cloning shares it. `close` when the Workspace ends.
#[derive(Clone)]
pub struct BuildService {
    inner: Arc<Inner>,
}

struct Inner {
    cfg: BuildServiceConfig,
    core: Mutex<Core>,
    wake: Notify,
    /// Signalled whenever an executor finishes.
    ended: Notify,
    epoch: Instant,
}

struct Core {
    scheduler: Scheduler,
    cancels: HashMap<String, Cancel>,
    sequence: u32,
}

impl BuildService {
    pub fn start(cfg: BuildServiceConfig) -> Self {
        let runtime = cfg.runtime.clone();
        let inner = Arc::new(Inner {
            core: Mutex::new(Core {
                scheduler: Scheduler::new(cfg.debounce_ms),
                cancels: HashMap::new(),
                sequence: 0,
            }),
            cfg,
            wake: Notify::new(),
            ended: Notify::new(),
            epoch: Instant::now(),
        });
        runtime.spawn(timer(inner.clone()));
        Self { inner }
    }

    pub fn request(
        &self,
        trigger: Trigger,
        plan: BuildPlan,
    ) -> Result<(Disposition, View), Closed> {
        let i = &self.inner;
        let mut core = i.lock();
        let (d, fx) = core
            .scheduler
            .request(trigger, plan, i.now(), i.cfg.ids.as_ref())?;
        i.apply(&mut core, fx);
        Ok((d, core.scheduler.view()))
    }

    /// Cancels the active Build (only `build_id` if given) and clears the queue.
    pub fn cancel(&self, build_id: Option<&str>) -> View {
        let i = &self.inner;
        let mut core = i.lock();
        let fx = core.scheduler.cancel(build_id);
        i.apply(&mut core, fx);
        core.scheduler.view()
    }

    pub fn status(&self) -> View {
        self.inner.lock().scheduler.view()
    }

    pub fn set_debounce(&self, debounce_ms: u32) {
        self.inner.lock().scheduler.set_debounce(debounce_ms);
    }

    /// The viewer rejected the candidate of `build_id` (M4-05): the last
    /// Build shown reads as failed with `ARTIFACT_INVALID`.
    pub fn artifact_rejected(&self, build_id: &str) -> View {
        let i = &self.inner;
        let mut core = i.lock();
        let fx = core.scheduler.artifact_rejected(build_id);
        i.apply(&mut core, fx);
        core.scheduler.view()
    }

    /// Auto build was turned off: a waiting automatic request is dropped.
    pub fn drop_pending_auto(&self) -> View {
        let i = &self.inner;
        let mut core = i.lock();
        let fx = core.scheduler.drop_pending_auto();
        i.apply(&mut core, fx);
        drop(core);
        i.wake.notify_one();
        self.status()
    }

    /// The Workspace closed: cancels the active Build, drops the queue, stops
    /// the timer; nothing is published or promoted afterwards.
    pub fn close(&self) {
        let i = &self.inner;
        let mut core = i.lock();
        let fx = core.scheduler.close();
        i.apply(&mut core, fx);
        drop(core);
        i.wake.notify_one();
    }

    /// No executor of this service is running.
    pub fn is_idle(&self) -> bool {
        self.inner.lock().cancels.is_empty()
    }

    /// Resolves once no executor is running: after `close` (or a cancel), the
    /// canceled Build's process tree has been stopped. Bound it with a timeout.
    pub async fn wait_idle(&self) {
        loop {
            let ended = self.inner.ended.notified();
            tokio::pin!(ended);
            ended.as_mut().enable();
            if self.inner.lock().cancels.is_empty() {
                return;
            }
            ended.await;
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn now(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn on_wake(self: &Arc<Self>) {
        let mut core = self.lock();
        let fx = core
            .scheduler
            .wake(self.now(), self.cfg.ids.as_ref(), &*self.cfg.replan);
        self.apply(&mut core, fx);
    }

    fn progress(self: &Arc<Self>, build_id: &str, phase: Phase) {
        let mut core = self.lock();
        let fx = core.scheduler.progress(build_id, phase);
        self.apply(&mut core, fx);
    }

    fn finished(self: &Arc<Self>, build_id: &str, outcome: Outcome) {
        let mut core = self.lock();
        core.cancels.remove(build_id);
        self.ended.notify_waiters();
        let fx = core.scheduler.finished(
            build_id,
            outcome,
            self.now(),
            self.cfg.ids.as_ref(),
            &*self.cfg.replan,
        );
        self.apply(&mut core, fx);
    }

    fn apply(self: &Arc<Self>, core: &mut Core, fx: Vec<Effect>) {
        for e in fx {
            match e {
                Effect::Start(job) => self.spawn(core, job),
                Effect::Cancel { build_id } => {
                    if let Some(c) = core.cancels.get(&build_id) {
                        c.cancel();
                    }
                }
                Effect::Record {
                    build_id,
                    status,
                    error_code,
                } => {
                    let finished_at = status.is_terminal().then(|| self.cfg.clock.now_utc());
                    if let Err(e) = self.cfg.repo.update(
                        &build_id,
                        status,
                        finished_at.as_deref(),
                        error_code.as_deref(),
                    ) {
                        eprintln!("build: could not record status: {e}");
                    }
                }
                Effect::Completed { build_id, outcome } => {
                    self.cfg.sink.completed(&build_id, &outcome);
                }
                Effect::Wake { .. } => self.wake.notify_one(),
                Effect::Changed => {
                    let sequence = core.sequence;
                    core.sequence = core.sequence.wrapping_add(1);
                    self.cfg.sink.state(sequence, &core.scheduler.view());
                }
            }
        }
    }

    fn spawn(self: &Arc<Self>, core: &mut Core, job: BuildJob) {
        let record = BuildRecord {
            id: job.build_id.clone(),
            project_id: job.plan.project_id.clone(),
            root_tex: job.plan.main_document.clone(),
            engine: job.plan.engine,
            trigger: job.trigger,
            status: Status::Preparing,
            started_at: self.cfg.clock.now_utc(),
        };
        if let Err(e) = self.cfg.repo.insert(&record) {
            eprintln!("build: could not record the build: {e}");
        }
        let cancel = Cancel::default();
        core.cancels.insert(job.build_id.clone(), cancel.clone());
        let id = job.build_id.clone();
        let weak = Arc::downgrade(self);
        let progress: BuildProgress = {
            let id = id.clone();
            Arc::new(move |phase| {
                if let Some(i) = weak.upgrade() {
                    i.progress(&id, phase);
                }
            })
        };
        let inner = self.clone();
        let executor = self.cfg.executor.clone();
        // Supervised: a panicking executor still ends its Build (as INTERNAL), so
        // the scheduler never stays stuck with an active Build.
        let run = self
            .cfg
            .runtime
            .spawn(async move { executor.execute(job, cancel, progress).await });
        self.cfg.runtime.spawn(async move {
            let outcome = match run.await {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("build: the executor stopped unexpectedly: {e}");
                    Outcome::failed("INTERNAL")
                }
            };
            inner.finished(&id, outcome);
        });
    }
}

/// Fires the scheduler at its next deadline; re-armed whenever it changes.
async fn timer(inner: Arc<Inner>) {
    loop {
        let notified = inner.wake.notified();
        let next = {
            let core = inner.lock();
            if core.scheduler.is_closed() {
                return;
            }
            core.scheduler.next_wake()
        };
        match next {
            Some(at) => {
                let deadline = inner.epoch + Duration::from_millis(at);
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => inner.on_wake(),
                    () = notified => {}
                }
            }
            None => notified.await,
        }
    }
}

/// An executor that never runs anything (tests, and platforms with no runner):
/// requests are refused before reaching it.
pub struct UnavailableExecutor;

impl BuildExecutor for UnavailableExecutor {
    fn available(&self) -> bool {
        false
    }

    fn execute(&self, _: BuildJob, _: Cancel, _: BuildProgress) -> BoxFuture<'_, Outcome> {
        Box::pin(async { Outcome::failed("TOOL_MISSING") })
    }
}

/// The app's executor: the `preparing` phase syncs the snapshot (M4-02) off
/// the async runtime, under the workspace operation lock; the lock is released
/// before the runner (latexmk, M4-03) compiles the frozen copy. Available
/// only when the runner is. The manifest of a Build that fails or is canceled
/// is discarded and `build.manifest_key` cleared.
///
/// Builds of one Project never overlap, even across Workspace instances: a
/// Build waits (cancellably) until the previous one of the same Project has
/// ended, i.e. its process tree is gone, before it touches the snapshot. One
/// Workspace runs one Build at a time anyway; this covers a reopen or Locate
/// while a canceled Build is still stopping (they share the cache). It is a
/// Build-to-Build wait, never the workspace operation lock: editing and saving
/// are not blocked by it.
pub struct SnapshotExecutor {
    snapshots: Arc<dyn Snapshotter>,
    runner: Arc<dyn BuildRunner>,
    repo: Arc<dyn BuildRepository>,
    building: Arc<Building>,
    /// Registers the Artifact candidate of a run that exited 0 (M4-05).
    candidates: Option<Arc<dyn CandidatePublisher>>,
}

/// The Projects with a Build in this executor.
#[derive(Default)]
struct Building {
    projects: Mutex<std::collections::HashSet<String>>,
    freed: Notify,
}

/// Ends the Project's turn when dropped.
struct Turn {
    building: Arc<Building>,
    project: String,
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.building
            .projects
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.project);
        self.building.freed.notify_waiters();
    }
}

impl Building {
    /// Waits for the Project's turn; `None` if canceled meanwhile.
    async fn turn(self: &Arc<Self>, project: &str, cancel: &Cancel) -> Option<Turn> {
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            if self
                .projects
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(project.to_owned())
            {
                return Some(Turn {
                    building: self.clone(),
                    project: project.to_owned(),
                });
            }
            if cancel.is_cancelled() {
                return None;
            }
            // Cancellation is a flag: look again now and then.
            tokio::select! {
                () = &mut freed => {}
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    }
}

impl SnapshotExecutor {
    pub fn new(
        snapshots: Arc<dyn Snapshotter>,
        runner: Arc<dyn BuildRunner>,
        repo: Arc<dyn BuildRepository>,
    ) -> Self {
        Self {
            snapshots,
            runner,
            repo,
            building: Arc::default(),
            candidates: None,
        }
    }

    /// A run that exits 0 publishes its Artifact candidate before the Build
    /// ends (M4-05): an invalid PDF fails it with `ARTIFACT_INVALID`.
    pub fn with_candidates(mut self, candidates: Arc<dyn CandidatePublisher>) -> Self {
        self.candidates = Some(candidates);
        self
    }
}

impl BuildExecutor for SnapshotExecutor {
    fn available(&self) -> bool {
        self.runner.available()
    }

    fn execute(
        &self,
        job: BuildJob,
        cancel: Cancel,
        progress: BuildProgress,
    ) -> BoxFuture<'_, Outcome> {
        Box::pin(async move {
            let Some(_turn) = self
                .building
                .turn(job.plan.project_id.as_str(), &cancel)
                .await
            else {
                return Outcome::Canceled;
            };
            let snapshots = self.snapshots.clone();
            let (j, c) = (job.clone(), cancel.clone());
            let prepared =
                match tokio::task::spawn_blocking(move || snapshots.prepare(&j, &c)).await {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("build: snapshot preparation stopped unexpectedly: {e}");
                        return Outcome::failed("INTERNAL");
                    }
                };
            let snapshot = match prepared {
                Ok(s) => s,
                Err(SnapshotError::Canceled) => return Outcome::Canceled,
                Err(e) => {
                    eprintln!("build: snapshot failed ({})", e.error_code());
                    return Outcome::failed(e.error_code());
                }
            };
            self.record_manifest(&job.build_id, Some(&snapshot.manifest_key));
            let (project, build_id) = (job.plan.project_id.clone(), job.build_id.clone());
            let publish = self
                .candidates
                .clone()
                .map(|c| (c, job.clone(), snapshot.clone()));
            let mut outcome = if cancel.is_cancelled() {
                Outcome::Canceled
            } else {
                self.runner
                    .run(job, snapshot, cancel.clone(), progress)
                    .await
            };
            // Exit 0 (`validating`): the PDF becomes an Artifact candidate, or
            // the Build fails with ARTIFACT_INVALID; a cancel that arrived
            // meanwhile discards it, so it is never promoted (M4-05).
            if let Some((c, job, snapshot)) = publish.filter(|_| outcome == Outcome::Succeeded) {
                let c2 = c.clone();
                if !cancel.is_cancelled() {
                    let published =
                        tokio::task::spawn_blocking(move || c2.publish(&job, &snapshot)).await;
                    outcome = match published {
                        Ok(Ok(())) => Outcome::Succeeded,
                        Ok(Err(e)) => {
                            eprintln!("build {build_id}: no Artifact candidate ({e:?})");
                            Outcome::failed(e.error_code())
                        }
                        Err(e) => {
                            eprintln!("build {build_id}: publishing stopped unexpectedly: {e}");
                            Outcome::failed("INTERNAL")
                        }
                    };
                }
                if cancel.is_cancelled() {
                    let (p, b) = (project.clone(), build_id.clone());
                    let _ = tokio::task::spawn_blocking(move || c.discard(&p, &b)).await;
                    outcome = Outcome::Canceled;
                }
            }
            // Only a Build that may become an Artifact keeps its manifest. A
            // canceled one (the scheduler also records a cancel requested
            // after the runner succeeded as canceled) or a failed one drops
            // it, and `build.manifest_key` is cleared so it never points at a
            // missing file. Once a candidate is published its manifest is part
            // of the Artifact: a cancel that arrives later never removes it
            // (the candidate goes whole, or the Artifact keeps it, M4-05).
            if outcome != Outcome::Succeeded || (cancel.is_cancelled() && self.candidates.is_none())
            {
                let snapshots = self.snapshots.clone();
                let (p, b) = (project, build_id.clone());
                let _ = tokio::task::spawn_blocking(move || snapshots.discard(&p, &b)).await;
                self.record_manifest(&build_id, None);
            }
            outcome
        })
    }
}

impl SnapshotExecutor {
    fn record_manifest(&self, build_id: &str, key: Option<&str>) {
        if let Err(e) = self.repo.set_manifest_key(build_id, key) {
            eprintln!("build: could not record the manifest: {e}");
        }
    }
}

#[cfg(test)]
mod tests;
