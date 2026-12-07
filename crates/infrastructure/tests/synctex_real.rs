//! M5-03 against the installed TeX distribution: Builds go through the real
//! scheduler, snapshot, latexmk runner and Artifact publication, then
//! `SyncService` asks the real `synctex` CLI. Forward then inverse returns
//! each marker's file and line (pdfLaTeX, XeLaTeX, LuaLaTeX), through
//! `\input`, in a Project Folder with spaces and accents, with a Main Document
//! in a subfolder and with NFD file names; the stale guard is per file; an
//! older Artifact keeps answering after a newer Build. Skipped without TeX;
//! `LATEX_EDITOR_REQUIRE_TEX=1` makes a missing distribution a failure.
//! Fixtures are copied into temp directories.
//!
//! `LATEX_EDITOR_RECORD_SYNCTEX=1 cargo test -p infrastructure --test
//! synctex_real -- --ignored record` rewrites
//! `tests/fixtures/synctex-geometry/recorded/` (see its README).
#![allow(clippy::unwrap_used)] // test helpers outside #[test] functions

use application::artifact::{AckOutcome, ArtifactRecord, ArtifactRepository, Verdict};
use application::build::{View, ViewState};
use application::ports::{
    BuildPlan, BuildRepository, BuildToolchain, Clock, ProjectRepository, ToolVersions,
};
use application::synctex::SyncError;
use domain::build::Trigger;
use domain::ids::ProjectId;
use domain::magic::Engine;
use domain::project::Project;
use domain::synctex::{Freshness, SyncBox};
use domain::toolchain::ToolState;
use domain::trust::ShellEscape;
use infrastructure::artifacts::Artifacts;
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
use infrastructure::synctex::{LopdfPageBoxes, SyncScope, SyncService, SyncTexCli};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn texbin() -> Option<PathBuf> {
    let dir = std::env::var_os("LATEX_EDITOR_TEXBIN")
        .map(PathBuf::from)
        .or_else(|| {
            application::toolchain::default_texbin_candidates()
                .into_iter()
                .find(|d| d.join("latexmk").is_file())
        });
    if let Some(d) = dir.filter(|d| d.join("latexmk").is_file() && d.join("synctex").is_file()) {
        return Some(d);
    }
    assert!(
        std::env::var_os("LATEX_EDITOR_REQUIRE_TEX").is_none(),
        "LATEX_EDITOR_REQUIRE_TEX is set but no TeX distribution with latexmk and synctex was found"
    );
    eprintln!("skipped: no TeX distribution with latexmk and synctex (set LATEX_EDITOR_TEXBIN)");
    None
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            if e.file_name() != "recorded" {
                copy_dir(&e.path(), &to);
            }
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

/// (marker, one-based line) of every `MARK*` word in a Project file.
fn markers(root: &Path, rel: &str) -> Vec<(String, u32)> {
    std::fs::read_to_string(root.join(rel))
        .unwrap()
        .lines()
        .enumerate()
        .filter_map(|(i, l)| {
            l.split_whitespace()
                .find(|w| w.starts_with("MARK"))
                .map(|w| (w.to_owned(), i as u32 + 1))
        })
        .collect()
}

fn centre(b: &SyncBox) -> (f64, f64) {
    (b.x + b.width / 2.0, b.y + b.height / 2.0)
}

struct NoSink;
impl BuildSink for NoSink {
    fn state(&self, _: u32, _: &View) {}
}

struct Real {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    project: ProjectId,
    service: BuildService,
    artifacts: Arc<Artifacts>,
    repo: SqliteArtifacts,
    sync: SyncService,
    toolchain: BuildToolchain,
}

impl Real {
    /// A Project Folder named `folder` holding a copy of `fixture` (or nothing).
    async fn new(fixture: Option<&str>, folder: &str) -> Option<Self> {
        let texbin = texbin()?;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(folder);
        std::fs::create_dir_all(&root).unwrap();
        if let Some(f) = fixture {
            copy_dir(&fixtures().join(f), &root);
        }
        let db = Arc::new(Database::open(&tmp.path().join("workspace.sqlite3")).unwrap());
        let project = Project {
            id: ProjectId::parse("0d6b8f4e-2c1a-4f3b-9e5d-7a8b9c0d1e2f").unwrap(),
            root_path: root.to_string_lossy().into_owned(),
            root_key: "real".into(),
            display_name: folder.into(),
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
            store,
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
        assert!(
            matches!(
                tools.iter().find(|(n, _)| *n == "synctex"),
                Some((_, ToolState::Ready { .. }))
            ),
            "toolchain detection judges synctex ready"
        );
        let sync = SyncService::new(
            artifacts.clone(),
            Arc::new(SyncTexCli::new(Arc::new(Supervisor))),
            Arc::new(LopdfPageBoxes),
        );
        Some(Self {
            toolchain: BuildToolchain {
                versions: ToolVersions {
                    latexmk: version("latexmk"),
                    engine: version("pdflatex"),
                },
                texbin,
            },
            repo: SqliteArtifacts::new(db),
            project: project.id,
            root,
            _tmp: tmp,
            service,
            artifacts,
            sync,
        })
    }

    fn tool(&self) -> Option<PathBuf> {
        Some(self.toolchain.texbin.join("synctex"))
    }

    /// Builds `main` with `engine` and returns its candidate.
    async fn build(&self, main: &str, engine: Engine) -> ArtifactRecord {
        let (id, last) = self.run_build(main, engine).await;
        assert_eq!(
            last.status,
            domain::build::Status::Succeeded,
            "{main} ({engine:?}): {:?}",
            last.error_code
        );
        let a = self.repo.by_build(&self.project, &id).unwrap().unwrap();
        assert!(
            a.synctex_key.is_some(),
            "{main} ({engine:?}) has a SyncTeX file"
        );
        a
    }

    /// Runs one manual Build of `main` to its end: its id and how it ended.
    async fn run_build(
        &self,
        main: &str,
        engine: Engine,
    ) -> (String, application::build::Finished) {
        let plan = BuildPlan {
            project_id: self.project.clone(),
            project_root: self.root.clone(),
            main_document: main.into(),
            active_path: None,
            engine,
            shell_escape: ShellEscape::Off,
            timeout: Duration::from_secs(300),
            clean: false,
            toolchain: self.toolchain.clone(),
        };
        let (_, v) = self.service.request(Trigger::Manual, plan).unwrap();
        let id = v.active.unwrap().build_id;
        let mut last = None;
        for _ in 0..30_000 {
            let v = self.service.status();
            if v.state == ViewState::Idle && v.last.as_ref().is_some_and(|l| l.build_id == id) {
                last = v.last;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        (id, last.expect("the Build ended"))
    }

    fn promote(&self, a: &ArtifactRecord) {
        assert!(matches!(
            self.artifacts.ack(&self.project, &a.id, Verdict::Valid),
            Ok(AckOutcome::Promoted(_))
        ));
    }

    async fn forward(
        &self,
        a: &ArtifactRecord,
        path: &str,
        line: u32,
    ) -> Result<Vec<SyncBox>, SyncError> {
        self.sync
            .forward(
                &SyncScope {
                    project: &self.project,
                    root: &self.root,
                    tool: self.tool(),
                },
                &a.id,
                path,
                line,
            )
            .await
    }

    async fn inverse(
        &self,
        a: &ArtifactRecord,
        page: u32,
        x: f64,
        y: f64,
    ) -> Result<Vec<domain::synctex::SyncLocation>, SyncError> {
        self.sync
            .inverse(
                &SyncScope {
                    project: &self.project,
                    root: &self.root,
                    tool: self.tool(),
                },
                &a.id,
                page,
                x,
                y,
            )
            .await
    }

    /// Forward on `path:line`, then inverse at the first box's centre: the
    /// same file and line come back. Returns the first box.
    async fn round_trip(&self, a: &ArtifactRecord, what: &str, path: &str, line: u32) -> SyncBox {
        let t = Instant::now();
        let boxes = self.forward(a, path, line).await.unwrap();
        let fwd = t.elapsed();
        assert!(!boxes.is_empty(), "{what}: no box for {path}:{line}");
        let b = boxes[0];
        let (x, y) = centre(&b);
        let t = Instant::now();
        let back = self.inverse(a, b.page, x, y).await.unwrap();
        let inv = t.elapsed();
        println!(
            "PROBE {what} {path}:{line} → page {} box [x {:.1}, y {:.1}, w {:.1}, h {:.1}] ({} box(es)) → {:?} ({fwd:?} / {inv:?})",
            b.page,
            b.x,
            b.y,
            b.width,
            b.height,
            boxes.len(),
            back.first().map(|l| (&l.path, l.line)),
        );
        let first = back
            .first()
            .unwrap_or_else(|| panic!("{what}: inverse found nothing"));
        assert_eq!(
            (first.path.as_str(), first.line),
            (path, line),
            "{what}: inverse at the box centre"
        );
        b
    }
}

impl Real {
    /// LuaLaTeX's round trip: the box centre of a short last line of a
    /// paragraph lies on the paragraph's end glue (`\parfillskip`), which
    /// LuaTeX's SyncTeX attributes to the line that ended the paragraph (the
    /// blank line after a one-line paragraph); pdfTeX and XeTeX attribute it
    /// to the text's line. Exact or that next line is accepted here and
    /// reported; the caller checks the exact line on the word itself.
    async fn round_trip_lua(
        &self,
        a: &ArtifactRecord,
        what: &str,
        path: &str,
        line: u32,
    ) -> SyncBox {
        let boxes = self.forward(a, path, line).await.unwrap();
        assert!(!boxes.is_empty(), "{what}: no box for {path}:{line}");
        let b = boxes[0];
        let (x, y) = centre(&b);
        let back = self.inverse(a, b.page, x, y).await.unwrap();
        let first = back
            .first()
            .unwrap_or_else(|| panic!("{what}: inverse found nothing"));
        println!(
            "PROBE {what} {path}:{line} → page {} → centre gives line {}",
            b.page, first.line
        );
        assert_eq!(first.path, path, "{what}: inverse at the box centre");
        assert!(
            first.line == line || first.line == line + 1,
            "{what}: line {} at the box centre",
            first.line
        );
        b
    }
}

fn stale(e: Result<impl std::fmt::Debug, SyncError>) -> (String, Freshness) {
    match e {
        Err(SyncError::Stale { path, reason }) => (path, reason),
        other => panic!("expected STALE_VERSION, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_marker_round_trips_on_three_engines_in_a_folder_with_spaces_and_accents() {
    let Some(r) = Real::new(Some("synctex-geometry"), "Mi Proyecto ñ").await else {
        return;
    };
    // (Main Document, engines, expected page of each marker).
    let expected = |m: &str| match m {
        "MARKDELTA" | "MARKEPSILON" => 2,
        _ => 1,
    };
    for engine in [Engine::Pdflatex, Engine::Xelatex, Engine::Lualatex] {
        let mains: &[&str] = if engine == Engine::Pdflatex {
            &["main.tex", "cropped.tex", "rotated.tex"]
        } else {
            &["main.tex"] // \pdfpageattr is pdfTeX's
        };
        for main in mains {
            let a = r.build(main, engine).await;
            let mut files = vec![(*main).to_owned()];
            if *main == "main.tex" {
                files.push("capítulos/sección.tex".into());
            }
            for f in &files {
                let source = std::fs::read_to_string(r.root.join(f)).unwrap();
                for (marker, line) in markers(&r.root, f) {
                    let what = format!("{engine:?} {main} {marker}");
                    let b = if engine == Engine::Lualatex {
                        r.round_trip_lua(&a, &what, f, line).await
                    } else {
                        r.round_trip(&a, &what, f, line).await
                    };
                    assert_eq!(b.page, expected(&marker), "{what}: page");
                    // On the marker word itself (the line box spans the text
                    // width; `\hfill` pushes the word to its right end) the
                    // line is exact for every engine.
                    let right = source
                        .lines()
                        .nth(line as usize - 1)
                        .unwrap()
                        .starts_with("\\hfill");
                    let x = if right {
                        b.x + b.width - 4.0
                    } else {
                        b.x + 4.0
                    };
                    let back = r.inverse(&a, b.page, x, centre(&b).1).await.unwrap();
                    assert_eq!(
                        back.first().map(|l| (l.path.as_str(), l.line)),
                        Some((f.as_str(), line)),
                        "{what}: inverse on the word"
                    );
                }
            }
            r.promote(&a);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn multi_file_lines_round_trip_through_input() {
    let Some(r) = Real::new(Some("multi-file"), "multi file").await else {
        return;
    };
    let a = r.build("main.tex", Engine::Pdflatex).await;
    // "The \projectname{} uses vectors…" and "Equation~\eqref{eq:energy} builds on…".
    r.round_trip(&a, "intro", "chapters/intro.tex", 4).await;
    r.round_trip(&a, "method", "chapters/method.tex", 9).await;
    // A file TeX never read with SyncTeX records (the bibliography database):
    // nothing to find, not an error.
    assert_eq!(r.forward(&a, "refs.bib", 1).await.unwrap(), vec![]);
    // Off the page or on a page that does not exist: no location, no jump.
    assert!(r.inverse(&a, 99, 100.0, 100.0).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_source_line_gives_ranked_alternatives_on_two_pages() {
    let Some(r) = Real::new(Some("synctex-geometry"), "alternatives").await else {
        return;
    };
    let a = r.build("alternatives.tex", Engine::Pdflatex).await;
    let (_, line) = markers(&r.root, "alternatives.tex")[0].clone();
    let boxes = r.forward(&a, "alternatives.tex", line).await.unwrap();
    println!("PROBE alternatives: {boxes:?}");
    assert!(boxes.len() >= 2, "{boxes:?}");
    assert!(boxes.len() <= domain::synctex::MAX_RESULTS);
    let pages: std::collections::BTreeSet<u32> = boxes.iter().map(|b| b.page).collect();
    assert_eq!(
        pages.into_iter().collect::<Vec<_>>(),
        [1, 2],
        "the paragraph breaks across the page"
    );
    for (i, b) in boxes.iter().enumerate() {
        assert!(!boxes[..i].contains(b), "no duplicate boxes");
        let back = r
            .inverse(&a, b.page, centre(b).0, centre(b).1)
            .await
            .unwrap();
        assert_eq!(
            back.first().map(|l| (l.path.as_str(), l.line)),
            Some(("alternatives.tex", line)),
            "every alternative leads back to the line"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stale_guard_is_per_file() {
    let Some(r) = Real::new(Some("multi-file"), "stale").await else {
        return;
    };
    let a = r.build("main.tex", Engine::Pdflatex).await;
    r.promote(&a);
    let method = r.root.join("chapters/method.tex");
    let bytes = std::fs::read(&method).unwrap();
    let b = r
        .round_trip(&a, "method before", "chapters/method.tex", 9)
        .await;
    let (x, y) = centre(&b);

    // Changed on disk: refused both ways, with the path and the reason.
    std::fs::write(&method, [bytes.as_slice(), b"\nEdited on disk.\n"].concat()).unwrap();
    assert_eq!(
        stale(r.forward(&a, "chapters/method.tex", 9).await),
        ("chapters/method.tex".into(), Freshness::DiskChanged)
    );
    assert_eq!(
        stale(r.inverse(&a, b.page, x, y).await),
        ("chapters/method.tex".into(), Freshness::DiskChanged)
    );
    // The other chapter did not change: still navigable on a Stale Artifact.
    assert!(r.artifacts.stale(&a, &r.root), "the Artifact is Stale");
    r.round_trip(&a, "intro while method changed", "chapters/intro.tex", 4)
        .await;

    // The exact bytes back: navigable again.
    std::fs::write(&method, &bytes).unwrap();
    r.round_trip(&a, "method restored", "chapters/method.tex", 9)
        .await;

    // Deleted.
    std::fs::remove_file(&method).unwrap();
    assert_eq!(
        stale(r.forward(&a, "chapters/method.tex", 9).await),
        ("chapters/method.tex".into(), Freshness::Deleted)
    );
    assert_eq!(
        stale(r.inverse(&a, b.page, x, y).await),
        ("chapters/method.tex".into(), Freshness::Deleted)
    );
    std::fs::write(&method, &bytes).unwrap();

    // A source that is not in the manifest.
    std::fs::write(r.root.join("chapters/new.tex"), "New chapter.\n").unwrap();
    assert_eq!(
        stale(r.forward(&a, "chapters/new.tex", 1).await),
        ("chapters/new.tex".into(), Freshness::NotInBuild)
    );

    // The file replaced by a link to an identical copy: the scanner never
    // follows links, so it is gone from the Project (never Fresh).
    let copy = r.root.join("../outside-method.tex");
    std::fs::write(&copy, &bytes).unwrap();
    std::fs::remove_file(&method).unwrap();
    std::os::unix::fs::symlink(&copy, &method).unwrap();
    assert_eq!(
        stale(r.forward(&a, "chapters/method.tex", 9).await),
        ("chapters/method.tex".into(), Freshness::Deleted)
    );
    std::fs::remove_file(&method).unwrap();
    std::fs::write(&method, &bytes).unwrap();
    r.round_trip(
        &a,
        "method restored after the link",
        "chapters/method.tex",
        9,
    )
    .await;
}

/// The M5 phase gate's backend half (M5-04) on the `multi-file` fixture with
/// real TeX: edit a chapter, Build, forward to the edited line; an error in
/// `chapters/method.tex` fails the Build and the previous PDF stays the Last
/// Good Artifact; forward on the changed file is refused as a different
/// revision while the unchanged chapter still navigates; fix, Build, and the
/// inverse search at the line box's centre returns to the source line. (The
/// first word of `method.tex` line 9 is not used: `Equation~\eqref{…}` under
/// hyperref answers `main.tex` there.) The app half (viewer, banner, editor) is the
/// Playwright phase gate in `app/e2e/synctex.spec.ts` and the manual run.
#[tokio::test(flavor = "multi_thread")]
async fn phase_gate_edit_build_sync_fail_keep_last_good_fix() {
    let Some(r) = Real::new(Some("multi-file"), "Fase M5 ñ").await else {
        return;
    };
    let main = "main.tex";
    let intro = r.root.join("chapters/intro.tex");
    let method = r.root.join("chapters/method.tex");
    let a1 = r.build(main, Engine::Pdflatex).await;
    r.promote(&a1);

    // Edit a chapter (line 4 keeps its number) and build: forward reaches the edited line.
    let text = std::fs::read_to_string(&intro).unwrap();
    let edited: Vec<String> = text
        .lines()
        .enumerate()
        .map(|(i, l)| {
            if i == 3 {
                format!("{l} The phase gate edited this sentence.")
            } else {
                l.to_owned()
            }
        })
        .collect();
    std::fs::write(&intro, edited.join("\n") + "\n").unwrap();
    let a2 = r.build(main, Engine::Pdflatex).await;
    r.promote(&a2);
    assert_eq!(
        r.repo.last_good(&r.project, main).unwrap().map(|a| a.id),
        Some(a2.id.clone())
    );
    // The edited intro line is the old intro line on a2 and not refused (it is what a2 compiled).
    r.round_trip(&a2, "gate: edited line", "chapters/intro.tex", 4)
        .await;
    // a1 compiled the old intro: refused there.
    assert_eq!(
        stale(r.forward(&a1, "chapters/intro.tex", 4).await),
        ("chapters/intro.tex".into(), Freshness::DiskChanged)
    );

    // An error in the method chapter: the Build fails and publishes nothing.
    let good = std::fs::read(&method).unwrap();
    std::fs::write(
        &method,
        [good.as_slice(), b"\\thisMacroDoesNotExist{}\n"].concat(),
    )
    .unwrap();
    let (failed_id, failed) = r.run_build(main, Engine::Pdflatex).await;
    assert_eq!(failed.status, domain::build::Status::Failed, "{failed:?}");
    assert!(r.repo.by_build(&r.project, &failed_id).unwrap().is_none());
    // The previous PDF stays the Last Good Artifact and still answers.
    assert_eq!(
        r.repo.last_good(&r.project, main).unwrap().map(|a| a.id),
        Some(a2.id.clone())
    );
    // The changed file is a different revision both ways; the unchanged chapter navigates.
    let m = r.forward(&a2, "chapters/method.tex", 9).await;
    assert_eq!(
        stale(m),
        ("chapters/method.tex".into(), Freshness::DiskChanged)
    );
    r.round_trip(&a2, "gate: unchanged chapter", "chapters/intro.tex", 4)
        .await;

    // Fix and build: the inverse search returns to the source line.
    std::fs::write(&method, &good).unwrap();
    let a3 = r.build(main, Engine::Pdflatex).await;
    r.promote(&a3);
    let b = r
        .round_trip(&a3, "gate: after the fix", "chapters/method.tex", 9)
        .await;
    r.round_trip(&a3, "gate: after the fix", "chapters/intro.tex", 4)
        .await;
    // On the first word ("Equation"), where `synctex edit` alone answers
    // main.tex line 9: the round trip leaves the right line or nothing.
    let first = r
        .inverse(&a3, b.page, b.x + 4.0, centre(&b).1)
        .await
        .unwrap();
    assert!(
        first.is_empty() || first[0] == loc("chapters/method.tex", 9),
        "gate: first word gave {first:?}"
    );
}

fn loc(path: &str, line: u32) -> domain::synctex::SyncLocation {
    domain::synctex::SyncLocation {
        path: path.into(),
        line,
        column: None,
    }
}

/// M5-04 review finding: on `multi-file` (pdfLaTeX), `synctex edit` on the
/// first ~20 pt of `chapters/method.tex` line 9 (`Equation~\eqref{…}` after a
/// display, hyperref) answers `main.tex` line 9 (`\title{…}`), a line that is
/// not typeset there: the CLI pairs the enclosing line box's file with the
/// nearest child's line. The round trip (`confirm_inverse`) never returns
/// it: each point along that line gives method.tex line 9 or nothing, and
/// the rest of the line still answers exactly.
#[tokio::test(flavor = "multi_thread")]
async fn the_inverse_round_trip_drops_a_line_the_point_is_not_on() {
    let Some(r) = Real::new(Some("multi-file"), "round trip").await else {
        return;
    };
    let a = r.build("main.tex", Engine::Pdflatex).await;
    let b = r.forward(&a, "chapters/method.tex", 9).await.unwrap()[0];
    let y = centre(&b).1;
    let mut empty = 0;
    let mut exact = 0;
    let mut x = b.x + 0.5;
    while x < b.x + b.width {
        let found = r.inverse(&a, b.page, x, y).await.unwrap();
        assert!(
            !found.iter().any(|l| l.path == "main.tex"),
            "x {x:.1}: {found:?}"
        );
        match found.first() {
            None => empty += 1,
            Some(l) => {
                assert_eq!(*l, loc("chapters/method.tex", 9), "x {x:.1}");
                exact += 1;
            }
        }
        x += 2.0;
    }
    println!("PROBE round trip along method.tex:9: {exact} exact, {empty} empty");
    assert!(
        exact > empty,
        "most of the line still answers ({exact} / {empty})"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_that_are_not_typeset_keep_the_nearest_line_and_past_the_end_finds_nothing() {
    let Some(r) = Real::new(Some("synctex-geometry"), "lines").await else {
        return;
    };
    let a = r.build("main.tex", Engine::Pdflatex).await;
    // main.tex has 20 lines and a final line feed: 21 lines for an editor.
    for (what, line) in [
        ("preamble", 2),
        ("blank", 7),
        ("\\end{document}", 20),
        ("last, empty", 21),
    ] {
        let boxes = r.forward(&a, "main.tex", line).await.unwrap();
        println!("PROBE {what} line {line}: {boxes:?}");
        assert!(
            !boxes.is_empty(),
            "{what} (line {line}): SyncTeX's nearest typeset line"
        );
    }
    for line in [22, 200, 10_000] {
        assert_eq!(
            r.forward(&a, "main.tex", line).await,
            Ok(vec![]),
            "line {line} is past the end"
        );
    }
    // What the backend refuses: the CLI itself answers past the end with the
    // document's last boxes.
    let located = application::synctex::SyncTexFiles::locate(r.artifacts.files(), &a).unwrap();
    let inputs = application::synctex::SyncTexFiles::inputs(r.artifacts.files(), &a).unwrap();
    let main_input = inputs.iter().find(|i| i.ends_with("/./main.tex")).unwrap();
    let raw = std::process::Command::new(r.tool().unwrap())
        .args(["view", "-i", &format!("200:0:{main_input}"), "-o"])
        .arg(&located.pdf)
        .current_dir(&located.dir)
        .env_clear()
        .output()
        .unwrap();
    let raw = domain::synctex::parse_view(&String::from_utf8_lossy(&raw.stdout)).records;
    assert!(
        !raw.is_empty(),
        "synctex answers line 200 with its nearest record"
    );

    let c = r.build("cropped.tex", Engine::Pdflatex).await;
    let boxes = r.forward(&c, "cropped.tex", 3).await.unwrap();
    println!("PROBE comment line 3: {boxes:?}");
    assert!(
        !boxes.is_empty(),
        "a comment line: the nearest typeset line"
    );
}

/// A grayscale-free 8-bit RGB PNG of noise (incompressible), `side` square.
fn noise_png(seed: u64, side: u32) -> Vec<u8> {
    use std::io::Write as _;
    let mut s = seed | 1;
    let mut raw = Vec::with_capacity((side * (side * 3 + 1)) as usize);
    for _ in 0..side {
        raw.resize(raw.len() + 1, 0); // filter type: none
        for _ in 0..side * 3 {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            raw.push((s >> 24) as u8);
        }
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&raw).unwrap();
    let idat = z.finish().unwrap();
    let chunk = |out: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    };
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&side.to_be_bytes());
    ihdr.extend_from_slice(&side.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &idat);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// NFR-03's document size as pdfTeX writes it (object streams, a
/// cross-reference stream): 100 pages, one distinct 200 KB image each.
#[tokio::test(flavor = "multi_thread")]
async fn page_boxes_of_a_real_100_page_20_mb_pdftex_pdf() {
    let Some(r) = Real::new(None, "large").await else {
        return;
    };
    let mut tex = String::from(
        "\\documentclass{article}\n\\usepackage[a4paper,margin=2cm]{geometry}\n\\usepackage{graphicx}\n\\begin{document}\n",
    );
    std::fs::create_dir_all(r.root.join("img")).unwrap();
    for i in 0..100u64 {
        std::fs::write(
            r.root.join(format!("img/n{i:03}.png")),
            noise_png(i + 1, 256),
        )
        .unwrap();
        tex.push_str(&format!(
            "Page {}.\n\n\\includegraphics[width=12cm]{{img/n{i:03}.png}}\n\\newpage\n",
            i + 1
        ));
    }
    tex.push_str("\\end{document}\n");
    std::fs::write(r.root.join("large.tex"), tex).unwrap();
    let a = r.build("large.tex", Engine::Pdflatex).await;
    let bytes = r.artifacts.files().read_whole_pdf(&a).unwrap();
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    assert!(
        has(b"/ObjStm") && has(b"/XRef"),
        "pdfTeX wrote object streams and an xref stream"
    );
    let t = Instant::now();
    let boxes = r.sync.page_boxes(&r.project, &a.id).await.unwrap();
    let first = t.elapsed();
    let t = Instant::now();
    let parse = application::synctex::PageBoxReader::read(&LopdfPageBoxes, &bytes);
    let parse_only = t.elapsed();
    println!(
        "PROBE real pdfTeX PDF: {} pages, {:.1} MB; page boxes {first:?} on first request (read + parse), {parse_only:?} parse only ({} build)",
        boxes.len(),
        bytes.len() as f64 / 1e6,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    assert_eq!(boxes.len(), 100);
    assert!(bytes.len() > 19_000_000, "{}", bytes.len());
    assert_eq!(parse.unwrap().len(), boxes.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_artifact_keeps_its_own_geometry_after_a_newer_build() {
    let Some(r) = Real::new(Some("synctex-geometry"), "pair").await else {
        return;
    };
    let a1 = r.build("main.tex", Engine::Pdflatex).await;
    r.promote(&a1);
    let alpha = markers(&r.root, "main.tex")[0].1;
    let gamma = markers(&r.root, "capítulos/sección.tex")[0].1;
    let alpha1 = r.forward(&a1, "main.tex", alpha).await.unwrap();
    let gamma1 = r
        .forward(&a1, "capítulos/sección.tex", gamma)
        .await
        .unwrap();

    // Build 2 rewrites the persistent snapshot: the included file gets
    // lines before its marker, so the marker moves in the new PDF.
    let f = r.root.join("capítulos/sección.tex");
    let old = std::fs::read_to_string(&f).unwrap();
    std::fs::write(&f, format!("Una línea nueva.\n\nOtra más.\n\n{old}")).unwrap();
    let a2 = r.build("main.tex", Engine::Pdflatex).await;
    assert_ne!(a1.id, a2.id);
    let gamma2 = r
        .forward(&a2, "capítulos/sección.tex", gamma + 4)
        .await
        .unwrap();
    assert_ne!(gamma1[0], gamma2[0], "the marker moved in the new PDF");

    // The older Artifact still answers from its own PDF + SyncTeX pair for the
    // file that did not change, before and after the new one is promoted…
    for round in ["before the ack", "after the ack"] {
        assert_eq!(
            r.forward(&a1, "main.tex", alpha).await.unwrap(),
            alpha1,
            "{round}"
        );
        r.round_trip(&a1, &format!("older Artifact {round}"), "main.tex", alpha)
            .await;
        // …and refuses the file that changed since it was built.
        assert_eq!(
            stale(r.forward(&a1, "capítulos/sección.tex", gamma).await).1,
            Freshness::DiskChanged
        );
        if round == "before the ack" {
            r.promote(&a2);
        }
    }
    r.round_trip(&a2, "newer Artifact", "capítulos/sección.tex", gamma + 4)
        .await;

    // XeLaTeX twice with nothing changed: only xdvipdfmx reruns, and the
    // SyncTeX file kept from the first run still pairs with the new PDF.
    let x1 = r.build("main.tex", Engine::Xelatex).await;
    r.promote(&x1);
    let x2 = r.build("main.tex", Engine::Xelatex).await;
    r.round_trip(&x2, "xelatex rerun", "main.tex", alpha).await;
    r.round_trip(&x2, "xelatex rerun", "capítulos/sección.tex", gamma + 4)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_main_document_in_a_subfolder_and_files_beside_it() {
    let Some(r) = Real::new(None, "Mi Proyecto ñ").await else {
        return;
    };
    let w = |rel: &str, text: &str| {
        let p = r.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    w(
        "tesis/main.tex",
        "\\documentclass{article}\n\\begin{document}\nMARKMAIN in the subfolder.\n\n\\input{capítulos/uno}\n\n\\input{../compartido/notas}\n\\end{document}\n",
    );
    w(
        "tesis/capítulos/uno.tex",
        "Texto.\n\nMARKUNO below the Main Document.\n",
    );
    w(
        "compartido/notas.tex",
        "MARKNOTAS beside the Main Document's folder.\n",
    );
    let a = r.build("tesis/main.tex", Engine::Pdflatex).await;
    r.round_trip(&a, "subfolder main", "tesis/main.tex", 3)
        .await;
    r.round_trip(&a, "subfolder input", "tesis/capítulos/uno.tex", 3)
        .await;
    r.round_trip(&a, "`..` input", "compartido/notas.tex", 1)
        .await;
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn an_nfc_input_of_an_nfd_file_maps_to_the_listed_name() {
    let Some(r) = Real::new(None, "nfd").await else {
        return;
    };
    // `capítulos/sección.tex` stored decomposed (as an HFS+-era file would
    // be); the document names it precomposed, which APFS opens.
    let dir_nfd = "capi\u{301}tulos";
    let file_nfd = "seccio\u{301}n.tex";
    std::fs::create_dir_all(r.root.join(dir_nfd)).unwrap();
    std::fs::write(
        r.root.join(dir_nfd).join(file_nfd),
        "MARKGAMMA in a decomposed file name.\n",
    )
    .unwrap();
    std::fs::write(
        r.root.join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\nMARKALPHA.\n\n\\input{cap\u{ed}tulos/secci\u{f3}n}\n\\end{document}\n",
    )
    .unwrap();
    let listed: Vec<String> = std::fs::read_dir(&r.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        listed.iter().any(|n| n == dir_nfd),
        "the volume keeps the NFD name: {listed:?}"
    );
    let a = r.build("main.tex", Engine::Pdflatex).await;
    let rel = format!("{dir_nfd}/{file_nfd}");
    r.round_trip(&a, "NFD file, NFC \\input", &rel, 1).await;
    // The precomposed spelling is not a Project path here: it names no entry
    // exactly, and the backend never guesses for a forward request.
    let nfc = "cap\u{ed}tulos/secci\u{f3}n.tex";
    assert_eq!(stale(r.forward(&a, nfc, 1).await).1, Freshness::NotInBuild);
}

#[tokio::test(flavor = "multi_thread")]
async fn page_boxes_of_the_geometry_fixture() {
    let Some(r) = Real::new(Some("synctex-geometry"), "boxes").await else {
        return;
    };
    for (main, crop, rotate) in [
        ("main.tex", None, 0),
        ("cropped.tex", Some([40.0, 60.0, 530.0, 800.0]), 0),
        ("rotated.tex", Some([30.0, 50.0, 560.0, 800.0]), 90),
    ] {
        let a = r.build(main, Engine::Pdflatex).await;
        let t = Instant::now();
        let b = r.sync.page_boxes(&r.project, &a.id).await.unwrap();
        let first = t.elapsed();
        let t = Instant::now();
        let again = r.sync.page_boxes(&r.project, &a.id).await.unwrap();
        let cached = t.elapsed();
        assert!(Arc::ptr_eq(&b, &again), "kept in memory per Artifact");
        println!("PROBE page boxes {main}: {b:?} ({first:?} first, {cached:?} cached)");
        assert_eq!(
            b[0].media,
            [0.0, 0.0, 595.276, 841.89],
            "{main}: A4 MediaBox"
        );
        assert_eq!(b[0].crop, crop.unwrap_or(b[0].media), "{main}");
        assert_eq!(b[0].rotate, rotate, "{main}");
        if main == "main.tex" {
            assert_eq!(b.len(), 2);
        }
        r.promote(&a);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_are_typed() {
    let Some(r) = Real::new(Some("synctex-geometry"), "errors").await else {
        return;
    };
    let a = r.build("main.tex", Engine::Pdflatex).await;
    r.promote(&a);
    let alpha = markers(&r.root, "main.tex")[0].1;
    // synctex missing in the detection, or gone from the TeX bin directory.
    assert_eq!(
        r.sync
            .forward(
                &SyncScope {
                    project: &r.project,
                    root: &r.root,
                    tool: None
                },
                &a.id,
                "main.tex",
                alpha
            )
            .await,
        Err(SyncError::ToolMissing)
    );
    let missing = fixtures().join("missing-tool/texbin/synctex");
    assert!(!missing.exists());
    assert_eq!(
        r.sync
            .inverse(
                &SyncScope {
                    project: &r.project,
                    root: &r.root,
                    tool: Some(missing)
                },
                &a.id,
                1,
                100.0,
                100.0
            )
            .await,
        Err(SyncError::ToolMissing)
    );
    // Unknown Artifact, and an Artifact asked for under another Project.
    assert_eq!(r.forward_unknown().await, Err(SyncError::UnknownArtifact));
    let other = ProjectId::parse("11111111-2c1a-4f3b-9e5d-7a8b9c0d1e2f").unwrap();
    assert_eq!(
        r.sync
            .forward(
                &SyncScope {
                    project: &other,
                    root: &r.root,
                    tool: r.tool()
                },
                &a.id,
                "main.tex",
                alpha
            )
            .await,
        Err(SyncError::UnknownArtifact)
    );
    assert!(matches!(
        r.sync.page_boxes(&other, &a.id).await,
        Err(SyncError::UnknownArtifact)
    ));
    // Out-of-range renderer values never reach the CLI.
    assert!(matches!(
        r.forward(&a, "main.tex", 0).await,
        Err(SyncError::InvalidArgument { field: "line", .. })
    ));
    assert!(matches!(
        r.forward(&a, "../outside.tex", 1).await,
        Err(SyncError::InvalidArgument { field: "path", .. })
    ));
    assert!(matches!(
        r.inverse(&a, 1, f64::NAN, 1.0).await,
        Err(SyncError::InvalidArgument { field: "x", .. })
    ));
    // The Artifact lost its SyncTeX file (`hasSyncTex: false`).
    r.repo.clear_synctex(&r.project, &a.id).unwrap();
    assert_eq!(
        r.forward(&a, "main.tex", alpha).await,
        Err(SyncError::NoSyncTex)
    );
    assert_eq!(
        r.inverse(&a, 1, 100.0, 100.0).await,
        Err(SyncError::NoSyncTex)
    );
}

impl Real {
    async fn forward_unknown(&self) -> Result<Vec<SyncBox>, SyncError> {
        self.sync
            .forward(
                &SyncScope {
                    project: &self.project,
                    root: &self.root,
                    tool: self.tool(),
                },
                "00000000-0000-4000-8000-000000000000",
                "main.tex",
                1,
            )
            .await
    }
}

/// Rewrites `tests/fixtures/synctex-geometry/recorded/` from real CLI runs.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "rewrites committed fixtures; run with LATEX_EDITOR_RECORD_SYNCTEX=1"]
async fn record() {
    if std::env::var_os("LATEX_EDITOR_RECORD_SYNCTEX").is_none() {
        eprintln!("skipped: set LATEX_EDITOR_RECORD_SYNCTEX=1 to rewrite the recorded fixtures");
        return;
    }
    let Some(r) = Real::new(Some("synctex-geometry"), "project").await else {
        return;
    };
    let out = fixtures().join("synctex-geometry/recorded");
    std::fs::create_dir_all(&out).unwrap();
    let tool = r.tool().unwrap();
    let cli = |args: Vec<String>, cwd: PathBuf| {
        let tool = tool.clone();
        async move {
            let o = std::process::Command::new(&tool)
                .args(&args)
                .current_dir(cwd)
                .env_clear()
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}");
            String::from_utf8(o.stdout).unwrap()
        }
    };
    let mut index = Vec::new();
    for main in ["main.tex", "cropped.tex", "rotated.tex", "alternatives.tex"] {
        let a = r.build(main, Engine::Pdflatex).await;
        let stem = main.trim_end_matches(".tex");
        let located = application::synctex::SyncTexFiles::locate(r.artifacts.files(), &a).unwrap();
        let manifest =
            application::artifact::ArtifactFiles::manifest(r.artifacts.files(), &a).unwrap();
        let roots =
            application::synctex::SyncTexFiles::snapshot_roots(r.artifacts.files(), &manifest)
                .unwrap();
        let root = roots.last().unwrap().to_string_lossy().into_owned();
        std::fs::copy(&located.pdf, out.join(format!("{stem}.pdf"))).unwrap();
        std::fs::copy(
            located.dir.join(format!("{stem}.synctex.gz")),
            out.join(format!("{stem}.synctex.gz")),
        )
        .unwrap();
        let boxes = r.sync.page_boxes(&r.project, &a.id).await.unwrap();
        let mut files = vec![main.to_owned()];
        if main == "main.tex" {
            files.push("capítulos/sección.tex".into());
        }
        let main_dir = located.dir.clone();
        let mut queries = Vec::new();
        for f in &files {
            for (marker, line) in markers(&r.root, f) {
                let inputs =
                    application::synctex::SyncTexFiles::inputs(r.artifacts.files(), &a).unwrap();
                let paths = domain::synctex::ProjectPaths::new(
                    roots
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect(),
                    manifest.entries.iter().map(|e| e.path.clone()),
                );
                let input = application::synctex::spellings(&inputs, &paths, f)[0].clone();
                let view = cli(
                    vec![
                        "view".into(),
                        "-i".into(),
                        format!("{line}:0:{input}"),
                        "-o".into(),
                        located.pdf.to_string_lossy().into_owned(),
                    ],
                    main_dir.clone(),
                )
                .await;
                let b =
                    domain::synctex::forward_boxes(&domain::synctex::parse_view(&view).records)[0];
                let (x, y) = centre(&b);
                let edit = cli(
                    vec![
                        "edit".into(),
                        "-o".into(),
                        format!("{}:{x:.3}:{y:.3}:{}", b.page, located.pdf.to_string_lossy()),
                    ],
                    main_dir.clone(),
                )
                .await;
                let v = format!("{stem}-view-{marker}.txt");
                let e = format!("{stem}-edit-{marker}.txt");
                std::fs::write(out.join(&v), &view).unwrap();
                std::fs::write(out.join(&e), &edit).unwrap();
                queries.push(serde_json::json!({
                    "marker": marker, "path": f, "line": line,
                    "view": v, "edit": e,
                    "editAt": { "page": b.page, "x": (x * 1000.0).round() / 1000.0, "y": (y * 1000.0).round() / 1000.0 },
                }));
            }
        }
        // Lines that are not a typeset line: SyncTeX answers its nearest record
        // (kept by the backend inside the file, refused past its end).
        let probes: &[(&str, &str, u32)] = match main {
            "main.tex" => &[
                ("preamble", "main.tex", 2),
                ("blank", "main.tex", 7),
                ("lastLine", "main.tex", 21),
                ("pastEnd", "main.tex", 22),
                ("pastEnd", "main.tex", 200),
            ],
            "cropped.tex" => &[("comment", "cropped.tex", 3)],
            _ => &[],
        };
        let mut probed = Vec::new();
        for (kind, f, line) in probes {
            let inputs =
                application::synctex::SyncTexFiles::inputs(r.artifacts.files(), &a).unwrap();
            let paths = domain::synctex::ProjectPaths::new(
                roots
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
                manifest.entries.iter().map(|e| e.path.clone()),
            );
            let input = application::synctex::spellings(&inputs, &paths, f)[0].clone();
            let view = cli(
                vec![
                    "view".into(),
                    "-i".into(),
                    format!("{line}:0:{input}"),
                    "-o".into(),
                    located.pdf.to_string_lossy().into_owned(),
                ],
                main_dir.clone(),
            )
            .await;
            let v = format!("{stem}-view-line{line}.txt");
            std::fs::write(out.join(&v), &view).unwrap();
            probed.push(serde_json::json!({ "kind": kind, "path": f, "line": line, "view": v }));
        }
        if main == "main.tex" {
            // A page with no SyncTeX content: the CLI prints its banner only.
            let empty = cli(
                vec![
                    "edit".into(),
                    "-o".into(),
                    format!("99:100.000:100.000:{}", located.pdf.to_string_lossy()),
                ],
                main_dir.clone(),
            )
            .await;
            std::fs::write(out.join("empty-edit.txt"), empty).unwrap();
        }
        index.push(serde_json::json!({
            "mainDocument": main,
            "pdf": format!("{stem}.pdf"),
            "synctex": format!("{stem}.synctex.gz"),
            "snapshotRoot": root,
            "pageBoxes": boxes.iter().map(|b| serde_json::json!({ "media": b.media, "crop": b.crop, "rotate": b.rotate })).collect::<Vec<_>>(),
            "queries": queries,
            "probes": probed,
        }));
    }
    std::fs::write(
        out.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!({ "recordings": index })).unwrap() + "\n",
    )
    .unwrap();
}
