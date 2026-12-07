//! The service with a fake executor on virtual time (`start_paused`): sleeps
//! advance the clock instantly once every task is idle.

use super::*;
use crate::clock::FixedClock;
use application::build::ViewState;
use application::error::AppErrorKind;
use domain::ids::ProjectId;
use domain::magic::Engine;
use domain::trust::ShellEscape;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

#[derive(Default)]
struct Ids(AtomicU32);
impl IdGenerator for Ids {
    fn new_id(&self) -> String {
        format!("b{}", self.0.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

/// Runs for `run_ms` of virtual time, reporting running then validating, and
/// stops early when canceled (unless `ignore_cancel`).
struct FakeExecutor {
    run_ms: u64,
    ignore_cancel: bool,
    /// The next call panics (once).
    panic_next: std::sync::atomic::AtomicBool,
    calls: Mutex<Vec<String>>,
    running: AtomicUsize,
    max_running: AtomicUsize,
}

impl FakeExecutor {
    fn new(run_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            run_ms,
            ignore_cancel: false,
            panic_next: std::sync::atomic::AtomicBool::new(false),
            calls: Mutex::default(),
            running: AtomicUsize::new(0),
            max_running: AtomicUsize::new(0),
        })
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl BuildExecutor for FakeExecutor {
    fn available(&self) -> bool {
        true
    }
    fn execute(
        &self,
        job: BuildJob,
        cancel: Cancel,
        progress: BuildProgress,
    ) -> BoxFuture<'_, Outcome> {
        Box::pin(async move {
            self.calls
                .lock()
                .unwrap()
                .push(job.plan.main_document.clone());
            assert!(
                !self.panic_next.swap(false, Ordering::SeqCst),
                "executor panic (test)"
            );
            let n = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_running.fetch_max(n, Ordering::SeqCst);
            progress(Phase::Running);
            let mut left = self.run_ms;
            let outcome = loop {
                if cancel.is_cancelled() && !self.ignore_cancel {
                    break Outcome::Canceled;
                }
                if left == 0 {
                    progress(Phase::Validating);
                    break Outcome::Succeeded;
                }
                let step = left.min(10);
                tokio::time::sleep(Duration::from_millis(step)).await;
                left -= step;
            };
            self.running.fetch_sub(1, Ordering::SeqCst);
            outcome
        })
    }
}

#[derive(Default)]
struct Repo {
    inserted: Mutex<Vec<BuildRecord>>,
    history: Mutex<HashMap<String, Vec<Status>>>,
    manifests: Mutex<HashMap<String, String>>,
}
impl Repo {
    fn statuses(&self, id: &str) -> Vec<Status> {
        self.history
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_default()
    }
}
impl BuildRepository for Repo {
    fn insert(&self, r: &BuildRecord) -> Result<(), AppErrorKind> {
        self.inserted.lock().unwrap().push(r.clone());
        self.history
            .lock()
            .unwrap()
            .insert(r.id.clone(), vec![r.status]);
        Ok(())
    }
    fn update(
        &self,
        id: &str,
        status: Status,
        finished_at: Option<&str>,
        _: Option<&str>,
    ) -> Result<(), AppErrorKind> {
        assert_eq!(status.is_terminal(), finished_at.is_some());
        self.history
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .push(status);
        Ok(())
    }
    fn set_manifest_key(&self, id: &str, key: Option<&str>) -> Result<(), AppErrorKind> {
        let mut m = self.manifests.lock().unwrap();
        match key {
            Some(k) => m.insert(id.into(), k.into()),
            None => m.remove(id),
        };
        Ok(())
    }
}

#[derive(Default)]
struct Sink {
    states: Mutex<Vec<(u32, View)>>,
    completed: Mutex<Vec<String>>,
}
impl BuildSink for Sink {
    fn state(&self, sequence: u32, view: &View) {
        self.states.lock().unwrap().push((sequence, view.clone()));
    }
    fn completed(&self, build_id: &str, _: &Outcome) {
        self.completed.lock().unwrap().push(build_id.into());
    }
}

/// What the fake gate does when a queued request starts.
#[derive(Clone, Copy, PartialEq)]
enum Gate {
    Keep,
    Xelatex,
    Refuse,
}

struct Harness {
    gate: Arc<Mutex<Gate>>,
    service: BuildService,
    executor: Arc<FakeExecutor>,
    repo: Arc<Repo>,
    sink: Arc<Sink>,
}

fn harness(executor: Arc<FakeExecutor>, debounce_ms: u32) -> Harness {
    let repo = Arc::new(Repo::default());
    let sink = Arc::new(Sink::default());
    let gate = Arc::new(Mutex::new(Gate::Keep));
    let g = gate.clone();
    let service = BuildService::start(BuildServiceConfig {
        executor: executor.clone(),
        replan: Arc::new(move |_, p: &BuildPlan| match *g.lock().unwrap() {
            Gate::Keep => Some(p.clone()),
            Gate::Xelatex => Some(BuildPlan {
                engine: Engine::Xelatex,
                ..p.clone()
            }),
            Gate::Refuse => None,
        }),
        repo: repo.clone(),
        clock: Arc::new(FixedClock("2026-12-06T10:00:00Z".into())),
        ids: Arc::new(Ids::default()),
        sink: sink.clone(),
        debounce_ms,
        runtime: tokio::runtime::Handle::current(),
    });
    Harness {
        gate,
        service,
        executor,
        repo,
        sink,
    }
}

fn plan(main: &str) -> BuildPlan {
    BuildPlan {
        project_id: ProjectId::parse("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d").unwrap(),
        project_root: "/p".into(),
        main_document: main.into(),
        active_path: None,
        engine: Engine::Pdflatex,
        shell_escape: ShellEscape::Off,
        timeout: Duration::from_secs(120),
        clean: false,
        toolchain: Default::default(),
    }
}

async fn sleep_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

#[tokio::test(start_paused = true)]
async fn rapid_requests_run_one_at_a_time_and_coalesce_to_the_latest() {
    let h = harness(FakeExecutor::new(500), 800);
    let mut dispositions = Vec::new();
    for i in 1..=6 {
        let (d, _) = h
            .service
            .request(Trigger::Manual, plan(&format!("v{i}.tex")))
            .unwrap();
        dispositions.push(d);
        sleep_ms(5).await;
    }
    assert_eq!(dispositions[0], Disposition::Accepted);
    assert!(dispositions[1..].iter().all(|d| *d == Disposition::Queued));
    let v = h.service.status();
    assert_eq!(
        (v.state, v.pending),
        (ViewState::Running, Some(Trigger::Manual))
    );
    sleep_ms(2_000).await;
    assert_eq!(
        h.executor.calls(),
        ["v1.tex", "v6.tex"],
        "one pending: the latest"
    );
    assert_eq!(h.executor.max_running.load(Ordering::SeqCst), 1);
    for id in ["b1", "b2"] {
        // `succeeded` is written by the viewer's ack, with the Last Good Artifact (M4-05).
        assert_eq!(
            h.repo.statuses(id),
            [Status::Preparing, Status::Running, Status::Validating]
        );
    }
    assert_eq!(*h.sink.completed.lock().unwrap(), ["b1", "b2"]);
    let states = h.sink.states.lock().unwrap();
    let seqs: Vec<u32> = states.iter().map(|(s, _)| *s).collect();
    assert_eq!(
        seqs,
        (0..seqs.len() as u32).collect::<Vec<_>>(),
        "monotonic, no gaps"
    );
    assert_eq!(states.last().unwrap().1.state, ViewState::Idle);
}

#[tokio::test(start_paused = true)]
async fn debounce_honors_300_800_and_3000_ms() {
    for debounce in [300u64, 800, 3000] {
        let h = harness(FakeExecutor::new(100), debounce as u32);
        let (d, v) = h.service.request(Trigger::Auto, plan("a.tex")).unwrap();
        assert_eq!((d, v.state), (Disposition::Queued, ViewState::Queued));
        sleep_ms(debounce - 1).await;
        assert!(
            h.repo.inserted.lock().unwrap().is_empty(),
            "{debounce}: not yet"
        );
        // A new save restarts the debounce.
        h.service.request(Trigger::Auto, plan("b.tex")).unwrap();
        sleep_ms(debounce - 1).await;
        assert!(
            h.repo.inserted.lock().unwrap().is_empty(),
            "{debounce}: restarted"
        );
        sleep_ms(2).await;
        let inserted = h.repo.inserted.lock().unwrap().clone();
        assert_eq!(inserted.len(), 1, "{debounce}: started once");
        assert_eq!(
            (inserted[0].root_tex.as_str(), inserted[0].trigger),
            ("b.tex", Trigger::Auto)
        );
        h.service.close();
    }
}

#[tokio::test(start_paused = true)]
async fn a_debounce_change_applies_to_later_requests() {
    let h = harness(FakeExecutor::new(100), 3000);
    h.service.set_debounce(300);
    h.service.request(Trigger::Auto, plan("a.tex")).unwrap();
    sleep_ms(301).await;
    assert_eq!(h.repo.inserted.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn manual_during_a_run_queues_and_cancel_clears_the_queue() {
    let h = harness(FakeExecutor::new(1_000), 800);
    h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    sleep_ms(10).await;
    let (d, v) = h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    assert_eq!((d, v.pending), (Disposition::Queued, Some(Trigger::Manual)));
    let v = h.service.cancel(None);
    assert_eq!((v.state, v.pending), (ViewState::Canceling, None));
    sleep_ms(3_000).await;
    assert_eq!(
        h.executor.calls(),
        ["a.tex"],
        "the queued request was discarded"
    );
    assert_eq!(
        h.repo.statuses("b1"),
        [Status::Preparing, Status::Running, Status::Canceled]
    );
    assert!(
        h.sink.completed.lock().unwrap().is_empty(),
        "a canceled Build is never promoted"
    );
    assert_eq!(h.service.status().state, ViewState::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_result_after_the_workspace_closes_is_dropped() {
    let executor = Arc::new(FakeExecutor {
        ignore_cancel: true,
        ..Arc::into_inner(FakeExecutor::new(500)).unwrap()
    });
    let h = harness(executor, 800);
    h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    sleep_ms(50).await;
    h.service.request(Trigger::Auto, plan("a.tex")).unwrap();
    let published = h.sink.states.lock().unwrap().len();
    h.service.close();
    assert!(h.service.request(Trigger::Manual, plan("a.tex")).is_err());
    sleep_ms(5_000).await;
    // The executor ignored the cancel and "succeeded": recorded as canceled, nothing published.
    assert_eq!(h.repo.statuses("b1").last(), Some(&Status::Canceled));
    assert_eq!(h.sink.states.lock().unwrap().len(), published);
    assert!(h.sink.completed.lock().unwrap().is_empty());
    assert_eq!(
        h.executor.calls(),
        ["a.tex"],
        "the pending request never ran"
    );
}

#[tokio::test(start_paused = true)]
async fn wait_idle_returns_once_the_canceled_build_has_stopped() {
    let h = harness(FakeExecutor::new(10_000), 800);
    // Nothing runs: at once.
    h.service.wait_idle().await;
    h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    sleep_ms(50).await;
    assert_eq!(h.executor.running.load(Ordering::SeqCst), 1);
    h.service.close();
    h.service.wait_idle().await;
    assert_eq!(
        h.executor.running.load(Ordering::SeqCst),
        0,
        "the executor ended before wait_idle returned"
    );
    assert_eq!(h.repo.statuses("b1").last(), Some(&Status::Canceled));
}

#[tokio::test]
async fn the_unavailable_executor_spawns_nothing() {
    let e = UnavailableExecutor;
    assert!(!e.available());
    let out = e
        .execute(
            BuildJob {
                build_id: "b".into(),
                trigger: Trigger::Manual,
                plan: plan("a.tex"),
            },
            Cancel::default(),
            Arc::new(|_| {}),
        )
        .await;
    assert!(matches!(out, Outcome::Failed { .. }));
}

#[tokio::test(start_paused = true)]
async fn a_panicking_executor_fails_the_build_and_the_next_request_starts() {
    let h = harness(FakeExecutor::new(100), 800);
    h.executor.panic_next.store(true, Ordering::SeqCst);
    h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    sleep_ms(50).await;
    let v = h.service.status();
    assert_eq!(v.state, ViewState::Idle, "not stuck with an active Build");
    let last = v.last.unwrap();
    assert_eq!(
        (last.status, last.error_code.as_deref()),
        (Status::Failed, Some("INTERNAL"))
    );
    assert_eq!(h.repo.statuses("b1"), [Status::Preparing, Status::Failed]);
    let (d, _) = h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    assert_eq!(d, Disposition::Accepted);
    sleep_ms(500).await;
    assert_eq!(h.service.status().last.unwrap().status, Status::Succeeded);
    assert_eq!(h.repo.statuses("b2").last(), Some(&Status::Validating));
}

#[tokio::test(start_paused = true)]
async fn a_queued_request_runs_with_a_fresh_plan_or_is_dropped() {
    let h = harness(FakeExecutor::new(300), 800);
    h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    *h.gate.lock().unwrap() = Gate::Xelatex; // the engine changed while it waited
    sleep_ms(1_000).await;
    let inserted = h.repo.inserted.lock().unwrap().clone();
    assert_eq!(
        inserted.iter().map(|r| r.engine).collect::<Vec<_>>(),
        [Engine::Pdflatex, Engine::Xelatex]
    );
    // Now the gate refuses (Trust revoked, tool gone…): dropped and published.
    h.service.request(Trigger::Manual, plan("a.tex")).unwrap();
    h.service.request(Trigger::Auto, plan("a.tex")).unwrap();
    *h.gate.lock().unwrap() = Gate::Refuse;
    sleep_ms(3_000).await;
    assert_eq!(h.repo.inserted.lock().unwrap().len(), 3);
    let states = h.sink.states.lock().unwrap();
    let last = &states.last().unwrap().1;
    assert_eq!((last.state, last.pending), (ViewState::Idle, None));
}

#[tokio::test(start_paused = true)]
async fn turning_auto_build_off_drops_the_pending_automatic_request() {
    let h = harness(FakeExecutor::new(100), 800);
    h.service.request(Trigger::Auto, plan("a.tex")).unwrap();
    let v = h.service.drop_pending_auto();
    assert_eq!((v.state, v.pending), (ViewState::Idle, None));
    sleep_ms(2_000).await;
    assert!(h.repo.inserted.lock().unwrap().is_empty());
    assert_eq!(
        h.sink.states.lock().unwrap().last().unwrap().1.pending,
        None
    );
}

// ---- The preparing phase end to end: snapshot store + a fake runner (M4-02) ----

use crate::snapshot::{OperationLocks, SnapshotStore};
use application::ports::PreparedSnapshot;

/// Stands in for latexmk (M4-03): records what it was given, whether the
/// operation lock was held and how full the output directory was, then
/// writes an auxiliary file.
struct FakeRunner {
    locks: Arc<OperationLocks>,
    seen: Mutex<Vec<(PreparedSnapshot, bool, usize)>>,
    /// The next run fails (as latexmk exiting nonzero would).
    fail_next: std::sync::atomic::AtomicBool,
}

impl BuildRunner for FakeRunner {
    fn available(&self) -> bool {
        true
    }
    fn run(
        &self,
        job: BuildJob,
        snapshot: PreparedSnapshot,
        _cancel: Cancel,
        progress: BuildProgress,
    ) -> BoxFuture<'_, Outcome> {
        Box::pin(async move {
            let held = self.locks.is_held(job.plan.project_id.as_str());
            let aux = std::fs::read_dir(&snapshot.out_dir).unwrap().count();
            progress(Phase::Running);
            std::fs::write(snapshot.out_dir.join("main.aux"), "aux").unwrap();
            progress(Phase::Validating);
            self.seen.lock().unwrap().push((snapshot, held, aux));
            if self.fail_next.swap(false, Ordering::SeqCst) {
                return Outcome::failed("TOOL_FAILED");
            }
            Outcome::Succeeded
        })
    }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preparing_phase_syncs_the_snapshot_before_the_runner_compiles() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Tésis");
    std::fs::create_dir_all(root.join("cap")).unwrap();
    std::fs::write(root.join("main.tex"), "\\documentclass{article}").unwrap();
    std::fs::write(root.join("cap/uno.tex"), "uno").unwrap();
    let locks = Arc::new(OperationLocks::default());
    let store = Arc::new(SnapshotStore::new(tmp.path().join("cache"), locks.clone()));
    let runner = Arc::new(FakeRunner {
        locks,
        seen: Mutex::default(),
        fail_next: std::sync::atomic::AtomicBool::new(false),
    });
    let repo = Arc::new(Repo::default());
    let sink = Arc::new(Sink::default());
    let executor = Arc::new(SnapshotExecutor::new(store, runner.clone(), repo.clone()));
    assert!(executor.available(), "available when the runner is");
    let service = BuildService::start(BuildServiceConfig {
        executor,
        replan: Arc::new(|_, p: &BuildPlan| Some(p.clone())),
        repo: repo.clone(),
        clock: Arc::new(FixedClock("2026-12-06T10:00:00Z".into())),
        ids: Arc::new(Ids::default()),
        sink: sink.clone(),
        debounce_ms: 300,
        runtime: tokio::runtime::Handle::current(),
    });
    let plan_at = |main: &str, clean: bool| BuildPlan {
        project_root: root.clone(),
        clean,
        ..plan(main)
    };
    let done = |n: usize| sink.completed.lock().unwrap().len() >= n;

    service
        .request(Trigger::Manual, plan_at("main.tex", false))
        .unwrap();
    until("the first Build", || done(1)).await;
    assert_eq!(
        sink.states.lock().unwrap()[0].1.state,
        ViewState::Preparing,
        "the snapshot runs in the preparing phase"
    );
    assert_eq!(
        repo.statuses("b1"),
        [Status::Preparing, Status::Running, Status::Validating],
        "`succeeded` waits for the viewer's ack (M4-05)"
    );
    assert_eq!(
        repo.manifests.lock().unwrap().get("b1").map(String::as_str),
        Some("artifacts/b1/manifest.json")
    );
    {
        let seen = runner.seen.lock().unwrap();
        let (snap, held, aux) = &seen[0];
        assert!(!held, "the operation lock is released before compiling");
        assert_eq!(*aux, 0);
        assert_eq!(snap.root_rel, "main.tex");
        assert!(snap.cwd.join("cap/uno.tex").is_file());
        assert_eq!(snap.manifest.entries.len(), 2);
        assert_eq!(snap.stats.copied, 2);
    }

    // Warm: the auxiliaries of the last Build are there.
    service
        .request(Trigger::Manual, plan_at("main.tex", false))
        .unwrap();
    until("the second Build", || done(2)).await;
    // Clean and rebuild: the output directory is empty when the runner starts.
    service
        .request(Trigger::Manual, plan_at("main.tex", true))
        .unwrap();
    until("the clean Build", || done(3)).await;
    {
        let seen = runner.seen.lock().unwrap();
        assert_eq!(
            seen.iter()
                .map(|(s, _, aux)| (s.stats.copied, s.stats.cleaned, *aux))
                .collect::<Vec<_>>(),
            [(2, false, 0), (0, false, 1), (0, true, 0)]
        );
    }

    // A snapshot failure ends the Build in preparing; the runner never starts.
    service
        .request(Trigger::Manual, plan_at("gone.tex", false))
        .unwrap();
    until("the failed Build", || {
        sink.states.lock().unwrap().last().is_some_and(|(_, v)| {
            v.state == ViewState::Idle && v.last.as_ref().is_some_and(|l| l.build_id == "b4")
        })
    })
    .await;
    assert_eq!(repo.statuses("b4"), [Status::Preparing, Status::Failed]);
    let last = sink
        .states
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .1
        .last
        .clone()
        .unwrap();
    assert_eq!(last.error_code.as_deref(), Some("NOT_FOUND"));
    assert_eq!(runner.seen.lock().unwrap().len(), 3);
    assert!(!repo.manifests.lock().unwrap().contains_key("b4"));

    // A Build that fails after preparing drops its manifest-only directory and
    // clears `build.manifest_key`; a succeeded one keeps both.
    runner.fail_next.store(true, Ordering::SeqCst);
    service
        .request(Trigger::Manual, plan_at("main.tex", false))
        .unwrap();
    until("the failing Build", || {
        repo.statuses("b5").last() == Some(&Status::Failed)
    })
    .await;
    let artifacts = tmp
        .path()
        .join("cache/projects")
        .join(plan("x").project_id.as_str())
        .join("artifacts");
    until("the discarded manifest", || !artifacts.join("b5").exists()).await;
    assert!(!repo.manifests.lock().unwrap().contains_key("b5"));
    assert!(artifacts.join("b1/manifest.json").is_file());
    assert!(repo.manifests.lock().unwrap().contains_key("b1"));
    service.close();
}

/// Runs for a while, counting how many runs overlap.
struct SlowRunner {
    running: AtomicUsize,
    max_running: AtomicUsize,
    runs: AtomicUsize,
}

impl BuildRunner for SlowRunner {
    fn available(&self) -> bool {
        true
    }
    fn run(
        &self,
        _job: BuildJob,
        _snapshot: PreparedSnapshot,
        cancel: Cancel,
        _progress: BuildProgress,
    ) -> BoxFuture<'_, Outcome> {
        Box::pin(async move {
            let n = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_running.fetch_max(n, Ordering::SeqCst);
            self.runs.fetch_add(1, Ordering::SeqCst);
            for _ in 0..30 {
                if cancel.is_cancelled() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
            Outcome::Succeeded
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn builds_of_one_project_never_overlap_even_across_services() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("p");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("main.tex"), "\\documentclass{article}").unwrap();
    let store = Arc::new(SnapshotStore::new(tmp.path().join("cache"), Arc::default()));
    let runner = Arc::new(SlowRunner {
        running: AtomicUsize::new(0),
        max_running: AtomicUsize::new(0),
        runs: AtomicUsize::new(0),
    });
    let executor = SnapshotExecutor::new(store, runner.clone(), Arc::new(Repo::default()));
    let job = |id: &str| BuildJob {
        build_id: id.into(),
        trigger: Trigger::Manual,
        plan: BuildPlan {
            project_root: root.clone(),
            ..plan("main.tex")
        },
    };
    // A dying Build of the old Workspace and the new Workspace's first one (Locate).
    let (a, b) = tokio::join!(
        executor.execute(job("old"), Cancel::default(), Arc::new(|_| {})),
        executor.execute(job("new"), Cancel::default(), Arc::new(|_| {})),
    );
    assert_eq!((a, b), (Outcome::Succeeded, Outcome::Succeeded));
    assert_eq!(
        runner.max_running.load(Ordering::SeqCst),
        1,
        "one at a time"
    );
    // Canceled while waiting for its turn: never prepares or runs.
    let waiting = Cancel::default();
    let c = waiting.clone();
    let (first, second) = tokio::join!(
        executor.execute(job("b1"), Cancel::default(), Arc::new(|_| {})),
        async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            c.cancel();
            executor
                .execute(job("b2"), c.clone(), Arc::new(|_| {}))
                .await
        },
    );
    assert_eq!((first, second), (Outcome::Succeeded, Outcome::Canceled));
    assert_eq!(runner.runs.load(Ordering::SeqCst), 3);
}
