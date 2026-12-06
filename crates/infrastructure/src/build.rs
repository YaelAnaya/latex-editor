//! The per-Workspace Build service (ADR-05, TRD §5): drives the sans-IO
//! `application::build::Scheduler` on tokio. It arms the debounce timer, runs
//! Builds through the `BuildExecutor` port, persists durable statuses and
//! publishes every state change with a monotonic sequence. No lock is held
//! while a Build runs: the scheduler's mutex only guards its bookkeeping.

use application::build::{Closed, Disposition, Effect, Scheduler, View};
use application::ports::{
    BoxFuture, BuildExecutor, BuildJob, BuildPlan, BuildProgress, BuildRecord, BuildRepository,
    Cancel, Clock, IdGenerator,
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
                    Outcome::Failed {
                        error_code: "INTERNAL".into(),
                    }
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

/// The executor until the snapshot (M4-02) and latexmk runner (M4-03) exist:
/// requests are refused before reaching it, and it never spawns anything.
pub struct UnavailableExecutor;

impl BuildExecutor for UnavailableExecutor {
    fn available(&self) -> bool {
        false
    }

    fn execute(&self, _: BuildJob, _: Cancel, _: BuildProgress) -> BoxFuture<'_, Outcome> {
        Box::pin(async {
            Outcome::Failed {
                error_code: "TOOL_MISSING".into(),
            }
        })
    }
}

#[cfg(test)]
mod tests;
