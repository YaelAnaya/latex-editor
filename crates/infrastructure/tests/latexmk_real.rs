//! Builds against the installed TeX distribution (TeX Live 2026, latexmk
//! 4.88 at `/Library/TeX/texbin`, or `LATEX_EDITOR_TEXBIN`). Without TeX the
//! tests are skipped; `LATEX_EDITOR_REQUIRE_TEX=1` turns a missing
//! distribution into a failure. Fixtures are copied into temp directories;
//! the snapshot cache is a temp directory too. Lines starting with `PROBE`
//! are evidence for the report.
#![allow(clippy::unwrap_used)] // test helpers outside #[test] functions

use application::error::AppErrorKind;
use application::ports::{
    BuildExecutor, BuildJob, BuildPlan, BuildRecord, BuildRepository, BuildToolchain, Cancel,
    ToolVersions,
};
use domain::build::{Outcome, Status, Trigger};
use domain::ids::ProjectId;
use domain::magic::Engine;
use domain::toolchain::ToolState;
use domain::trust::{ShellEscape, Trust, TrustDenied, TrustEvent};
use infrastructure::build::SnapshotExecutor;
use infrastructure::latexmk::LatexmkRunner;
use infrastructure::process::Supervisor;
use infrastructure::snapshot::{OperationLocks, SnapshotStore};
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

fn pid() -> ProjectId {
    ProjectId::parse("0d6b8f4e-2c1a-4f3b-9e5d-7a8b9c0d1e2f").unwrap()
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

struct NoRepo;
impl BuildRepository for NoRepo {
    fn insert(&self, _: &BuildRecord) -> Result<(), AppErrorKind> {
        Ok(())
    }
    fn update(
        &self,
        _: &str,
        _: Status,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<(), AppErrorKind> {
        Ok(())
    }
    fn set_manifest_key(&self, _: &str, _: Option<&str>) -> Result<(), AppErrorKind> {
        Ok(())
    }
}

/// One fixture copied into a temp Project with its own temp cache.
struct Bench {
    tmp: tempfile::TempDir,
    texbin: PathBuf,
    tools: Vec<(&'static str, ToolState)>,
    runner: Arc<LatexmkRunner>,
    executor: SnapshotExecutor,
}

impl Bench {
    async fn new(fixture: &str) -> Option<Self> {
        let texbin = texbin()?;
        let tmp = tempfile::tempdir().unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(fixture);
        copy_dir(&src, &tmp.path().join("project"));
        let runner = Arc::new(LatexmkRunner::new(Arc::new(Supervisor)));
        let store = Arc::new(SnapshotStore::new(
            tmp.path().join("cache"),
            Arc::new(OperationLocks::default()),
        ));
        let executor = SnapshotExecutor::new(store, runner.clone(), Arc::new(NoRepo));
        let tools = application::toolchain::detect(&Supervisor, &texbin).await;
        Some(Self {
            tmp,
            texbin,
            tools,
            runner,
            executor,
        })
    }

    fn tool(&self, name: &str) -> &ToolState {
        &self.tools.iter().find(|(n, _)| *n == name).unwrap().1
    }

    fn version(&self, name: &str) -> Option<String> {
        match self.tool(name) {
            ToolState::Ready { version } => Some(version.clone()),
            _ => None,
        }
    }

    fn project(&self) -> PathBuf {
        self.tmp.path().join("project")
    }

    fn plan(&self, main: &str, engine: Engine, shell_escape: ShellEscape) -> BuildPlan {
        BuildPlan {
            project_id: pid(),
            project_root: self.project(),
            main_document: main.into(),
            active_path: None,
            engine,
            shell_escape,
            timeout: Duration::from_secs(300),
            clean: false,
            toolchain: BuildToolchain {
                texbin: self.texbin.clone(),
                versions: ToolVersions {
                    latexmk: self.version("latexmk"),
                    engine: self.version(engine.as_str()),
                },
            },
        }
    }

    async fn build(&self, id: &str, plan: BuildPlan) -> Outcome {
        self.build_with(id, plan, Cancel::default()).await
    }

    async fn build_with(&self, id: &str, plan: BuildPlan, cancel: Cancel) -> Outcome {
        let engine = plan.engine;
        let started = Instant::now();
        let job = BuildJob {
            build_id: id.into(),
            trigger: Trigger::Manual,
            plan,
        };
        let out = self.executor.execute(job, cancel, Arc::new(|_| {})).await;
        println!(
            "PROBE {id} {}: {out:?} in {} ms",
            engine.as_str(),
            started.elapsed().as_millis()
        );
        if out != Outcome::Succeeded {
            let tail: Vec<String> = self
                .stdout(id)
                .lines()
                .rev()
                .take(15)
                .map(str::to_owned)
                .collect();
            eprintln!(
                "--- {id} (last lines) ---\n{}",
                tail.into_iter().rev().collect::<Vec<_>>().join("\n")
            );
        }
        out
    }

    fn stdout(&self, id: &str) -> String {
        self.runner
            .logs()
            .get(id)
            .map(|l| {
                l.text(application::ports::OutputChannel::Stdout)
                    + &l.text(application::ports::OutputChannel::Stderr)
            })
            .unwrap_or_default()
    }

    fn src(&self) -> PathBuf {
        let main = self
            .tmp
            .path()
            .join("cache/projects")
            .join(pid().as_str())
            .join("main");
        let key = std::fs::read_dir(&main)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        key.join("src")
    }

    fn out(&self) -> PathBuf {
        self.src().join("_latex-editor-out")
    }

    fn artifacts(&self) -> PathBuf {
        self.tmp
            .path()
            .join("cache/projects")
            .join(pid().as_str())
            .join("artifacts")
    }

    /// Every file under the temp directory whose name ends with `suffix`.
    fn find(&self, suffix: &str) -> Vec<PathBuf> {
        fn walk(d: &Path, suffix: &str, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    walk(&p, suffix, out);
                } else if p.to_string_lossy().ends_with(suffix) {
                    out.push(p);
                }
            }
        }
        let mut out = Vec::new();
        walk(self.tmp.path(), suffix, &mut out);
        out
    }
}

/// Restricted shell-escape as the Trust model grants it: Trust, then the
/// second confirmation. Without the confirmation the plan stays `off`.
fn shell_escape_after(events: &[TrustEvent]) -> Result<ShellEscape, TrustDenied> {
    let mut t = Trust::Untrusted;
    for e in events {
        t = t.apply(*e)?;
    }
    Ok(t.capabilities().shell_escape.unwrap_or(ShellEscape::Off))
}

#[tokio::test]
async fn multi_file_with_bibtex_builds_a_pdf_and_synctex() {
    let Some(b) = Bench::new("multi-file").await else {
        return;
    };
    let out = b
        .build("b1", b.plan("main.tex", Engine::Pdflatex, ShellEscape::Off))
        .await;
    assert_eq!(out, Outcome::Succeeded);
    assert!(b.out().join("main.pdf").is_file());
    assert!(b.out().join("main.synctex.gz").is_file(), "SyncTeX missing");
    assert!(b.stdout("b1").contains("bibtex"), "latexmk ran BibTeX");
    assert!(b.out().join("main.bbl").is_file());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(b.artifacts().join("b1/manifest.json")).unwrap())
            .unwrap();
    println!("PROBE manifest tools: {}", manifest["tools"]);
    assert!(
        manifest["tools"]["latexmk"]
            .as_str()
            .is_some_and(|v| v.contains("Latexmk"))
    );
    assert!(
        manifest["tools"]["engine"]
            .as_str()
            .is_some_and(|v| v.contains("pdfTeX"))
    );
    // Nothing was written into the Project Folder.
    assert!(!b.project().join("_latex-editor-out").exists());
    assert!(!b.project().join("main.aux").exists());
}

#[tokio::test]
async fn the_unicode_fixture_builds_with_xelatex_and_lualatex() {
    let Some(b) = Bench::new("unicode").await else {
        return;
    };
    for (i, engine) in [Engine::Xelatex, Engine::Lualatex].into_iter().enumerate() {
        if !matches!(b.tool(engine.as_str()), ToolState::Ready { .. }) {
            println!(
                "PROBE {} not ready: {:?}",
                engine.as_str(),
                b.tool(engine.as_str())
            );
            continue;
        }
        let out = b
            .build(
                &format!("u{i}"),
                b.plan("main.tex", engine, ShellEscape::Off),
            )
            .await;
        assert_eq!(out, Outcome::Succeeded, "{}", engine.as_str());
        assert!(b.out().join("main.pdf").is_file());
    }
}

#[tokio::test]
async fn biber_builds_where_valid_and_fails_clearly_where_not() {
    let Some(b) = Bench::new("biber").await else {
        return;
    };
    let out = b
        .build("b1", b.plan("main.tex", Engine::Pdflatex, ShellEscape::Off))
        .await;
    match b.tool("biber") {
        ToolState::Ready { .. } => assert_eq!(out, Outcome::Succeeded),
        ToolState::Missing => assert_eq!(out, Outcome::tool_failed("TOOL_MISSING", "biber")),
        ToolState::Invalid { reason } => {
            // TeX Live 2026's universal biber on macOS 27 (M0-03 finding 2).
            println!("PROBE biber invalid here: {reason}");
            assert_eq!(out, Outcome::tool_failed("TOOL_FAILED", "biber"));
        }
    }
}

#[tokio::test]
async fn a_latexmkrc_is_never_run() {
    let Some(b) = Bench::new("malicious-rc").await else {
        return;
    };
    assert!(b.project().join(".latexmkrc").is_file());
    let out = b
        .build("b1", b.plan("main.tex", Engine::Pdflatex, ShellEscape::Off))
        .await;
    assert_eq!(
        out,
        Outcome::Succeeded,
        "built with the real engine, not the hijacked one"
    );
    assert!(
        b.src().join(".latexmkrc").is_file(),
        "copied, but never read"
    );
    assert_eq!(b.find("latexmkrc-executed.marker"), Vec::<PathBuf>::new());
    assert_eq!(b.find("engine-hijacked.marker"), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn shell_escape_is_off_by_default_and_restricted_only_after_confirmation() {
    let Some(b) = Bench::new("shell-escape").await else {
        return;
    };
    // Trust alone, or an unconfirmed request, leaves it off.
    assert_eq!(
        shell_escape_after(&[TrustEvent::Grant]),
        Ok(ShellEscape::Off)
    );
    assert_eq!(
        shell_escape_after(&[
            TrustEvent::Grant,
            TrustEvent::EnableRestrictedShellEscape { confirmed: false }
        ]),
        Err(TrustDenied::NeedsConfirmation)
    );
    let restricted = shell_escape_after(&[
        TrustEvent::Grant,
        TrustEvent::EnableRestrictedShellEscape { confirmed: true },
    ])
    .unwrap();
    assert_eq!(restricted, ShellEscape::Restricted);

    let log = |b: &Bench| std::fs::read_to_string(b.out().join("main.log")).unwrap_or_default();
    let out = b
        .build(
            "off",
            b.plan("main.tex", Engine::Pdflatex, ShellEscape::Off),
        )
        .await;
    assert_eq!(
        out,
        Outcome::Succeeded,
        "\\write18 is refused, the document still builds"
    );
    assert!(log(&b).contains("runsystem(touch shell-escape-executed.marker)...disabled."));
    let out = b
        .build(
            "restricted",
            b.plan("main.tex", Engine::Pdflatex, restricted),
        )
        .await;
    assert_eq!(out, Outcome::Succeeded);
    assert!(
        log(&b).contains("disabled (restricted)"),
        "touch is not on TeX Live's restricted list"
    );
    assert_eq!(
        b.find("shell-escape-executed.marker"),
        Vec::<PathBuf>::new()
    );
}

#[tokio::test]
async fn minted_fails_with_escape_off_and_builds_restricted() {
    let Some(b) = Bench::new("minted").await else {
        return;
    };
    let out = b
        .build(
            "off",
            b.plan("main.tex", Engine::Pdflatex, ShellEscape::Off),
        )
        .await;
    assert_eq!(out, Outcome::failed("TOOL_FAILED"));
    assert!(
        !b.artifacts().join("off").exists(),
        "a failed Build keeps no manifest"
    );
    let restricted = shell_escape_after(&[
        TrustEvent::Grant,
        TrustEvent::EnableRestrictedShellEscape { confirmed: true },
    ])
    .unwrap();
    let out = b
        .build(
            "restricted",
            b.plan("main.tex", Engine::Pdflatex, restricted),
        )
        .await;
    assert_eq!(
        out,
        Outcome::Succeeded,
        "minted v3 runs latexminted from the restricted list"
    );
}

#[tokio::test]
async fn canceling_a_real_build_stops_latexmk_and_the_engine() {
    let Some(b) = Bench::new("minimal").await else {
        return;
    };
    // A unique name, to find this Build's processes by their command line.
    let main = format!("loop-{}.tex", std::process::id());
    std::fs::write(
        b.project().join(&main),
        "\\documentclass{article}\\begin{document}\\def\\x{\\x}\\x\\end{document}\n",
    )
    .unwrap();
    let running = || {
        let ps = std::process::Command::new("/bin/ps")
            .args(["-axo", "stat=,command="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&ps.stdout)
            .lines()
            .filter(|l| l.contains(&main) && !l.trim_start().starts_with('Z'))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let cancel = Cancel::default();
    let plan = b.plan(&main, Engine::Pdflatex, ShellEscape::Off);
    let watch = async {
        for _ in 0..200 {
            if running()
                .iter()
                .any(|l| l.contains("pdflatex") || l.contains("pdftex"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        println!("PROBE running before cancel: {:?}", running());
        cancel.cancel();
    };
    let (out, ()) = tokio::join!(b.build_with("loop", plan, cancel.clone()), watch);
    assert_eq!(out, Outcome::Canceled);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        running(),
        Vec::<String>::new(),
        "latexmk or the engine survived"
    );
}

// ---- M4-03 review: unsafe names, stale PDFs ----

/// The request gate over this Bench: trusted, the given Main Document, the
/// detected tools.
struct Gate<'a> {
    bench: &'a Bench,
    main: String,
}

impl application::ports::TrustRepository for Gate<'_> {
    fn get(&self, _: &ProjectId) -> Result<Option<Trust>, AppErrorKind> {
        Ok(Some(Trust::Trusted {
            restricted_shell_escape: false,
        }))
    }
    fn set(&self, _: &ProjectId, _: Trust) -> Result<(), AppErrorKind> {
        Ok(())
    }
}
impl application::ports::MainDocumentRepository for Gate<'_> {
    fn get(&self, _: &ProjectId) -> Result<Option<String>, AppErrorKind> {
        Ok(Some(self.main.clone()))
    }
    fn set(&self, _: &ProjectId, _: Option<&str>) -> Result<(), AppErrorKind> {
        Ok(())
    }
}
impl application::ports::ProjectSettingsRepository for Gate<'_> {
    fn get(&self, _: &ProjectId) -> Result<domain::build::BuildSettings, AppErrorKind> {
        Ok(domain::build::BuildSettings::default())
    }
    fn set(&self, _: &ProjectId, _: &domain::build::BuildSettings) -> Result<(), AppErrorKind> {
        Ok(())
    }
}
impl application::ports::ToolReadiness for Gate<'_> {
    fn texbin(&self) -> Option<PathBuf> {
        Some(self.bench.texbin.clone())
    }
    fn state(&self, tool: &str) -> ToolState {
        self.bench.tool(tool).clone()
    }
}

impl Bench {
    fn gate(&self, main: &str) -> Result<BuildPlan, application::build::RequestError> {
        let g = Gate {
            bench: self,
            main: main.to_owned(),
        };
        let folders = infrastructure::folders::DiskFolders;
        let deps = application::build::RequestDeps {
            trust: &g,
            main_doc: &g,
            settings: &g,
            folders: &folders,
            sources: &folders,
            tools: &g,
            executor_available: true,
        };
        match application::build::prepare(&deps, &pid(), &self.project(), Trigger::Manual, None)? {
            application::build::Gate::Ready { plan, .. } => Ok(plan),
            application::build::Gate::Ignored => panic!("ignored"),
        }
    }
}

#[tokio::test]
async fn a_main_document_name_with_a_backtick_never_reaches_latexmk() {
    let Some(b) = Bench::new("minimal").await else {
        return;
    };
    let name = "b`touch PWNED`.tex";
    std::fs::copy(b.project().join("main.tex"), b.project().join(name)).unwrap();
    // The gate refuses it: nothing is planned, so nothing can run.
    assert_eq!(
        b.gate(name),
        Err(application::build::RequestError::UnsafeMainDocument {
            path: name.into(),
            reason: application::latexmk::UnsafeName::Character('`'),
        })
    );
    // A plan made some other way is refused again by the runner, before
    // spawning latexmk (which would hand the name to `sh`).
    let mut plan = b.gate("main.tex").unwrap();
    plan.main_document = name.into();
    assert_eq!(
        b.build("unsafe", plan).await,
        Outcome::failed("INVALID_ARGUMENT")
    );
    assert!(
        b.runner.logs().get("unsafe").is_none(),
        "latexmk never started"
    );
    assert_eq!(b.find("PWNED"), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_name_with_spaces_accents_and_parentheses_builds() {
    let Some(b) = Bench::new("minimal").await else {
        return;
    };
    let name = "mi tésis (v2).tex";
    std::fs::copy(b.project().join("main.tex"), b.project().join(name)).unwrap();
    let plan = b.gate(name).unwrap();
    assert_eq!(b.build("b1", plan).await, Outcome::Succeeded);
    assert!(b.out().join("mi tésis (v2).pdf").is_file());
    assert!(b.out().join("mi tésis (v2).synctex.gz").is_file());
}

#[tokio::test]
async fn the_previous_pdf_never_passes_for_a_failed_or_up_to_date_build() {
    let Some(b) = Bench::new("minimal").await else {
        return;
    };
    let main = b.project().join("main.tex");
    let good = std::fs::read_to_string(&main).unwrap();
    let plan = || b.plan("main.tex", Engine::Pdflatex, ShellEscape::Off);
    assert_eq!(b.build("good", plan()).await, Outcome::Succeeded);
    // A document with no pages: latexmk exits 12 and would leave the old PDF.
    std::fs::write(
        &main,
        "\\documentclass{article}\\begin{document}\\end{document}\n",
    )
    .unwrap();
    assert_eq!(
        b.build("empty", plan()).await,
        Outcome::failed("TOOL_FAILED")
    );
    assert!(!b.out().join("main.pdf").exists(), "the old PDF is gone");
    // No edit: latexmk would call the old PDF up-to-date and exit 0.
    assert_ne!(b.build("again", plan()).await, Outcome::Succeeded);
    assert!(!b.out().join("main.pdf").exists());
    // Fixed: a real PDF again, and an unchanged rerun still succeeds.
    std::fs::write(&main, good).unwrap();
    assert_eq!(b.build("fixed", plan()).await, Outcome::Succeeded);
    assert_eq!(b.build("unchanged", plan()).await, Outcome::Succeeded);
    assert!(b.out().join("main.pdf").is_file());
    // XeLaTeX remakes only the PDF from its .xdv; the SyncTeX file stays.
    let x = || b.plan("main.tex", Engine::Xelatex, ShellEscape::Off);
    if matches!(b.tool("xelatex"), ToolState::Ready { .. }) {
        assert_eq!(b.build("x1", x()).await, Outcome::Succeeded);
        assert_eq!(b.build("x2", x()).await, Outcome::Succeeded);
        assert!(b.out().join("main.pdf").is_file());
        assert!(b.out().join("main.synctex.gz").is_file());
    }
}

/// M4-04 against real TeX: the `build-error` fixture's error is located
/// through the manifest, and a missing `\input` stays unlocated (one error,
/// its `Emergency stop` merged).
#[tokio::test]
async fn build_errors_become_located_and_unlocated_diagnostics() {
    let Some(b) = Bench::new("build-error").await else {
        return;
    };
    let plan = || b.plan("main.tex", Engine::Pdflatex, ShellEscape::Off);
    assert_eq!(b.build("e1", plan()).await, Outcome::failed("TOOL_FAILED"));
    let log = b.runner.logs().get("e1").unwrap();
    let d = log.diagnostics().unwrap();
    let errors: Vec<_> = d
        .iter()
        .filter(|d| d.severity == domain::logparse::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{d:#?}");
    assert_eq!(errors[0].message, "Undefined control sequence.");
    assert_eq!(
        errors[0]
            .location
            .as_ref()
            .map(|l| (l.path.as_str(), l.line)),
        Some(("chapters/broken.tex", 3))
    );
    std::fs::write(
        b.project().join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\nHello.\n\\input{chapters/missing}\n\\end{document}\n",
    )
    .unwrap();
    assert_eq!(b.build("e2", plan()).await, Outcome::failed("TOOL_FAILED"));
    let d = b.runner.logs().get("e2").unwrap().diagnostics().unwrap();
    assert_eq!(d.len(), 1, "{d:#?}");
    assert_eq!(
        d[0].message,
        "LaTeX Error: File `chapters/missing.tex' not found."
    );
    assert_eq!(d[0].location, None, "no invented location");
    assert_eq!(
        d[0].context.as_deref(),
        Some("l.4 \\input{chapters/missing}")
    );
}
