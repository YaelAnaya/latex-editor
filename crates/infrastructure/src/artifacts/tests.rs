//! The candidate → Last Good Artifact lifecycle end to end (M4-05): the real
//! scheduler, snapshot store, SQLite and Artifact files, with a fake runner
//! that writes what latexmk would leave in the output directory.

use super::*;
use crate::build::{BuildService, BuildServiceConfig, BuildSink, SnapshotExecutor};
use crate::cache::SweepPolicy;
use crate::clock::FixedClock;
use crate::db::Database;
use crate::db::artifacts::SqliteArtifacts;
use crate::db::builds::{self, SqliteBuilds};
use crate::db::projects::{SqliteProjects, tests_support};
use crate::folders::UuidV4;
use crate::snapshot::{OperationLocks, SnapshotStore};
use application::build::{View, ViewState};
use application::ports::{
    BoxFuture, BuildPlan, BuildProgress, BuildRunner, Cancel, ProjectRepository, Snapshotter,
    ToolVersions,
};
use domain::build::{Outcome, Phase, Trigger};
use domain::magic::Engine;
use domain::trust::ShellEscape;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

const NOW: &str = "2026-12-06T10:00:00Z";

/// A small well-formed PDF; `tag` makes each Build's bytes different.
fn pdf(tag: &str) -> Vec<u8> {
    let mut out = format!("%PDF-1.5\n% {tag}\n").into_bytes();
    let mut offsets = Vec::new();
    for obj in [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
    ] {
        offsets.push(out.len());
        out.extend_from_slice(obj.as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// What the fake latexmk does on its next run.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Run {
    /// Exit 0 with a PDF and a SyncTeX file.
    Pdf,
    /// Exit 0 with a PDF and no SyncTeX file.
    NoSyncTex,
    /// Exit 0 with a file that starts like a PDF but is truncated.
    Corrupt,
    /// Errors in the document.
    Fail,
    /// Runs until canceled.
    UntilCanceled,
    /// Exit 0 with a new PDF; the SyncTeX file of an earlier run is left as it
    /// was (long ago), not rewritten.
    KeepOldSyncTex,
    /// XeLaTeX where only xdvipdfmx reran: a new PDF from the `.xdv` and SyncTeX
    /// file the earlier run wrote (both long ago).
    XdvReused,
    /// XeLaTeX that rewrote the `.xdv` but left an old SyncTeX file.
    XdvNewSyncTexOld,
}

/// Sets a file's mtime to a fixed time long ago (the same every call).
fn age(p: &Path) {
    let t = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    std::fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

#[derive(Default)]
struct FakeLatexmk {
    next: Mutex<VecDeque<Run>>,
    runs: AtomicUsize,
}

impl BuildRunner for FakeLatexmk {
    fn available(&self) -> bool {
        true
    }
    fn run(
        &self,
        job: BuildJob,
        snapshot: PreparedSnapshot,
        cancel: Cancel,
        progress: BuildProgress,
    ) -> BoxFuture<'_, Outcome> {
        Box::pin(async move {
            self.runs.fetch_add(1, Ordering::SeqCst);
            progress(Phase::Running);
            let mode = self.next.lock().unwrap().pop_front().unwrap_or(Run::Pdf);
            let stem = snapshot.root_rel.trim_end_matches(".tex").to_owned();
            std::fs::create_dir_all(&snapshot.out_dir).unwrap();
            let pdf_path = snapshot.out_dir.join(format!("{stem}.pdf"));
            let sync_path = snapshot.out_dir.join(format!("{stem}.synctex.gz"));
            let xdv_path = snapshot.out_dir.join(format!("{stem}.xdv"));
            let _ = std::fs::remove_file(&pdf_path);
            match mode {
                Run::KeepOldSyncTex | Run::XdvReused | Run::XdvNewSyncTexOld => {
                    if !sync_path.exists() {
                        std::fs::write(&sync_path, "synctex of an earlier run").unwrap();
                    }
                    age(&sync_path);
                    if mode == Run::XdvReused {
                        std::fs::write(&xdv_path, "xdv of an earlier run").unwrap();
                        age(&xdv_path);
                    }
                    if mode == Run::XdvNewSyncTexOld {
                        std::fs::write(&xdv_path, format!("xdv of {}", job.build_id)).unwrap();
                    }
                    std::fs::write(&pdf_path, pdf(&job.build_id)).unwrap();
                    progress(Phase::Validating);
                    Outcome::Succeeded
                }
                Run::Pdf | Run::NoSyncTex => {
                    std::fs::write(&pdf_path, pdf(&job.build_id)).unwrap();
                    if mode == Run::Pdf {
                        std::fs::write(&sync_path, format!("synctex of {}", job.build_id)).unwrap();
                    } else {
                        let _ = std::fs::remove_file(&sync_path);
                    }
                    progress(Phase::Validating);
                    Outcome::Succeeded
                }
                Run::Corrupt => {
                    let full = pdf(&job.build_id);
                    std::fs::write(&pdf_path, &full[..full.len() / 2]).unwrap();
                    progress(Phase::Validating);
                    Outcome::Succeeded
                }
                Run::Fail => Outcome::failed("TOOL_FAILED"),
                Run::UntilCanceled => loop {
                    if cancel.is_cancelled() {
                        break Outcome::Canceled;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                },
            }
        })
    }
}

#[derive(Default)]
struct BuildIds(AtomicU32);
impl IdGenerator for BuildIds {
    fn new_id(&self) -> String {
        format!("b{}", self.0.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

struct NoSink;
impl BuildSink for NoSink {
    fn state(&self, _: u32, _: &View) {}
}

struct H {
    tmp: tempfile::TempDir,
    db: Arc<Database>,
    project: ProjectId,
    service: BuildService,
    runner: Arc<FakeLatexmk>,
    artifacts: Arc<Artifacts>,
    store: Arc<SnapshotStore>,
    next: AtomicU32,
    engine: Mutex<Engine>,
}

impl H {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        std::fs::create_dir_all(root.join("chapters")).unwrap();
        for (p, t) in [
            (
                "main.tex",
                "\\documentclass{article}\\begin{document}\\input{chapters/a}\\end{document}\n",
            ),
            (
                "other.tex",
                "\\documentclass{article}\\begin{document}Other\\end{document}\n",
            ),
            ("chapters/a.tex", "Hola.\n"),
        ] {
            std::fs::write(root.join(p), t).unwrap();
        }
        let db = Arc::new(Database::open(&tmp.path().join("workspace.sqlite3")).unwrap());
        let mut p = tests_support::project();
        p.root_path = root.to_string_lossy().into_owned();
        SqliteProjects::new(db.clone()).upsert(&p).unwrap();
        let cache = tmp.path().join("cache");
        let store = Arc::new(SnapshotStore::new(
            cache.clone(),
            Arc::new(OperationLocks::default()),
        ));
        let clock: Arc<dyn Clock> = Arc::new(FixedClock(NOW.into()));
        let artifacts = Arc::new(
            Artifacts::new(
                cache,
                Arc::new(SqliteArtifacts::new(db.clone())),
                store.clone(),
                clock.clone(),
                Arc::new(UuidV4),
            )
            .with_locks(store.locks().clone()),
        );
        let runner = Arc::new(FakeLatexmk::default());
        let builds: Arc<dyn application::ports::BuildRepository> =
            Arc::new(SqliteBuilds::new(db.clone()));
        let executor = SnapshotExecutor::new(store.clone(), runner.clone(), builds.clone())
            .with_candidates(artifacts.clone());
        let service = BuildService::start(BuildServiceConfig {
            executor: Arc::new(executor),
            replan: Arc::new(|_, p: &BuildPlan| Some(p.clone())),
            repo: builds,
            clock,
            ids: Arc::new(BuildIds::default()),
            sink: Arc::new(NoSink),
            debounce_ms: 300,
            runtime: tokio::runtime::Handle::current(),
        });
        Self {
            project: p.id,
            tmp,
            db,
            service,
            runner,
            artifacts,
            store,
            next: AtomicU32::new(0),
            engine: Mutex::new(Engine::Pdflatex),
        }
    }

    fn root(&self) -> PathBuf {
        self.tmp.path().join("project")
    }

    fn artifact_dir(&self, build: &str) -> PathBuf {
        self.tmp
            .path()
            .join("cache/projects")
            .join(self.project.as_str())
            .join("artifacts")
            .join(build)
    }

    fn plan(&self, main: &str) -> BuildPlan {
        BuildPlan {
            project_id: self.project.clone(),
            project_root: self.root(),
            main_document: main.into(),
            active_path: None,
            engine: *self.engine.lock().unwrap(),
            shell_escape: ShellEscape::Off,
            timeout: Duration::from_secs(60),
            clean: false,
            toolchain: application::ports::BuildToolchain {
                texbin: "/nonexistent".into(),
                versions: ToolVersions::default(),
            },
        }
    }

    async fn until(&self, what: &str, f: impl Fn() -> bool) {
        for _ in 0..1000 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("timed out waiting for {what}");
    }

    /// Requests a manual Build of `main` running `run`; waits for it to end.
    async fn build(&self, main: &str, run: Run) -> String {
        let id = format!("b{}", self.next.fetch_add(1, Ordering::SeqCst) + 1);
        self.runner.next.lock().unwrap().push_back(run);
        self.service
            .request(Trigger::Manual, self.plan(main))
            .unwrap();
        if run == Run::UntilCanceled {
            self.until("running", || {
                self.service.status().state == ViewState::Running
            })
            .await;
            self.service.cancel(None);
        }
        self.until("the Build to end", || {
            let v = self.service.status();
            v.state == ViewState::Idle && v.last.is_some_and(|l| l.build_id == id)
        })
        .await;
        id
    }

    fn status(&self, build: &str) -> (String, Option<String>) {
        self.db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT status, error_code FROM build WHERE id = ?1",
                    [build],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap())
            })
            .unwrap()
    }

    fn candidate(&self, main: &str) -> Option<ArtifactRecord> {
        self.artifacts
            .repo()
            .candidate(&self.project, main)
            .unwrap()
    }

    fn last_good(&self, main: &str) -> Option<ArtifactRecord> {
        self.artifacts
            .repo()
            .last_good(&self.project, main)
            .unwrap()
    }

    /// Builds `main` and acks the candidate as valid.
    async fn good(&self, main: &str) -> ArtifactRecord {
        let b = self.build(main, Run::Pdf).await;
        let c = self.candidate(main).expect("a candidate");
        assert_eq!(c.build_id, b);
        match self.artifacts.ack(&self.project, &c.id, Verdict::Valid) {
            Ok(AckOutcome::Promoted(a)) => a,
            other => panic!("not promoted: {other:?}"),
        }
    }

    /// Every file of an Artifact directory with its bytes.
    fn files(&self, build: &str) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(self.artifact_dir(build))
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_canceled_or_corrupt_build_never_replaces_the_last_good_artifact() {
    let h = H::new();
    // Build 1 succeeds and the viewer acks it.
    let first = h.good("main.tex").await;
    assert_eq!(h.status("b1"), ("succeeded".into(), None));
    assert_eq!(h.last_good("main.tex").unwrap().id, first.id);
    let files = h.files("b1");
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        ["main.pdf", "main.synctex.gz", "manifest.json"]
    );
    let unchanged = |when: &str| {
        let lg = h.last_good("main.tex").unwrap();
        assert_eq!(lg.id, first.id, "{when}: the Last Good Artifact moved");
        assert!(lg.viewer_validated);
        assert_eq!(h.files("b1"), files, "{when}: its files changed");
        assert!(h.artifacts.files().verify(&lg), "{when}");
    };

    // Build 2 fails.
    h.build("main.tex", Run::Fail).await;
    assert_eq!(
        h.status("b2"),
        ("failed".into(), Some("TOOL_FAILED".into()))
    );
    assert!(!h.artifact_dir("b2").exists());
    unchanged("after a failed Build");

    // Build 3 is canceled.
    h.build("main.tex", Run::UntilCanceled).await;
    assert_eq!(h.status("b3").0, "canceled");
    assert!(h.candidate("main.tex").is_none());
    unchanged("after a canceled Build");

    // Build 4 exits 0 with a corrupt PDF: never a candidate.
    h.build("main.tex", Run::Corrupt).await;
    assert_eq!(
        h.status("b4"),
        ("failed".into(), Some("ARTIFACT_INVALID".into()))
    );
    assert!(h.candidate("main.tex").is_none());
    assert!(!h.artifact_dir("b4").exists(), "nothing of it is kept");
    unchanged("after a corrupt PDF");

    // Build 5's PDF passes the backend's check but PDF.js can't open it.
    h.build("main.tex", Run::Pdf).await;
    let c5 = h.candidate("main.tex").unwrap();
    assert_eq!(h.status("b5").0, "validating", "waits for the viewer");
    assert!(matches!(
        h.artifacts.ack(&h.project, &c5.id, Verdict::Invalid),
        Ok(AckOutcome::Rejected(_))
    ));
    assert_eq!(
        h.status("b5"),
        ("failed".into(), Some("ARTIFACT_INVALID".into()))
    );
    assert!(!h.artifact_dir("b5").exists());
    unchanged("after an invalid ack");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_main_document_keeps_its_own_last_good_artifact() {
    let h = H::new();
    let main1 = h.good("main.tex").await;
    let other1 = h.good("other.tex").await;
    assert_eq!(h.last_good("main.tex").unwrap().id, main1.id);
    assert_eq!(h.last_good("other.tex").unwrap().id, other1.id);
    // A new Build of main.tex moves only main.tex's pointer, and a failed
    // Build of other.tex leaves other.tex's alone.
    let main2 = h.good("main.tex").await;
    h.build("other.tex", Run::Fail).await;
    assert_eq!(h.last_good("main.tex").unwrap().id, main2.id);
    assert_eq!(h.last_good("other.tex").unwrap().id, other1.id);
    // A candidate of main.tex never supersedes other.tex's.
    h.build("other.tex", Run::Pdf).await;
    let pending_other = h.candidate("other.tex").unwrap();
    h.build("main.tex", Run::Pdf).await;
    assert_eq!(h.candidate("other.tex").unwrap().id, pending_other.id);
    // `last_good_artifact.root_tex` is the Build's own `root_tex`.
    let mismatched: i64 = h
        .db
        .read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM last_good_artifact l JOIN artifact a ON a.project_id = l.project_id AND a.id = l.artifact_id
                 JOIN build b ON b.project_id = a.project_id AND b.id = a.build_id WHERE b.root_tex <> l.root_tex OR b.status <> 'succeeded' OR a.viewer_validated <> 1",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    assert_eq!(mismatched, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn acks_for_superseded_canceled_or_unknown_candidates_promote_nothing() {
    let h = H::new();
    let lg = h.good("main.tex").await;
    // Build 2's candidate is never acked; Build 3's supersedes it.
    h.build("main.tex", Run::Pdf).await;
    let c2 = h.candidate("main.tex").unwrap();
    h.build("main.tex", Run::Pdf).await;
    let c3 = h.candidate("main.tex").unwrap();
    assert_eq!(c3.build_id, "b3");
    assert_eq!(h.status("b2").0, "canceled", "superseded, never promoted");
    assert!(!h.artifact_dir("b2").exists());
    assert!(matches!(
        h.artifacts.ack(&h.project, &c2.id, Verdict::Valid),
        Err(AckError::Unknown | AckError::NotCandidate)
    ));
    // Unknown ids and other Projects' ids promote nothing.
    assert_eq!(
        h.artifacts.ack(&h.project, "nope", Verdict::Valid),
        Err(AckError::Unknown)
    );
    let elsewhere = ProjectId::parse("00000000-0000-4000-8000-000000000099").unwrap();
    assert_eq!(
        h.artifacts.ack(&elsewhere, &c3.id, Verdict::Valid),
        Err(AckError::Unknown)
    );
    // The Workspace closes: the un-acked candidate is discarded, and its ack refused.
    h.artifacts.discard_candidates(&h.project).unwrap();
    h.artifacts.close(&h.project, &HashSet::new()).unwrap();
    assert_eq!(h.status("b3").0, "canceled");
    assert!(matches!(
        h.artifacts.ack(&h.project, &c3.id, Verdict::Valid),
        Err(AckError::Unknown | AckError::NotCandidate)
    ));
    assert_eq!(h.last_good("main.tex").unwrap().id, lg.id);
    // An acked candidate can't be acked again (nor rejected afterwards).
    assert_eq!(
        h.artifacts.ack(&h.project, &lg.id, Verdict::Invalid),
        Err(AckError::NotCandidate)
    );
    assert_eq!(h.status("b1").0, "succeeded");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_canceled_after_it_was_published_is_never_promoted() {
    let h = H::new();
    let lg = h.good("main.tex").await;
    h.build("main.tex", Run::Pdf).await;
    let c = h.candidate("main.tex").unwrap();
    // The executor's cancel path once the candidate exists.
    CandidatePublisher::discard(h.artifacts.as_ref(), &h.project, &c.build_id);
    assert_eq!(h.status(&c.build_id).0, "canceled");
    assert!(!h.artifact_dir(&c.build_id).exists());
    assert!(h.artifacts.ack(&h.project, &c.id, Verdict::Valid).is_err());
    assert_eq!(h.last_good("main.tex").unwrap().id, lg.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_valid_ack_for_files_that_changed_fails_the_build_instead() {
    let h = H::new();
    let lg = h.good("main.tex").await;
    h.build("main.tex", Run::Pdf).await;
    let c = h.candidate("main.tex").unwrap();
    // Tampered after registration: the hash no longer matches.
    let pdf_path = h.artifact_dir(&c.build_id).join("main.pdf");
    let mut bytes = std::fs::read(&pdf_path).unwrap();
    bytes[12] ^= 1;
    std::fs::write(&pdf_path, bytes).unwrap();
    assert!(matches!(
        h.artifacts.ack(&h.project, &c.id, Verdict::Valid),
        Err(AckError::FilesChanged(_))
    ));
    assert_eq!(
        h.status(&c.build_id),
        ("failed".into(), Some("ARTIFACT_INVALID".into()))
    );
    assert_eq!(h.last_good("main.tex").unwrap().id, lg.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_interrupts_restores_revalidates_and_never_rebuilds() {
    let h = H::new();
    let main1 = h.good("main.tex").await;
    let other1 = h.good("other.tex").await;
    // Killed while validating: a candidate nobody acked.
    h.build("main.tex", Run::Pdf).await;
    let orphan = h.candidate("main.tex").unwrap();
    // Killed while running.
    h.db.write(|c| {
        c.execute(
            "INSERT INTO build (id, project_id, root_tex, engine, trigger, status, started_at)
             VALUES ('b9', ?1, 'main.tex', 'pdflatex', 'manual', 'running', ?2)",
            rusqlite::params![h.project.as_str(), NOW],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    // other.tex's Last Good PDF was deleted while the app was not running.
    std::fs::remove_file(h.artifact_dir(&other1.build_id).join("other.pdf")).unwrap();
    // Temporaries: one of a dead instance, one of this (live) instance.
    let dead = {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    };
    let artifacts_dir = h.artifact_dir("x").parent().unwrap().to_path_buf();
    let dead_tmp = artifacts_dir.join(format!("{TMP_PREFIX}{dead}-b7"));
    let live_tmp = artifacts_dir.join(format!("{TMP_PREFIX}{}-b8", std::process::id()));
    for d in [&dead_tmp, &live_tmp] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("main.pdf"), pdf("tmp")).unwrap();
    }
    let runs = h.runner.runs.load(Ordering::SeqCst);

    // Restart.
    h.service.close();
    assert_eq!(builds::mark_interrupted(&h.db, NOW).unwrap(), 2);
    let r = h
        .artifacts
        .startup(std::slice::from_ref(&h.project))
        .unwrap();

    assert_eq!(h.status("b9").0, "interrupted");
    assert_eq!(h.status(&orphan.build_id).0, "interrupted");
    assert_eq!(r.discarded, 1, "the un-acked candidate is gone");
    assert!(h.artifacts.get(&h.project, &orphan.id).unwrap().is_none());
    assert!(!h.artifact_dir(&orphan.build_id).exists());
    assert_eq!(
        r.restored.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        [main1.id.as_str()]
    );
    assert_eq!(h.last_good("main.tex").unwrap().id, main1.id);
    assert_eq!(
        r.dropped.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        [other1.id.as_str()]
    );
    assert!(
        h.last_good("other.tex").is_none(),
        "the pointer is dropped cleanly"
    );
    let dangling: i64 =
        h.db.read(|c| {
            Ok(
                c.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
                    r.get(0)
                })
                .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(dangling, 0);
    assert!(!dead_tmp.exists(), "a dead instance's temporary is cleaned");
    assert!(
        live_tmp.exists(),
        "a live instance's temporary is left alone"
    );
    assert_eq!(
        h.runner.runs.load(Ordering::SeqCst),
        runs,
        "nothing rebuilt"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_keeps_protected_and_open_artifacts_over_quota() {
    let h = H::new();
    let mut acked = Vec::new();
    for _ in 0..4 {
        acked.push(h.good("main.tex").await);
    }
    let other = h.good("other.tex").await;
    let tight = Artifacts::new(
        h.tmp.path().join("cache"),
        Arc::new(SqliteArtifacts::new(h.db.clone())),
        h.store.clone(),
        Arc::new(FixedClock(NOW.into())),
        Arc::new(UuidV4),
    )
    .with_policy(SweepPolicy {
        keep_recent: 0,
        quota_bytes: 0,
    });
    // A symlink planted among the Artifacts, pointing at the Project Folder.
    let artifacts_dir = h.artifact_dir("x").parent().unwrap().to_path_buf();
    std::os::unix::fs::symlink(h.root(), artifacts_dir.join("evil")).unwrap();
    // The viewer still shows Build 2's PDF.
    let open: HashSet<String> = [acked[1].build_id.clone()].into();
    let r = tight.sweep(&h.project, &open).unwrap();
    assert!(r.over_quota, "protected Artifacts alone exceed the quota");
    let mut kept = r.kept.clone();
    kept.sort();
    let mut want = vec![
        acked[1].build_id.clone(),
        acked[3].build_id.clone(),
        other.build_id.clone(),
    ];
    want.sort();
    assert_eq!(kept, want, "Last Good per Main Document + the open one");
    assert!(h.artifact_dir(&acked[1].build_id).join("main.pdf").exists());
    assert!(!h.artifact_dir(&acked[0].build_id).exists());
    assert!(
        std::fs::read_to_string(h.root().join("main.tex"))
            .unwrap()
            .contains("documentclass"),
        "sources are never touched"
    );
    assert!(
        artifacts_dir.join("evil").is_symlink(),
        "symlinks are skipped"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_follows_the_disk_and_the_pair_comes_from_one_build() {
    let h = H::new();
    let a1 = h.good("main.tex").await;
    assert!(!h.artifacts.stale(&a1, &h.root()));
    // Unsaved edits live in editor buffers: the disk, and so Stale, is unchanged.
    assert!(!h.artifacts.stale(&a1, &h.root()));
    // An external edit.
    let ch = h.root().join("chapters/a.tex");
    std::fs::write(&ch, "Adiós.\n").unwrap();
    assert!(h.artifacts.stale(&a1, &h.root()));
    std::fs::write(&ch, "Hola.\n").unwrap();
    assert!(!h.artifacts.stale(&a1, &h.root()), "back to what was built");
    std::fs::write(h.root().join("new.tex"), "x").unwrap();
    assert!(h.artifacts.stale(&a1, &h.root()), "a new file counts");
    std::fs::remove_file(h.root().join("new.tex")).unwrap();
    assert!(!h.artifacts.stale(&a1, &h.root()));

    // Build 2 overwrites the output directory: Build 1's pair is untouched.
    let a2 = h.good("main.tex").await;
    for (a, build) in [(&a1, "b1"), (&a2, "b2")] {
        let dir = h.artifact_dir(build);
        assert_eq!(
            std::fs::read_to_string(dir.join("main.synctex.gz")).unwrap(),
            format!("synctex of {build}")
        );
        assert!(
            String::from_utf8_lossy(&std::fs::read(dir.join("main.pdf")).unwrap())
                .contains(&format!("% {build}"))
        );
        assert_eq!(h.artifacts.files().manifest(a).unwrap().build_id, build);
        assert!(h.artifacts.files().verify(a));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pdf_without_synctex_is_still_a_candidate() {
    let h = H::new();
    h.build("main.tex", Run::NoSyncTex).await;
    let c = h.candidate("main.tex").unwrap();
    assert_eq!(c.synctex_key, None);
    assert!(matches!(
        h.artifacts.ack(&h.project, &c.id, Verdict::Valid),
        Ok(AckOutcome::Promoted(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn pdf_ranges_are_read_only_from_registered_artifacts() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let whole = std::fs::read(h.artifact_dir(&a.build_id).join("main.pdf")).unwrap();
    assert_eq!(h.artifacts.read_pdf(&a, 0, 5).unwrap(), b"%PDF-");
    let len = a.byte_length;
    assert_eq!(
        h.artifacts.read_pdf(&a, len - 6, len + 100).unwrap(),
        &whole[whole.len() - 6..],
        "the end is clamped to the PDF"
    );
    assert!(h.artifacts.read_pdf(&a, len, len + 1).is_err());
    assert!(h.artifacts.read_pdf(&a, 5, 5).is_err());
    // A key that leaves the Artifact's directory is refused, whatever the row says.
    for key in [
        "artifacts/b1/../../../../etc/hosts",
        "artifacts/other/main.pdf",
        "main.pdf",
        "/etc/hosts",
    ] {
        let forged = ArtifactRecord {
            pdf_key: key.into(),
            ..a.clone()
        };
        assert!(h.artifacts.read_pdf(&forged, 0, 5).is_err(), "{key}");
    }
    assert_eq!(key_name("artifacts/b1/main.pdf", "b1"), Some("main.pdf"));
    assert_eq!(key_name("artifacts/b1/..", "b1"), None);
}

// ---- review follow-ups ----

#[tokio::test(flavor = "multi_thread")]
async fn an_old_synctex_file_is_never_paired_with_a_new_pdf() {
    let h = H::new();
    // pdfLaTeX: Build 1 writes both; Build 2 makes a new PDF and leaves the old SyncTeX file.
    h.good("main.tex").await;
    h.build("main.tex", Run::KeepOldSyncTex).await;
    let c = h.candidate("main.tex").unwrap();
    assert_eq!(c.synctex_key, None, "hasSyncTex: false");
    assert!(!h.artifact_dir(&c.build_id).join("main.synctex.gz").exists());
    h.artifacts.ack(&h.project, &c.id, Verdict::Valid).unwrap();
    // XeLaTeX where only xdvipdfmx reran: the `.xdv` and its SyncTeX file belong together.
    *h.engine.lock().unwrap() = Engine::Xelatex;
    h.build("main.tex", Run::XdvReused).await;
    let c = h.candidate("main.tex").unwrap();
    assert!(
        c.synctex_key.is_some(),
        "a matching .xdv + SyncTeX pair is kept"
    );
    h.artifacts.ack(&h.project, &c.id, Verdict::Valid).unwrap();
    // XeLaTeX that rewrote the `.xdv` but not the SyncTeX file: not paired.
    h.build("main.tex", Run::XdvNewSyncTexOld).await;
    assert_eq!(h.candidate("main.tex").unwrap().synctex_key, None);
}

fn set_status(h: &H, build: &str, status: &str) {
    h.db.write(|c| {
        c.execute(
            "UPDATE build SET status = ?2 WHERE id = ?1",
            rusqlite::params![build, status],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_artifact_whose_build_ended_or_was_superseded_is_not_a_candidate() {
    let h = H::new();
    let repo = h.artifacts.repo();
    for ended in ["canceled", "interrupted", "failed", "succeeded"] {
        h.build("main.tex", Run::Pdf).await;
        let c = h.candidate("main.tex").unwrap();
        set_status(&h, &c.build_id, ended);
        assert!(
            h.artifacts.get(&h.project, &c.id).unwrap().is_some(),
            "the row is still there"
        );
        assert_eq!(
            h.artifacts.ack(&h.project, &c.id, Verdict::Valid),
            Err(AckError::NotCandidate),
            "{ended}"
        );
        assert_eq!(repo.promote(&h.project, &c.id, NOW), Ok(false), "{ended}");
        assert_eq!(repo.reject(&h.project, &c.id, NOW), Ok(false), "{ended}");
        assert!(h.last_good("main.tex").is_none());
    }
    // A newer candidate of the same Main Document exists (its row inserted
    // directly, without superseding): the older one is not the active one.
    h.build("main.tex", Run::Pdf).await;
    let older = h.candidate("main.tex").unwrap();
    h.db.write(|c| {
        c.execute_batch(&format!(
            "INSERT INTO build (id, project_id, root_tex, engine, trigger, status, started_at)
               VALUES ('newer', '{p}', 'main.tex', 'pdflatex', 'manual', 'validating', '{NOW}');
             INSERT INTO artifact (id, project_id, build_id, pdf_key, pdf_sha256, byte_length, created_at)
               VALUES ('a-newer', '{p}', 'newer', 'artifacts/newer/main.pdf', '{h}', 10, '2026-12-06T11:00:00Z');",
            p = h.project.as_str(),
            h = "0".repeat(64),
        ))
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(h.candidate("main.tex").unwrap().id, "a-newer");
    assert_eq!(
        h.artifacts.ack(&h.project, &older.id, Verdict::Valid),
        Err(AckError::NotCandidate)
    );
    assert_eq!(repo.promote(&h.project, &older.id, NOW), Ok(false));
    assert_eq!(repo.reject(&h.project, &older.id, NOW), Ok(false));
    assert_eq!(h.status(&older.build_id).0, "validating", "nothing changed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_racing_promote_reject_discard_and_newer_candidate_have_one_winner() {
    let h = H::new();
    let repo = h.artifacts.repo();
    for round in 0..12 {
        h.build("main.tex", Run::Pdf).await;
        let c = h.candidate("main.tex").unwrap();
        let rival = format!("rival{round}");
        h.db.write(|db| {
            db.execute(
                "INSERT INTO build (id, project_id, root_tex, engine, trigger, status, started_at)
                 VALUES (?1, ?2, 'main.tex', 'pdflatex', 'manual', 'validating', ?3)",
                rusqlite::params![rival, h.project.as_str(), NOW],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        let newer = application::artifact::NewArtifact {
            id: format!("a-{rival}"),
            project_id: h.project.clone(),
            build_id: rival.clone(),
            pdf_key: format!("artifacts/{rival}/main.pdf"),
            synctex_key: None,
            pdf_sha256: "0".repeat(64),
            byte_length: 10,
            created_at: NOW.into(),
        };
        let barrier = std::sync::Barrier::new(4);
        let (promoted, rejected, discarded, superseded) = std::thread::scope(|s| {
            let p = s.spawn(|| {
                barrier.wait();
                repo.promote(&h.project, &c.id, NOW).unwrap()
            });
            let r = s.spawn(|| {
                barrier.wait();
                repo.reject(&h.project, &c.id, NOW).unwrap()
            });
            let d = s.spawn(|| {
                barrier.wait();
                repo.discard(&h.project, Some(&c.build_id), NOW).unwrap()
            });
            let n = s.spawn(|| {
                barrier.wait();
                repo.insert_candidate(&newer, NOW).unwrap()
            });
            (
                p.join().unwrap(),
                r.join().unwrap(),
                d.join().unwrap(),
                n.join().unwrap(),
            )
        });
        let wins = [
            promoted,
            rejected,
            discarded.contains(&c.build_id),
            superseded.contains(&c.build_id),
        ];
        assert_eq!(
            wins.iter().filter(|w| **w).count(),
            1,
            "round {round}: {wins:?}"
        );
        let want = if promoted {
            "succeeded"
        } else if rejected {
            "failed"
        } else {
            "canceled"
        };
        assert_eq!(h.status(&c.build_id).0, want, "round {round}");
        assert_eq!(
            h.last_good("main.tex").is_some_and(|l| l.id == c.id),
            promoted
        );
        // The rival's row is fake: retire it before the next round.
        set_status(&h, &rival, "canceled");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn linked_pdfs_or_directories_are_never_read_or_verified() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let dir = h.artifact_dir(&a.build_id);
    let elsewhere = h.tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    for f in ["main.pdf", "main.synctex.gz", "manifest.json"] {
        std::fs::copy(dir.join(f), elsewhere.join(f)).unwrap();
    }
    let files = h.artifacts.files();
    assert_eq!(files.check(&a), FileCheck::Ok);
    // The PDF replaced by a link to an identical copy.
    std::fs::rename(dir.join("main.pdf"), h.tmp.path().join("kept.pdf")).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("main.pdf"), dir.join("main.pdf")).unwrap();
    assert!(h.artifacts.read_pdf(&a, 0, 5).is_err());
    assert!(!files.verify(&a));
    assert_eq!(files.check(&a), FileCheck::Changed);
    std::fs::remove_file(dir.join("main.pdf")).unwrap();
    std::fs::rename(h.tmp.path().join("kept.pdf"), dir.join("main.pdf")).unwrap();
    assert!(files.verify(&a));
    // The whole Artifact directory replaced by a link to an identical copy.
    let moved = h.tmp.path().join("moved");
    std::fs::rename(&dir, &moved).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    assert!(h.artifacts.read_pdf(&a, 0, 5).is_err());
    assert!(!files.verify(&a));
    assert_eq!(files.check(&a), FileCheck::Changed);
    assert!(files.manifest(&a).is_err());
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(&moved, &dir).unwrap();
    assert!(files.verify(&a));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_read_is_at_most_max_range_bytes() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let huge = ArtifactRecord {
        byte_length: 4 * MAX_RANGE,
        ..a.clone()
    };
    assert!(matches!(
        h.artifacts.read_pdf(&huge, 0, MAX_RANGE + 1),
        Err(AppErrorKind::InvalidArgument { field: "end", .. })
    ));
    // Exactly MAX_RANGE passes the bound (and then fails: the file is not that long).
    assert!(matches!(
        h.artifacts.read_pdf(&huge, 0, MAX_RANGE),
        Err(AppErrorKind::Io { .. })
    ));
    assert!(h.artifacts.read_pdf(&a, 0, a.byte_length).is_ok());
}

/// Sets every file of the Project long back (older than the racy window).
fn age_project(root: &Path) {
    for e in std::fs::read_dir(root).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            age_project(&e.path());
        } else {
            age(&e.path());
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_reuses_a_hash_only_for_files_older_than_the_previous_scan() {
    let h = H::new();
    let a = h.good("main.tex").await;
    age_project(&h.root());
    assert!(
        !h.artifacts.stale(&a, &h.root()),
        "first scan: everything hashed"
    );
    // Same size and the old mtime restored: the previous scan's hash is reused
    // (the documented limit of the size + mtime shortcut).
    let ch = h.root().join("chapters/a.tex");
    std::fs::write(&ch, "Holi.\n").unwrap();
    age(&ch);
    assert!(
        !h.artifacts.stale(&a, &h.root()),
        "the cached hash was reused"
    );
    // A normal edit changes the mtime: hashed again.
    std::fs::write(&ch, "Holi.\n").unwrap();
    assert!(h.artifacts.stale(&a, &h.root()));
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_keeps_unreadable_pdfs_and_drops_only_a_missing_synctex() {
    use std::os::unix::fs::PermissionsExt;
    let h = H::new();
    let main = h.good("main.tex").await;
    let other = h.good("other.tex").await;
    std::fs::remove_file(h.artifact_dir(&main.build_id).join("main.synctex.gz")).unwrap();
    let locked = h.artifact_dir(&other.build_id).join("other.pdf");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    h.service.close();
    let r = h
        .artifacts
        .startup(std::slice::from_ref(&h.project))
        .unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(r.dropped.is_empty(), "{:?}", r.dropped);
    assert_eq!(
        r.unverified
            .iter()
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>(),
        [other.id.as_str()]
    );
    let lg = h.last_good("main.tex").unwrap();
    assert_eq!(
        (lg.id.as_str(), lg.synctex_key.as_deref()),
        (main.id.as_str(), None)
    );
    assert_eq!(h.last_good("other.tex").unwrap().id, other.id, "kept");
    assert!(h.artifacts.files().verify(&lg));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_waits_for_the_operation_lock_and_never_takes_a_manifest_of_an_artifact() {
    let h = H::new();
    let a = h.good("main.tex").await;
    // The snapshot store's discard (a late cancel) never strips a published Artifact.
    Snapshotter::discard(h.store.as_ref(), &h.project, &a.build_id);
    assert!(h.artifact_dir(&a.build_id).join(MANIFEST_FILE).is_file());
    // While a Build prepares its snapshot (the operation lock), no sweep runs.
    let guard = h
        .store
        .locks()
        .acquire(h.project.as_str(), &Cancel::default())
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| {
            let r = h.artifacts.sweep(&h.project, &HashSet::new());
            tx.send(r.is_ok()).unwrap();
        });
        std::thread::sleep(Duration::from_millis(150));
        assert!(rx.try_recv().is_err(), "the sweep waited for the lock");
        drop(guard);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true));
    });
}

/// Writes a gzipped SyncTeX file with these lines in the Artifact directory.
fn write_synctex(path: &Path, lines: &[&[u8]]) {
    use std::io::Write as _;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    for l in lines {
        gz.write_all(l).unwrap();
        gz.write_all(b"\n").unwrap();
    }
    std::fs::write(path, gz.finish().unwrap()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn synctex_gets_only_the_artifacts_own_files_reached_without_links() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let files = h.artifacts.files();
    let dir = h.artifact_dir(&a.build_id);
    let located = files.locate(&a).unwrap();
    assert_eq!(located.dir, dir);
    assert_eq!(located.pdf, dir.join("main.pdf"));
    assert!(located.pdf.is_absolute());

    // Keys that name anything but a file directly in the Artifact's own
    // directory are refused, whatever is on disk there.
    let other = h.good("other.tex").await;
    for (pdf_key, synctex_key) in [
        (
            format!("artifacts/{}/other.pdf", other.build_id),
            a.synctex_key.clone(),
        ),
        ("artifacts/../main.pdf".to_owned(), a.synctex_key.clone()),
        (
            format!("artifacts/{}/../{}/main.pdf", a.build_id, a.build_id),
            a.synctex_key.clone(),
        ),
        (
            format!("artifacts/{}/sub/main.pdf", a.build_id),
            a.synctex_key.clone(),
        ),
        (
            format!("/abs/artifacts/{}/main.pdf", a.build_id),
            a.synctex_key.clone(),
        ),
        (
            a.pdf_key.clone(),
            Some(format!("artifacts/{}/other.synctex.gz", other.build_id)),
        ),
        (a.pdf_key.clone(), Some("main.synctex.gz".into())),
    ] {
        let tampered = ArtifactRecord {
            pdf_key: pdf_key.clone(),
            synctex_key: synctex_key.clone(),
            ..a.clone()
        };
        assert!(
            files.locate(&tampered).is_err(),
            "{pdf_key} / {synctex_key:?}"
        );
    }
    // The SyncTeX file must be the PDF's (the CLI finds it by the PDF's stem).
    std::fs::copy(dir.join("main.synctex.gz"), dir.join("x.synctex.gz")).unwrap();
    let mismatched = ArtifactRecord {
        synctex_key: Some(format!("artifacts/{}/x.synctex.gz", a.build_id)),
        ..a.clone()
    };
    assert!(files.locate(&mismatched).is_err());

    // A linked PDF, SyncTeX file or Artifact directory is never handed to the CLI.
    let elsewhere = h.tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    for f in ["main.pdf", "main.synctex.gz", "manifest.json"] {
        std::fs::copy(dir.join(f), elsewhere.join(f)).unwrap();
    }
    for f in ["main.pdf", "main.synctex.gz"] {
        std::fs::rename(dir.join(f), h.tmp.path().join("kept")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join(f), dir.join(f)).unwrap();
        assert!(files.locate(&a).is_err(), "{f} linked");
        std::fs::remove_file(dir.join(f)).unwrap();
        std::fs::rename(h.tmp.path().join("kept"), dir.join(f)).unwrap();
    }
    let moved = h.tmp.path().join("moved");
    std::fs::rename(&dir, &moved).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    assert!(files.locate(&a).is_err(), "directory linked");
    assert!(files.inputs(&a).is_err(), "directory linked");
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(&moved, &dir).unwrap();
    assert!(files.locate(&a).is_ok());

    // The SyncTeX file gone: no SyncTeX (`SYNC_UNAVAILABLE` upstream).
    std::fs::remove_file(dir.join("main.synctex.gz")).unwrap();
    assert_eq!(
        files.locate(&a),
        Err(AppErrorKind::NotFound { what: "synctex" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn synctex_names_and_snapshot_roots_come_from_the_artifact() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let files = h.artifacts.files();
    let dir = h.artifact_dir(&a.build_id);
    write_synctex(
        &dir.join("main.synctex.gz"),
        &[
            b"SyncTeX Version:1",
            b"Input:1:/s/src/./main.tex",
            b"Input:2:/usr/local/texlive/2026/texmf-dist/tex/latex/base/article.cls",
            b"Input:3:/s/src/./chapters/a.tex\r",
            b"Input:4:/s/src/./main.tex",
            b"Input:5",
            b"Input:6:",
            b"Input:7:/s/src/\xff.tex",
            b"Input:8:/s/src/a:b.tex",
            b"Output:pdf",
        ],
    );
    assert_eq!(
        files.inputs(&a).unwrap(),
        [
            "/s/src/./main.tex",
            "/usr/local/texlive/2026/texmf-dist/tex/latex/base/article.cls",
            "/s/src/./chapters/a.tex",
            "/s/src/a:b.tex",
        ],
        "names in order, once, whole after the tag; invalid UTF-8 and empty names skipped"
    );

    let m = files.manifest(&a).unwrap();
    let roots = files.snapshot_roots(&m).unwrap();
    let src = h
        .tmp
        .path()
        .join("cache/projects")
        .join(h.project.as_str())
        .join(&m.snapshot_root_key);
    assert_eq!(roots[0], src);
    assert!(roots.contains(&src.canonicalize().unwrap()));
    // A manifest whose keys don't describe its own snapshot is refused.
    for (main_key, root_key) in [
        (m.main_key.clone(), "main/other/src".to_owned()),
        (m.main_key.clone(), format!("main/{}/src/..", m.main_key)),
        ("../x".to_owned(), "main/../x/src".to_owned()),
    ] {
        let bad = BuildManifest {
            main_key,
            snapshot_root_key: root_key.clone(),
            ..m.clone()
        };
        assert!(files.snapshot_roots(&bad).is_err(), "{root_key}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_whole_pdf_is_read_through_its_key_with_its_length() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let files = h.artifacts.files();
    assert_eq!(
        files.read_whole_pdf(&a).unwrap().len() as u64,
        a.byte_length
    );
    let longer = ArtifactRecord {
        byte_length: a.byte_length + 1,
        ..a.clone()
    };
    assert!(files.read_whole_pdf(&longer).is_err(), "changed on disk");
    let huge = ArtifactRecord {
        byte_length: MAX_PAGE_BOX_PDF + 1,
        ..a.clone()
    };
    assert!(matches!(
        files.read_whole_pdf(&huge),
        Err(AppErrorKind::InvalidArgument { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn synctex_names_are_read_with_bounds() {
    use std::io::Write as _;
    let h = H::new();
    let a = h.good("main.tex").await;
    let files = h.artifacts.files();
    let gz = h.artifact_dir(&a.build_id).join("main.synctex.gz");
    // Names after `Content:` count (TeX opens files while typesetting); a
    // line over the per-line cap is skipped, not buffered, and the next read.
    let long = format!("Input:2:/s/src/{}.tex", "x".repeat(MAX_SYNCTEX_LINE));
    write_synctex(
        &gz,
        &[
            b"Input:1:/s/src/./main.tex",
            b"Content:",
            long.as_bytes(),
            b"Input:3:/s/src/./chapters/a.tex",
        ],
    );
    assert_eq!(
        files.inputs(&a).unwrap(),
        ["/s/src/./main.tex", "/s/src/./chapters/a.tex"]
    );
    // A small file that decompresses past the cap, with no line feed at all.
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let chunk = vec![b'a'; 1024 * 1024];
    for _ in 0..(MAX_SYNCTEX_BYTES / (1024 * 1024) + 1) {
        z.write_all(&chunk).unwrap();
    }
    let bomb = z.finish().unwrap();
    assert!(bomb.len() < 1024 * 1024, "{}", bomb.len());
    std::fs::write(&gz, &bomb).unwrap();
    let t = std::time::Instant::now();
    assert!(
        matches!(files.inputs(&a), Err(AppErrorKind::Io { .. })),
        "past the decompression cap"
    );
    println!("PROBE gz bomb refused in {:?}", t.elapsed());
    // Not gzip at all.
    std::fs::write(&gz, b"\x1f\x8b\x08\x00not really gzip").unwrap();
    assert!(files.inputs(&a).is_err());
}

/// A runner that records each invocation and answers with no result.
#[derive(Default)]
struct Recorder(Mutex<Vec<Vec<String>>>);
impl application::synctex::SyncTexRunner for Recorder {
    fn run(
        &self,
        spec: application::ports::ProcessSpec,
    ) -> BoxFuture<'_, Result<application::synctex::SyncTexOutput, application::synctex::SyncError>>
    {
        self.0.lock().unwrap().push(
            spec.args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
        );
        Box::pin(async { Ok(application::synctex::SyncTexOutput::default()) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_service_caches_unreadable_names_refuses_past_the_end_and_gone_artifacts() {
    use crate::synctex::{LopdfPageBoxes, SyncScope, SyncService};
    use application::synctex::SyncError;
    let h = H::new();
    let a = h.good("main.tex").await;
    let other = h.good("other.tex").await;
    let runner = Arc::new(Recorder::default());
    let sync = SyncService::new(
        h.artifacts.clone(),
        runner.clone(),
        Arc::new(LopdfPageBoxes),
    );
    let root = h.root();
    let scope = SyncScope {
        project: &h.project,
        root: &root,
        tool: Some("/fake/synctex".into()),
    };
    let gz = h.artifact_dir(&a.build_id).join("main.synctex.gz");
    std::fs::write(&gz, b"\x1f\x8b\x08\x00broken").unwrap();
    let input_of = |call: &Vec<String>| call[2].clone();
    assert_eq!(sync.forward(&scope, &a.id, "main.tex", 1).await, Ok(vec![]));
    let first = input_of(&runner.0.lock().unwrap()[0]);
    assert!(
        first.ends_with("/src/main.tex") && !first.contains("/./"),
        "{first}"
    );
    // Now readable, but the failure was kept: not decompressed again.
    write_synctex(&gz, &[b"Input:1:/elsewhere/./main.tex"]);
    sync.forward(&scope, &a.id, "main.tex", 1).await.unwrap();
    assert_eq!(input_of(&runner.0.lock().unwrap()[1]), first);
    // `main.tex` has 2 lines (a final line feed): line 3 is past its end,
    // answered with nothing and no CLI run.
    assert_eq!(sync.forward(&scope, &a.id, "main.tex", 2).await, Ok(vec![]));
    assert_eq!(runner.0.lock().unwrap().len(), 3);
    assert_eq!(sync.forward(&scope, &a.id, "main.tex", 3).await, Ok(vec![]));
    assert_eq!(runner.0.lock().unwrap().len(), 3, "the CLI did not run");
    // Inverse never reads the names.
    sync.inverse(&scope, &a.id, 1, 10.0, 10.0).await.unwrap();
    assert_eq!(runner.0.lock().unwrap().last().unwrap()[0], "edit");

    // An Artifact whose files vanished is unknown, whatever is asked.
    let dir = h.artifact_dir(&other.build_id);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        sync.forward(&scope, &other.id, "other.tex", 1).await,
        Err(SyncError::UnknownArtifact)
    );
    assert_eq!(
        sync.inverse(&scope, &other.id, 1, 1.0, 1.0).await,
        Err(SyncError::UnknownArtifact)
    );
    assert!(matches!(
        sync.page_boxes(&h.project, &other.id).await,
        Err(SyncError::UnknownArtifact)
    ));
}

mod export;
