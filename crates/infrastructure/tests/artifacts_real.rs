//! M4-05 against the installed TeX distribution, through the real scheduler:
//! the `multi-file` fixture (BibTeX) builds, its PDF becomes a candidate that
//! is read back in ranges and promoted; a canceled real Build leaves the Last
//! Good Artifact alone and never holds the workspace operation lock while
//! compiling. Skipped without TeX; `LATEX_EDITOR_REQUIRE_TEX=1` makes a
//! missing distribution a failure. Fixtures are copied into temp directories.
#![allow(clippy::unwrap_used)] // test helpers outside #[test] functions

use application::artifact::{AckOutcome, ArtifactRepository, Verdict};
use application::build::{View, ViewState};
use application::ports::{
    BuildPlan, BuildRepository, BuildToolchain, Clock, ProjectRepository, ToolVersions,
};
use domain::build::Trigger;
use domain::ids::ProjectId;
use domain::magic::Engine;
use domain::project::Project;
use domain::toolchain::ToolState;
use domain::trust::ShellEscape;
use infrastructure::artifacts::{Artifacts, MAX_RANGE};
use infrastructure::build::{BuildService, BuildServiceConfig, BuildSink, SnapshotExecutor};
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
use std::sync::Arc;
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

struct NoSink;
impl BuildSink for NoSink {
    fn state(&self, _: u32, _: &View) {}
}

struct Real {
    tmp: tempfile::TempDir,
    project: ProjectId,
    db: Arc<Database>,
    service: BuildService,
    artifacts: Arc<Artifacts>,
    store: Arc<SnapshotStore>,
    toolchain: BuildToolchain,
}

impl Real {
    async fn new(fixture: &str) -> Option<Self> {
        let texbin = texbin()?;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(fixture),
            &root,
        );
        let db = Arc::new(Database::open(&tmp.path().join("workspace.sqlite3")).unwrap());
        let project = Project {
            id: ProjectId::parse("0d6b8f4e-2c1a-4f3b-9e5d-7a8b9c0d1e2f").unwrap(),
            root_path: root.to_string_lossy().into_owned(),
            root_key: "real".into(),
            display_name: fixture.into(),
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
            cache,
            Arc::new(SqliteArtifacts::new(db.clone())),
            store.clone(),
            clock.clone(),
            Arc::new(UuidV4),
        ));
        let builds: Arc<dyn BuildRepository> = Arc::new(SqliteBuilds::new(db.clone()));
        let executor = SnapshotExecutor::new(
            store.clone(),
            Arc::new(LatexmkRunner::new(Arc::new(Supervisor))),
            builds.clone(),
        )
        .with_candidates(artifacts.clone());
        let service = BuildService::start(BuildServiceConfig {
            executor: Arc::new(executor),
            replan: Arc::new(|_, p: &BuildPlan| Some(p.clone())),
            repo: builds,
            clock,
            ids: Arc::new(UuidV4),
            sink: Arc::new(NoSink),
            debounce_ms: 300,
            runtime: tokio::runtime::Handle::current(),
        });
        let tools = application::toolchain::detect(&Supervisor, &texbin).await;
        let version = |name: &str| match tools.iter().find(|(n, _)| *n == name) {
            Some((_, ToolState::Ready { version })) => Some(version.clone()),
            _ => None,
        };
        Some(Self {
            toolchain: BuildToolchain {
                versions: ToolVersions {
                    latexmk: version("latexmk"),
                    engine: version("pdflatex"),
                },
                texbin,
            },
            project: project.id,
            tmp,
            db,
            service,
            artifacts,
            store,
        })
    }

    fn plan(&self, main: &str) -> BuildPlan {
        BuildPlan {
            project_id: self.project.clone(),
            project_root: self.tmp.path().join("project"),
            main_document: main.into(),
            active_path: None,
            engine: Engine::Pdflatex,
            shell_escape: ShellEscape::Off,
            timeout: Duration::from_secs(300),
            clean: false,
            toolchain: self.toolchain.clone(),
        }
    }

    /// Builds `main` with `engine` through the scheduler; waits for it to end.
    async fn build(&self, main: &str, engine: Engine) -> String {
        let plan = BuildPlan {
            engine,
            ..self.plan(main)
        };
        let (_, v) = self.service.request(Trigger::Manual, plan).unwrap();
        let id = v.active.unwrap().build_id;
        self.until("the Build", |v| {
            v.state == ViewState::Idle && v.last.as_ref().is_some_and(|l| l.build_id == id)
        })
        .await;
        id
    }

    async fn until(&self, what: &str, f: impl Fn(&View) -> bool) -> View {
        for _ in 0..12_000 {
            let v = self.service.status();
            if f(&v) {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    fn status(&self, build: &str) -> String {
        self.db
            .read(|c| {
                Ok(
                    c.query_row("SELECT status FROM build WHERE id = ?1", [build], |r| {
                        r.get(0)
                    })
                    .unwrap(),
                )
            })
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_multi_file_pdf_is_read_in_ranges_promoted_and_survives_a_cancel() {
    let Some(r) = Real::new("multi-file").await else {
        return;
    };
    // Build 1: the multi-file Project with its bibliography.
    let (_, v) = r
        .service
        .request(Trigger::Manual, r.plan("main.tex"))
        .unwrap();
    let b1 = v.active.unwrap().build_id;
    let v = r
        .until("Build 1", |v| {
            v.state == ViewState::Idle && v.last.as_ref().is_some_and(|l| l.build_id == b1)
        })
        .await;
    assert_eq!(
        v.last.unwrap().status,
        domain::build::Status::Succeeded,
        "{}",
        r.status(&b1)
    );
    assert_eq!(r.status(&b1), "validating", "waits for the viewer's ack");
    let repo = SqliteArtifacts::new(r.db.clone());
    let c = repo.candidate(&r.project, "main.tex").unwrap().unwrap();
    assert_eq!(c.build_id, b1);
    assert!(c.synctex_key.is_some(), "pdfLaTeX wrote a SyncTeX file");
    println!(
        "PROBE candidate {} bytes, synctex {:?}",
        c.byte_length, c.synctex_key
    );

    // The viewer reads it in PDF.js-sized ranges (64 KiB), as `artifact_read_pdf` does.
    let mut bytes = Vec::new();
    let mut at = 0u64;
    while at < c.byte_length {
        let end = (at + 65_536).min(c.byte_length);
        bytes.extend(r.artifacts.read_pdf(&c, at, end).unwrap());
        at = end;
    }
    assert!(bytes.starts_with(b"%PDF-1."));
    assert_eq!(bytes.len() as u64, c.byte_length);
    let tail = String::from_utf8_lossy(&bytes[bytes.len() - 64..]).into_owned();
    assert!(tail.contains("%%EOF"), "{tail}");
    assert!(c.byte_length < MAX_RANGE);
    assert_eq!(
        r.artifacts.read_pdf(&c, 0, c.byte_length + 10).unwrap(),
        bytes,
        "one call can read it whole; the end is clamped to the PDF"
    );
    assert!(!r.artifacts.stale(&c, &r.tmp.path().join("project")));

    // The viewer opened it: promoted.
    let lg = match r.artifacts.ack(&r.project, &c.id, Verdict::Valid) {
        Ok(AckOutcome::Promoted(a)) => a,
        other => panic!("not promoted: {other:?}"),
    };
    assert_eq!(r.status(&b1), "succeeded");
    let pdf_before = r.artifacts.read_pdf(&lg, 0, lg.byte_length).unwrap();

    // Build 2 is canceled while the engine runs: editing is never blocked
    // (the workspace operation lock is free while compiling), and the Last
    // Good Artifact stays Build 1's.
    std::fs::write(
        r.tmp.path().join("project/loop.tex"),
        "\\documentclass{article}\\begin{document}\\def\\x{\\x}\\x\\end{document}\n",
    )
    .unwrap();
    let (_, v) = r
        .service
        .request(Trigger::Manual, r.plan("loop.tex"))
        .unwrap();
    let b2 = v.active.unwrap().build_id;
    r.until("Build 2 running", |v| v.state == ViewState::Running)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !r.store.locks().is_held(r.project.as_str()),
        "no lock held while compiling"
    );
    std::fs::write(
        r.tmp.path().join("project/chapters/intro.tex"),
        "Edited while building.\n",
    )
    .unwrap();
    r.service.cancel(None);
    r.until("Build 2 canceled", |v| {
        v.state == ViewState::Idle && v.last.as_ref().is_some_and(|l| l.build_id == b2)
    })
    .await;
    assert_eq!(r.status(&b2), "canceled");
    let now = repo.last_good(&r.project, "main.tex").unwrap().unwrap();
    assert_eq!(now.id, lg.id);
    assert_eq!(
        r.artifacts.read_pdf(&now, 0, now.byte_length).unwrap(),
        pdf_before
    );
    assert!(
        r.artifacts.stale(&now, &r.tmp.path().join("project")),
        "the external edit makes it Stale"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_xelatex_build_keeps_its_synctex_pair_even_when_only_xdvipdfmx_reruns() {
    let Some(r) = Real::new("unicode").await else {
        return;
    };
    let repo = SqliteArtifacts::new(r.db.clone());
    for round in 1..=2 {
        // Round 2 changes nothing: latexmk remakes only the PDF (removed by
        // the runner) from the existing .xdv, and the SyncTeX file of round 1
        // still describes it.
        let b = r.build("main.tex", Engine::Xelatex).await;
        let c = repo.candidate(&r.project, "main.tex").unwrap().unwrap();
        assert_eq!(c.build_id, b, "round {round}: {}", r.status(&b));
        println!("PROBE xelatex round {round}: synctex {:?}", c.synctex_key);
        assert!(c.synctex_key.is_some(), "round {round}: SyncTeX paired");
        assert!(matches!(
            r.artifacts.ack(&r.project, &c.id, Verdict::Valid),
            Ok(AckOutcome::Promoted(_))
        ));
    }
}
