//! M4-04 with M4-05 against the installed TeX distribution, through the real
//! scheduler, executor (snapshot, latexmk runner, candidate publisher) and
//! Build logs: a successful Build yields both an Artifact candidate and its
//! diagnostics; a failed one with an error in its log yields located
//! diagnostics and leaves the Last Good Artifact untouched. Skipped without
//! TeX; `LATEX_EDITOR_REQUIRE_TEX=1` makes a missing distribution a failure.
#![allow(clippy::unwrap_used)] // test helpers outside #[test] functions

use application::artifact::{AckOutcome, ArtifactRepository, Verdict};
use application::build::{View, ViewState};
use application::ports::{
    BuildPlan, BuildRepository, BuildToolchain, Clock, ProjectRepository, ToolVersions,
};
use domain::build::{Outcome, Trigger};
use domain::ids::ProjectId;
use domain::logparse::Severity;
use domain::magic::Engine;
use domain::project::Project;
use domain::toolchain::ToolState;
use domain::trust::ShellEscape;
use infrastructure::artifacts::Artifacts;
use infrastructure::build::{BuildService, BuildServiceConfig, BuildSink, SnapshotExecutor};
use infrastructure::buildlog::BuildLogs;
use infrastructure::clock::SystemClock;
use infrastructure::db::Database;
use infrastructure::db::artifacts::SqliteArtifacts;
use infrastructure::db::builds::SqliteBuilds;
use infrastructure::db::projects::SqliteProjects;
use infrastructure::folders::UuidV4;
use infrastructure::latexmk::LatexmkRunner;
use infrastructure::process::Supervisor;
use infrastructure::snapshot::{OperationLocks, SnapshotStore};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn texbin() -> Option<PathBuf> {
    let dir = std::env::var_os("LATEX_EDITOR_TEXBIN")
        .map(PathBuf::from)
        .or_else(|| {
            application::toolchain::default_texbin_candidates()
                .into_iter()
                .find(|d| d.join("latexmk").is_file())
        });
    if let Some(d) = dir.filter(|d| d.join("latexmk").is_file()) {
        return Some(d);
    }
    assert!(
        std::env::var_os("LATEX_EDITOR_REQUIRE_TEX").is_none(),
        "LATEX_EDITOR_REQUIRE_TEX is set but no TeX distribution with latexmk was found"
    );
    eprintln!("skipped: no TeX distribution with latexmk (set LATEX_EDITOR_TEXBIN)");
    None
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

/// What the app's sinks are told: every Build that ended normally (the
/// Artifact candidate event and `workspace://diagnostics` hang off this).
#[derive(Default)]
struct Completed(Mutex<Vec<(String, Outcome)>>);
impl BuildSink for Completed {
    fn state(&self, _: u32, _: &View) {}
    fn completed(&self, build_id: &str, outcome: &Outcome) {
        self.0
            .lock()
            .unwrap()
            .push((build_id.to_owned(), outcome.clone()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_success_gives_a_candidate_and_diagnostics_a_failure_located_errors_and_keeps_the_last_good_artifact()
 {
    let Some(texbin) = texbin() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("project");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/build-error"),
        &root,
    );
    let broken = std::fs::read_to_string(root.join("chapters/broken.tex")).unwrap();
    // Build 1 compiles a fixed copy; Build 2 the fixture's error.
    std::fs::write(
        root.join("chapters/broken.tex"),
        broken.replace("\\thisMacroDoesNotExist{}", "fine"),
    )
    .unwrap();
    let db = Arc::new(Database::open(&tmp.path().join("workspace.sqlite3")).unwrap());
    let project = Project {
        id: ProjectId::parse("0d6b8f4e-2c1a-4f3b-9e5d-7a8b9c0d1e2f").unwrap(),
        root_path: root.to_string_lossy().into_owned(),
        root_key: "real".into(),
        display_name: "build-error".into(),
        trusted: true,
        created_at: "2026-12-06T10:00:00Z".into(),
        last_opened_at: "2026-12-06T10:00:00Z".into(),
    };
    SqliteProjects::new(db.clone()).upsert(&project).unwrap();
    let cache = tmp.path().join("cache");
    let store = Arc::new(SnapshotStore::new(
        cache.clone(),
        Arc::new(OperationLocks::default()),
    ));
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let artifacts = Arc::new(Artifacts::new(
        cache.clone(),
        Arc::new(SqliteArtifacts::new(db.clone())),
        store.clone(),
        clock.clone(),
        Arc::new(UuidV4),
    ));
    let builds: Arc<dyn BuildRepository> = Arc::new(SqliteBuilds::new(db.clone()));
    let logs = Arc::new(BuildLogs::persistent(cache, builds.clone()));
    let executor = SnapshotExecutor::new(
        store,
        Arc::new(LatexmkRunner::new(Arc::new(Supervisor)).with_logs(logs.clone())),
        builds.clone(),
    )
    .with_candidates(artifacts.clone());
    let completed = Arc::new(Completed::default());
    let service = BuildService::start(BuildServiceConfig {
        executor: Arc::new(executor),
        replan: Arc::new(|_, p: &BuildPlan| Some(p.clone())),
        repo: builds,
        clock,
        ids: Arc::new(UuidV4),
        sink: completed.clone(),
        debounce_ms: 300,
        runtime: tokio::runtime::Handle::current(),
    });
    let tools = application::toolchain::detect(&Supervisor, &texbin).await;
    let version = |name: &str| match tools.iter().find(|(n, _)| *n == name) {
        Some((_, ToolState::Ready { version })) => Some(version.clone()),
        _ => None,
    };
    let plan = BuildPlan {
        project_id: project.id.clone(),
        project_root: root.clone(),
        main_document: "main.tex".into(),
        active_path: None,
        engine: Engine::Pdflatex,
        shell_escape: ShellEscape::Off,
        timeout: Duration::from_secs(300),
        clean: false,
        toolchain: BuildToolchain {
            versions: ToolVersions {
                latexmk: version("latexmk"),
                engine: version("pdflatex"),
            },
            texbin,
        },
    };
    let build = |plan: BuildPlan| {
        let (_, v) = service.request(Trigger::Manual, plan).unwrap();
        let id = v.active.unwrap().build_id;
        let service = service.clone();
        async move {
            for _ in 0..12_000 {
                let v = service.status();
                if v.state == ViewState::Idle && v.last.as_ref().is_some_and(|l| l.build_id == id) {
                    return id;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("timed out waiting for the Build");
        }
    };
    let repo = SqliteArtifacts::new(db.clone());

    // Build 1 succeeds: an Artifact candidate AND its diagnostics (and its log).
    let b1 = build(plan.clone()).await;
    assert_eq!(
        completed.0.lock().unwrap().last(),
        Some(&(b1.clone(), Outcome::Succeeded))
    );
    let candidate = repo.candidate(&project.id, "main.tex").unwrap().unwrap();
    assert_eq!(candidate.build_id, b1);
    let log1 = logs.get(&b1).unwrap();
    assert!(log1.is_finished());
    let d1 = log1
        .diagnostics()
        .expect("diagnostics of a succeeded Build");
    assert!(d1.iter().all(|d| d.severity != Severity::Error), "{d1:#?}");
    assert!(
        log1.text(application::ports::OutputChannel::Stdout)
            .contains("Latexmk")
    );
    let lg = match artifacts.ack(&project.id, &candidate.id, Verdict::Valid) {
        Ok(AckOutcome::Promoted(a)) => a,
        other => panic!("not promoted: {other:?}"),
    };
    let pdf_before = artifacts.read_pdf(&lg, 0, lg.byte_length).unwrap();

    // Build 2 fails on the fixture's error: located diagnostics, no candidate,
    // and the Last Good Artifact is Build 1's, unchanged.
    std::fs::write(root.join("chapters/broken.tex"), &broken).unwrap();
    let b2 = build(plan).await;
    assert_eq!(
        completed.0.lock().unwrap().last(),
        Some(&(b2.clone(), Outcome::failed("TOOL_FAILED")))
    );
    let d2 = logs.get(&b2).unwrap().diagnostics().unwrap();
    let errors: Vec<_> = d2
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{d2:#?}");
    assert_eq!(errors[0].message, "Undefined control sequence.");
    assert_eq!(
        errors[0]
            .location
            .as_ref()
            .map(|l| (l.path.as_str(), l.line)),
        Some(("chapters/broken.tex", 3))
    );
    assert!(
        repo.candidate(&project.id, "main.tex")
            .unwrap()
            .is_none_or(|c| c.build_id != b2),
        "a failed Build publishes no candidate"
    );
    let now = repo.last_good(&project.id, "main.tex").unwrap().unwrap();
    assert_eq!(now.id, lg.id);
    assert_eq!(
        artifacts.read_pdf(&now, 0, now.byte_length).unwrap(),
        pdf_before
    );
    // Both logs were kept on disk and recorded.
    let key = |b: &str| -> Option<String> {
        db.read(|c| {
            Ok(
                c.query_row("SELECT log_key FROM build WHERE id = ?1", [b], |r| r.get(0))
                    .unwrap(),
            )
        })
        .unwrap()
    };
    assert_eq!(key(&b1), Some(format!("logs/{b1}")));
    assert_eq!(key(&b2), Some(format!("logs/{b2}")));
}
