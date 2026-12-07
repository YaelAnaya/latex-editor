//! The runner against fake TeX bin directories (no TeX needed): a Perl
//! stand-in for latexmk dumps what it was given, another one leaves a
//! `setsid()` descendant behind. Everything runs through the real snapshot
//! store and `SnapshotExecutor`, in temp directories.
#![cfg(unix)]

use super::*;
use crate::build::SnapshotExecutor;
use crate::process::Supervisor;
use crate::snapshot::{OperationLocks, SnapshotStore};
use application::error::AppErrorKind;
use application::latexmk::ENV_ALLOWLIST;
use application::ports::{
    BuildExecutor, BuildPlan, BuildRecord, BuildRepository, BuildToolchain, ProcessOutcome,
    ProcessSpec, ToolVersions,
};
use domain::build::{Status, Trigger};
use domain::ids::ProjectId;
use domain::magic::Engine;
use domain::trust::ShellEscape;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn pid() -> ProjectId {
    ProjectId::parse("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d").unwrap()
}

#[derive(Default)]
struct Repo {
    manifests: Mutex<Vec<(String, Option<String>)>>,
}
impl BuildRepository for Repo {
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
    fn set_manifest_key(&self, id: &str, key: Option<&str>) -> Result<(), AppErrorKind> {
        self.manifests
            .lock()
            .unwrap()
            .push((id.into(), key.map(str::to_owned)));
        Ok(())
    }
}

/// Counts spawns on top of the real supervisor.
#[derive(Default)]
struct Counting(AtomicUsize);
impl ProcessRunner for Counting {
    fn run(
        &self,
        spec: ProcessSpec,
        cancel: Cancel,
    ) -> BoxFuture<'_, Result<ProcessOutcome, AppErrorKind>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Supervisor.run(spec, cancel)
    }
    fn run_streaming(
        &self,
        spec: ProcessSpec,
        cancel: Cancel,
        sink: Arc<dyn OutputSink>,
    ) -> BoxFuture<'_, Result<ProcessOutcome, AppErrorKind>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Supervisor.run_streaming(spec, cancel, sink)
    }
}

fn write_exe(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A temp Project, cache and TeX bin directory with a fake engine.
struct World {
    tmp: tempfile::TempDir,
    process: Arc<Counting>,
    runner: Arc<LatexmkRunner>,
    executor: SnapshotExecutor,
    locks: Arc<OperationLocks>,
}

impl World {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["project $HOME `x`", "texbin", "dump", "cache"] {
            std::fs::create_dir_all(tmp.path().join(d)).unwrap();
        }
        write_exe(&tmp.path().join("texbin/pdflatex"), "#!/bin/sh\nexit 0\n");
        let process = Arc::new(Counting::default());
        let runner = Arc::new(LatexmkRunner::new(process.clone()).with_host(HostEnv {
            home: Some("/Users/someone".into()),
            user: Some("someone".into()),
        }));
        let locks = Arc::new(OperationLocks::default());
        let store = Arc::new(SnapshotStore::new(tmp.path().join("cache"), locks.clone()));
        let executor = SnapshotExecutor::new(store, runner.clone(), Arc::new(Repo::default()));
        Self {
            tmp,
            process,
            runner,
            executor,
            locks,
        }
    }
    fn path(&self, rel: &str) -> PathBuf {
        self.tmp.path().join(rel)
    }
    fn project(&self) -> PathBuf {
        self.path("project $HOME `x`")
    }
    /// The fake latexmk; `{dump}` in the script is the dump directory.
    fn latexmk(&self, perl: &str) {
        let script = perl.replace("{dump}", &self.path("dump").to_string_lossy());
        write_exe(&self.path("texbin/latexmk"), &script);
    }
    fn plan(&self, main: &str, timeout: Duration) -> BuildPlan {
        BuildPlan {
            project_id: pid(),
            project_root: self.project(),
            main_document: main.into(),
            active_path: None,
            engine: Engine::Pdflatex,
            shell_escape: ShellEscape::Off,
            timeout,
            clean: false,
            toolchain: BuildToolchain {
                texbin: self.path("texbin"),
                versions: ToolVersions {
                    latexmk: Some("Latexmk 4.88".into()),
                    engine: Some("pdfTeX 1.40.29".into()),
                },
            },
        }
    }
    fn artifacts(&self) -> PathBuf {
        self.path("cache/projects")
            .join(pid().as_str())
            .join("artifacts")
    }
    async fn build(&self, id: &str, plan: BuildPlan, cancel: Cancel) -> Outcome {
        let job = BuildJob {
            build_id: id.into(),
            trigger: Trigger::Manual,
            plan,
        };
        self.executor.execute(job, cancel, Arc::new(|_| {})).await
    }
}

const DUMP: &str = r#"#!/usr/bin/perl
use strict;
use Cwd;
open(my $e, '>', '{dump}/env.txt') or die; print $e "$_=$ENV{$_}\n" for sort keys %ENV; close $e;
open(my $a, '>', '{dump}/argv.txt') or die; print $a "$_\n" for @ARGV; close $a;
open(my $c, '>', '{dump}/cwd.txt') or die; print $c getcwd(); close $c;
mkdir '_latex-editor-out';
my ($job) = $ARGV[-1] =~ m{([^/]+)\.tex$};
open(my $p, '>', "_latex-editor-out/$job.pdf") or die; print $p "%PDF-1.5\n"; close $p;
print "Latexmk: fake run of $job\n";
print STDERR "fake stderr\n";
exit 0;
"#;

#[tokio::test]
async fn a_fake_latexmk_sees_only_the_allowlist_and_a_closed_argv() {
    let w = World::new();
    w.latexmk(DUMP);
    let project = w.project();
    std::fs::create_dir_all(project.join("tesis")).unwrap();
    std::fs::write(
        project.join("tesis/mi tésis (v2).tex"),
        "\\documentclass{article}",
    )
    .unwrap();
    std::fs::write(project.join(".latexmkrc"), "system('touch rc.marker');").unwrap();
    let mut plan = w.plan("tesis/mi tésis (v2).tex", Duration::from_secs(30));
    plan.shell_escape = ShellEscape::Restricted;
    let out = w.build("b1", plan, Cancel::default()).await;
    assert_eq!(out, Outcome::Succeeded);

    let env = std::fs::read_to_string(w.path("dump/env.txt")).unwrap();
    let vars: Vec<(&str, &str)> = env.lines().filter_map(|l| l.split_once('=')).collect();
    let mut keys: Vec<&str> = vars.iter().map(|(k, _)| *k).collect();
    let mut allowed = ENV_ALLOWLIST.to_vec();
    keys.sort_unstable();
    allowed.sort_unstable();
    assert_eq!(keys, allowed, "exactly the allowlist reaches latexmk");
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if !ENV_ALLOWLIST.contains(&k.as_ref()) {
            assert!(!keys.contains(&k.as_ref()), "{k} leaked from the session");
        }
    }
    let get = |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
    let texbin = w.path("texbin");
    assert_eq!(
        get("PATH"),
        Some(format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", texbin.display()).as_str())
    );
    assert_eq!(get("HOME"), Some("/Users/someone"));
    assert_eq!(get("openout_any"), Some("p"));
    assert_eq!(get("shell_escape"), Some("p"), "restricted");

    let argv = std::fs::read_to_string(w.path("dump/argv.txt")).unwrap();
    let argv: Vec<&str> = argv.lines().collect();
    assert_eq!(
        argv,
        [
            "-norc",
            "-pdf",
            "-synctex=1",
            "-interaction=nonstopmode",
            "-file-line-error",
            "-halt-on-error",
            "-outdir=_latex-editor-out",
            "-latexoption=-shell-restricted",
            "-cd",
            "mi tésis (v2).tex",
        ],
        "the Main Document's file name is the only Project value"
    );
    let project_name = project.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        !argv
            .iter()
            .chain(vars.iter().map(|(_, v)| v))
            .any(|v| v.contains(&project_name)),
        "the Project Folder's name reaches neither argv nor the environment"
    );
    let cwd = std::fs::read_to_string(w.path("dump/cwd.txt")).unwrap();
    assert!(
        cwd.ends_with("/src/tesis") && cwd.contains("/cache/projects/"),
        "runs in the Main Document's snapshot directory: {cwd}"
    );
    assert!(!Path::new(&cwd).join("rc.marker").exists());

    let log = w.runner.logs().get("b1").unwrap();
    assert_eq!(
        log.text(OutputChannel::Stdout),
        "Latexmk: fake run of mi tésis (v2)\n"
    );
    assert_eq!(log.text(OutputChannel::Stderr), "fake stderr\n");
    assert!(!log.truncated());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(w.artifacts().join("b1/manifest.json")).unwrap())
            .unwrap();
    assert_eq!(
        manifest["tools"],
        serde_json::json!({ "latexmk": "Latexmk 4.88", "engine": "pdfTeX 1.40.29" })
    );
}

#[tokio::test]
async fn a_missing_tool_fails_before_anything_is_spawned() {
    let w = World::new();
    std::fs::write(w.project().join("main.tex"), "\\documentclass{article}").unwrap();
    // No latexmk at all.
    let out = w
        .build(
            "b1",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(out, Outcome::tool_failed("TOOL_MISSING", "latexmk"));
    // The `missing-tool` fixture: latexmk answers, xelatex is absent. It is
    // only looked at, never written to or run.
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/missing-tool/texbin")
        .canonicalize()
        .unwrap();
    let mut plan = w.plan("main.tex", Duration::from_secs(30));
    plan.toolchain.texbin = fixture;
    plan.engine = Engine::Xelatex;
    let out = w.build("b2", plan, Cancel::default()).await;
    assert_eq!(out, Outcome::tool_failed("TOOL_MISSING", "xelatex"));
    // Present but not executable is not a tool either.
    std::fs::write(w.path("texbin/latexmk"), "#!/bin/sh\n").unwrap();
    let out = w
        .build(
            "b3",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(out, Outcome::tool_failed("TOOL_MISSING", "latexmk"));
    assert_eq!(w.process.0.load(Ordering::SeqCst), 0, "nothing was spawned");
    assert!(
        !w.artifacts().join("b2").exists(),
        "the manifest was discarded"
    );
}

#[tokio::test]
async fn a_failing_helper_is_named_and_document_errors_are_not() {
    let w = World::new();
    std::fs::write(w.project().join("main.tex"), "\\documentclass{article}").unwrap();
    w.latexmk(
        "#!/usr/bin/perl\nprint \"Latexmk: Error return from 'biber _latex-editor-out/main'\\n\"; exit 12;\n",
    );
    let out = w
        .build(
            "b1",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(
        out,
        Outcome::tool_failed("TOOL_MISSING", "biber"),
        "no biber in the TeX bin directory"
    );
    write_exe(&w.path("texbin/biber"), "#!/bin/sh\nexit 1\n");
    let out = w
        .build(
            "b2",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(out, Outcome::tool_failed("TOOL_FAILED", "biber"));
    w.latexmk(
        "#!/usr/bin/perl\nprint \"./main.tex:3: Undefined control sequence.\\n\"; exit 12;\n",
    );
    let out = w
        .build(
            "b3",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(out, Outcome::failed("TOOL_FAILED"));
    // No engine log: the diagnostics come from the captured output (M4-04).
    let d = w.runner.logs().get("b3").unwrap().diagnostics().unwrap();
    assert_eq!(
        d.iter()
            .map(|d| (
                d.message.as_str(),
                d.location.as_ref().map(|l| (l.path.as_str(), l.line))
            ))
            .collect::<Vec<_>>(),
        vec![("Undefined control sequence.", Some(("main.tex", 3)))]
    );
    // Exit 0 without a PDF is not a result, even with the previous Build's
    // PDF still in the output directory: it is removed before latexmk runs.
    w.latexmk(DUMP);
    let out = w
        .build(
            "b4-ok",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(out, Outcome::Succeeded);
    w.latexmk("#!/usr/bin/perl\nexit 0;\n");
    let out = w
        .build(
            "b4",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(out, Outcome::failed("ARTIFACT_INVALID"));
}

/// The fake latexmk forks a `setsid()` child; both ignore SIGTERM and append
/// their pids to `{dump}/pids`, then sleep.
const SETSID: &str = r#"#!/usr/bin/perl
use POSIX;
$SIG{TERM} = 'IGNORE';
my $child = fork();
if ($child == 0) {
    setsid();
    open(F, '>>', '{dump}/pids'); print F "$$\n"; close F;
    sleep 60;
    exit 0;
}
open(F, '>>', '{dump}/pids'); print F "$$\n"; close F;
print "Latexmk: compiling forever\n";
sleep 60;
"#;

/// A live process (a zombie waiting to be reaped is not).
fn alive(pid: &str) -> bool {
    std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            let s = s.trim();
            !s.is_empty() && !s.starts_with('Z')
        })
        .unwrap_or(false)
}

async fn pids(w: &World) -> Vec<String> {
    for _ in 0..400 {
        if let Ok(s) = std::fs::read_to_string(w.path("dump/pids")) {
            let v: Vec<String> = s.lines().map(str::to_owned).collect();
            if v.len() >= 2 {
                return v;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the fake latexmk did not start");
}

async fn gone(pids: &[String]) -> bool {
    for _ in 0..40 {
        if pids.iter().all(|p| !alive(p)) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn kill_leftovers(pids: &[String]) {
    for p in pids {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-9", p])
            .status();
    }
}

/// A previous Artifact the new Build must leave alone.
fn previous_artifact(w: &World) -> PathBuf {
    let old = w.artifacts().join("old");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("main.pdf"), "%PDF-1.5 previous").unwrap();
    old
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_stops_the_tree_including_a_setsid_descendant() {
    let w = World::new();
    std::fs::write(w.project().join("main.tex"), "\\documentclass{article}").unwrap();
    w.latexmk(SETSID);
    let old = previous_artifact(&w);
    let cancel = Cancel::default();
    let plan = w.plan("main.tex", Duration::from_secs(120));
    let build = {
        let c = cancel.clone();
        let w = &w;
        async move { w.build("b1", plan, c).await }
    };
    let watch = async {
        let pids = pids(&w).await;
        assert!(pids.iter().all(|p| alive(p)));
        // While it compiles nothing is locked: the Project can be edited and saved.
        assert!(
            !w.locks.is_held(pid().as_str()),
            "no lock held while compiling"
        );
        std::fs::write(
            w.project().join("main.tex"),
            "\\documentclass{article} % edited",
        )
        .unwrap();
        cancel.cancel();
        pids
    };
    let (out, pids) = tokio::join!(build, watch);
    let stopped = gone(&pids).await;
    if !stopped {
        kill_leftovers(&pids);
    }
    assert_eq!(out, Outcome::Canceled);
    assert!(
        stopped,
        "a process of the tree survived the cancel: {pids:?}"
    );
    assert!(
        !w.artifacts().join("b1").exists(),
        "no Artifact, no manifest"
    );
    assert_eq!(
        std::fs::read_to_string(old.join("main.pdf")).unwrap(),
        "%PDF-1.5 previous"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_stops_the_tree_including_a_setsid_descendant() {
    let w = World::new();
    std::fs::write(w.project().join("main.tex"), "\\documentclass{article}").unwrap();
    w.latexmk(SETSID);
    let old = previous_artifact(&w);
    let plan = w.plan("main.tex", Duration::from_millis(1500));
    let (out, pids) = tokio::join!(w.build("b1", plan, Cancel::default()), pids(&w));
    let stopped = gone(&pids).await;
    if !stopped {
        kill_leftovers(&pids);
    }
    assert_eq!(out, Outcome::failed("TIMEOUT"));
    assert!(
        stopped,
        "a process of the tree survived the timeout: {pids:?}"
    );
    assert!(!w.artifacts().join("b1").exists());
    assert_eq!(
        std::fs::read_to_string(old.join("main.pdf")).unwrap(),
        "%PDF-1.5 previous"
    );
}

#[test]
fn logs_keep_raw_chunks_per_channel_and_only_the_recent_builds() {
    let logs = BuildLogs::default();
    let a = logs.start("a");
    a.chunk(OutputChannel::Stdout, b"ab");
    a.chunk(OutputChannel::Stderr, b"\xff");
    a.chunk(OutputChannel::Stdout, b"c");
    assert_eq!(
        a.chunks()
            .iter()
            .map(|c| (c.channel, c.offset))
            .collect::<Vec<_>>(),
        [
            (OutputChannel::Stdout, 0),
            (OutputChannel::Stderr, 0),
            (OutputChannel::Stdout, 2)
        ]
    );
    assert_eq!(a.text(OutputChannel::Stdout), "abc");
    assert_eq!(a.text(OutputChannel::Stderr), "\u{fffd}");
    for i in 0..KEEP_LOGS {
        logs.start(&format!("n{i}"));
    }
    assert!(logs.get("a").is_none(), "the oldest log is dropped");
    assert!(logs.get(&format!("n{}", KEEP_LOGS - 1)).is_some());
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = find_file(&p, name) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

/// Writes the recorded `build-error` engine log and fails like latexmk does.
const ENGINE_LOG: &str = r#"#!/usr/bin/perl
mkdir '_latex-editor-out';
open(my $s, '<', '{fixture}') or die; local $/; my $log = <$s>; close $s;
open(my $l, '>', '_latex-editor-out/main.log') or die; print $l $log; close $l;
print "Latexmk: Errors, so I did not complete making targets\n";
exit 12;
"#;

#[tokio::test]
async fn diagnostics_come_from_the_engine_log_and_the_log_is_finished() {
    let w = World::new();
    std::fs::create_dir_all(w.project().join("chapters")).unwrap();
    std::fs::write(w.project().join("main.tex"), "\\documentclass{article}").unwrap();
    std::fs::write(w.project().join("chapters/broken.tex"), "x").unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/logs/file-line-error.log")
        .canonicalize()
        .unwrap();
    w.latexmk(&ENGINE_LOG.replace("{fixture}", &fixture.to_string_lossy()));
    let out = w
        .build(
            "b1",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(out, Outcome::failed("TOOL_FAILED"));
    let log = w.runner.logs().get("b1").unwrap();
    assert!(log.is_finished());
    let d = log.diagnostics().unwrap();
    assert_eq!(d.len(), 1, "{d:#?}");
    assert_eq!(
        d[0].location.as_ref().map(|l| (l.path.as_str(), l.line)),
        Some(("chapters/broken.tex", 3))
    );
    // latexmk fails before the engine runs again: the `.log` left in the
    // persistent output directory is the previous run's and is not used.
    let engine_log = find_file(&w.path("cache"), "main.log").expect("the engine log");
    std::fs::File::options()
        .write(true)
        .open(&engine_log)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
        .unwrap();
    w.latexmk(
        "#!/usr/bin/perl\nprint \"./main.tex:1: Only this run.\\nLatexmk: Errors, so I did not complete making targets\\n\"; exit 12;\n",
    );
    let out = w
        .build(
            "b1b",
            w.plan("main.tex", Duration::from_secs(30)),
            Cancel::default(),
        )
        .await;
    assert_eq!(out, Outcome::failed("TOOL_FAILED"));
    let d = w.runner.logs().get("b1b").unwrap().diagnostics().unwrap();
    assert_eq!(
        d.iter()
            .map(|d| (d.message.as_str(), d.location.as_ref().map(|l| l.line)))
            .collect::<Vec<_>>(),
        vec![("Only this run.", Some(1))],
        "not the stale chapters/broken.tex error"
    );
    // A canceled Build has no diagnostics (its output is partial) but its log ends.
    w.latexmk(SETSID);
    let cancel = Cancel::default();
    let (out, pids) = tokio::join!(
        w.build(
            "b2",
            w.plan("main.tex", Duration::from_secs(120)),
            cancel.clone()
        ),
        async {
            let p = pids(&w).await;
            cancel.cancel();
            p
        }
    );
    if !gone(&pids).await {
        kill_leftovers(&pids);
    }
    assert_eq!(out, Outcome::Canceled);
    let log = w.runner.logs().get("b2").unwrap();
    assert!(log.is_finished() && log.diagnostics().is_none());
}

#[test]
fn the_runner_is_available_on_posix() {
    assert!(LatexmkRunner::new(Arc::new(Supervisor)).available());
}

#[tokio::test]
async fn an_unsafe_main_document_name_is_refused_before_anything_is_spawned() {
    let w = World::new();
    w.latexmk(DUMP);
    for name in ["b`touch PWNED`.tex", "-jobname=pwned.tex", "c\"x\".tex"] {
        std::fs::write(w.project().join(name), "\\documentclass{article}").unwrap();
        let out = w
            .build(
                "b1",
                w.plan(name, Duration::from_secs(30)),
                Cancel::default(),
            )
            .await;
        assert_eq!(out, Outcome::failed("INVALID_ARGUMENT"), "{name}");
    }
    assert_eq!(w.process.0.load(Ordering::SeqCst), 0, "nothing was spawned");
    assert!(!w.path("dump/argv.txt").exists());
}
