//! Integration tests against a real TeX Live installation (/Library/TeX/texbin).
//! Lines starting with `PROBE` are evidence for FINDINGS.md.

use build_runner::{build, BuildRequest, BuildResult, Engine, ShellEscape, Toolchain};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::oneshot;

fn toolchain() -> Toolchain {
    let texbin = PathBuf::from(std::env::var("TEXBIN").unwrap_or_else(|_| "/Library/TeX/texbin".into()));
    assert!(texbin.join("latexmk").exists(), "TeX Live not found in {}", texbin.display());
    Toolchain { extra_path: thin_biber(&texbin).into_iter().collect(), texbin, perl_dir: PathBuf::from("/usr/bin") }
}

/// TeX Live 2026's universal biber unpacks itself with `lipo -extract_family
/// ... -output`, which the macOS 27 lipo rejects. If `biber --version` fails,
/// extract the native slice once and put it first on PATH.
fn thin_biber(texbin: &Path) -> Option<PathBuf> {
    let ok = |p: &Path| std::process::Command::new(p).arg("--version").output().map(|o| o.status.success()).unwrap_or(false);
    if ok(&texbin.join("biber")) {
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("thin-biber");
    let thin = dir.join("biber");
    if !ok(&thin) {
        std::fs::create_dir_all(&dir).unwrap();
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" };
        let tmp = dir.join(format!("biber.{}.tmp", std::process::id()));
        let st = std::process::Command::new("/usr/bin/lipo").arg(texbin.join("biber")).args(["-thin", arch, "-o"]).arg(&tmp).status().unwrap();
        assert!(st.success(), "lipo -thin failed");
        std::fs::rename(&tmp, &thin).unwrap();
    }
    println!("PROBE biber: universal binary fails to self-extract; using thin {} slice", if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" });
    Some(dir)
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures").join(name)
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy_dir(&e.path(), &to) } else { std::fs::copy(e.path(), to).unwrap(); }
    }
}

struct Ws {
    tmp: tempfile::TempDir,
    n: u32,
}

impl Ws {
    fn new() -> Self {
        Ws { tmp: tempfile::tempdir().unwrap(), n: 0 }
    }
    fn project(&self) -> PathBuf {
        self.tmp.path().join("project")
    }
    fn from_fixture(name: &str) -> Self {
        let ws = Self::new();
        copy_dir(&fixture(name), &ws.project());
        ws
    }
    fn req(&mut self, main: &str, engine: Engine) -> BuildRequest {
        self.n += 1;
        BuildRequest {
            project: self.project(),
            build_dir: self.tmp.path().join("cache/build"),
            artifacts_dir: self.tmp.path().join("cache/artifacts"),
            build_id: format!("build-{}", self.n),
            main: main.into(),
            engine,
            shell_escape: ShellEscape::Off,
            timeout: Duration::from_secs(180),
            cd_to_main: false,
        }
    }
    fn src(&self) -> PathBuf {
        self.tmp.path().join("cache/build/src")
    }
}

async fn run(req: &BuildRequest) -> BuildResult {
    let (_tx, rx) = oneshot::channel();
    let r = build(&toolchain(), req, rx).await.expect("build");
    if r.status != "succeeded" {
        eprintln!("--- {} {} ---\n{}", req.main, r.status, r.output.lines().rev().take(25).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
    }
    r
}

fn errors(r: &BuildResult) -> Vec<String> {
    r.diagnostics.iter().filter(|d| d.severity == build_runner::logparse::Severity::Error)
        .map(|d| format!("{}:{}: {}", d.file.clone().unwrap_or_default(), d.line.map(|l| l.to_string()).unwrap_or_default(), d.message)).collect()
}

#[tokio::test]
async fn tool_versions() {
    let tc = toolchain();
    for (tool, flag) in [("latexmk", "-v"), ("pdflatex", "--version"), ("xelatex", "--version"), ("lualatex", "--version"), ("biber", "--version"), ("bibtex", "--version"), ("synctex", "help")] {
        let bin = tc.extra_path.iter().map(|d| d.join(tool)).find(|p| p.exists()).unwrap_or_else(|| tc.texbin.join(tool));
        let out = std::process::Command::new(bin).arg(flag).output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr)).unwrap_or_else(|e| e.to_string());
        let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_owned();
        println!("PROBE version {tool}: {line}");
    }
}

#[tokio::test]
async fn pdflatex_multi_file_with_bibtex() {
    let mut ws = Ws::from_fixture("multi-file");
    let r = run(&ws.req("main.tex", Engine::Pdflatex)).await;
    assert_eq!(r.status, "succeeded", "{:?}", errors(&r));
    let a = r.artifact.as_ref().unwrap();
    assert!(a.synctex.is_some(), "SyncTeX missing");
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(a.dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["entries"].as_array().unwrap().len(), 4);
    assert!(r.output.contains("bibtex"), "BibTeX not run by latexmk");
    println!("PROBE pdflatex+bibtex multi-file: {} ms, argv={:?}", r.duration_ms, r.argv);
}

#[tokio::test]
async fn incremental_build_reuses_aux_files() {
    let mut ws = Ws::from_fixture("multi-file");
    let cold = run(&ws.req("main.tex", Engine::Pdflatex)).await;
    assert_eq!(cold.status, "succeeded");
    let intro = ws.project().join("chapters/intro.tex");
    let text = std::fs::read_to_string(&intro).unwrap() + "\nOne more sentence.\n";
    std::fs::write(&intro, text).unwrap();
    let warm = run(&ws.req("main.tex", Engine::Pdflatex)).await;
    assert_eq!(warm.status, "succeeded");
    assert_eq!((warm.copied, warm.unchanged), (1, 3), "only the edited file is copied");
    let unchanged = run(&ws.req("main.tex", Engine::Pdflatex)).await;
    println!("PROBE incremental: cold={} ms, after 1-file edit={} ms, no change={} ms (latexmk passes in output: cold={} warm={})",
        cold.duration_ms, warm.duration_ms, unchanged.duration_ms,
        cold.output.matches("Run number").count(), warm.output.matches("Run number").count());
}

#[tokio::test]
async fn xelatex_and_lualatex_unicode() {
    for engine in [Engine::Xelatex, Engine::Lualatex] {
        let mut ws = Ws::from_fixture("unicode");
        let r = run(&ws.req("main.tex", engine)).await;
        println!("PROBE {} unicode fixture (CRLF, emoji, CJK): status={} {} ms errors={:?}", engine.as_str(), r.status, r.duration_ms, errors(&r));
        assert_eq!(r.status, "succeeded");
    }
    let mut ws = Ws::from_fixture("unicode");
    let r = run(&ws.req("main.tex", Engine::Pdflatex)).await;
    println!("PROBE pdflatex unicode fixture: status={} first errors={:?}", r.status, errors(&r).into_iter().take(2).collect::<Vec<_>>());
}

#[tokio::test]
async fn biber_fixture() {
    let mut ws = Ws::from_fixture("biber");
    let r = run(&ws.req("main.tex", Engine::Pdflatex)).await;
    assert_eq!(r.status, "succeeded", "{:?}", errors(&r));
    assert!(r.output.contains("biber"), "biber not run");
    println!("PROBE biber: succeeded in {} ms", r.duration_ms);
}

#[tokio::test]
async fn build_error_is_located_in_the_included_file() {
    let mut ws = Ws::from_fixture("build-error");
    let r = run(&ws.req("main.tex", Engine::Pdflatex)).await;
    assert_eq!(r.status, "failed");
    assert!(r.artifact.is_none());
    let d = r.diagnostics.iter().find(|d| d.message.contains("Undefined control sequence")).expect("diagnostic");
    assert_eq!((d.file.as_deref(), d.line), (Some("chapters/broken.tex"), Some(3)), "{:#?}", r.diagnostics);
    println!("PROBE build error located: {:?}", errors(&r));
}

#[tokio::test]
async fn project_latexmkrc_is_never_executed() {
    let mut ws = Ws::from_fixture("malicious-rc");
    let r = run(&ws.req("main.tex", Engine::Pdflatex)).await;
    assert_eq!(r.status, "succeeded");
    for m in ["latexmkrc-executed.marker", "engine-hijacked.marker"] {
        assert!(!ws.src().join(m).exists() && !ws.project().join(m).exists(), "{m} created: .latexmkrc ran");
    }
    println!("PROBE .latexmkrc ignored (-norc): no markers");
}

#[tokio::test]
async fn shell_escape_is_off_and_restricted_blocks_arbitrary_commands() {
    for mode in [ShellEscape::Off, ShellEscape::Restricted] {
        let mut ws = Ws::from_fixture("shell-escape");
        let mut req = ws.req("main.tex", Engine::Pdflatex);
        req.shell_escape = mode;
        let r = run(&req).await;
        let marker = ws.src().join("shell-escape-executed.marker").exists() || ws.src().join("_latex-editor-out/shell-escape-executed.marker").exists();
        let log = std::fs::read_to_string(ws.src().join("_latex-editor-out/main.log")).unwrap_or_default();
        let line = log.lines().find(|l| l.contains("runsystem")).unwrap_or("(no runsystem line)").trim().to_owned();
        println!("PROBE shell-escape {mode:?}: status={} marker={marker} log={line}", r.status);
        assert!(!marker, "\\write18 executed with {mode:?}");
    }
}

#[tokio::test]
async fn minted_v3_needs_restricted_shell_escape() {
    for mode in [ShellEscape::Off, ShellEscape::Restricted] {
        let mut ws = Ws::from_fixture("minted");
        let mut req = ws.req("main.tex", Engine::Pdflatex);
        req.shell_escape = mode;
        let r = run(&req).await;
        println!("PROBE minted {mode:?}: status={} errors={:?}", r.status, errors(&r).into_iter().take(2).collect::<Vec<_>>());
    }
}

/// TeX Live ignores `openin_any=p` for reads, so this documents the gap
/// (reads succeed) and asserts the part that holds (writes are refused).
#[tokio::test]
async fn reads_outside_the_snapshot_succeed_but_writes_are_refused() {
    let mut ws = Ws::new();
    let outside = ws.tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.tex"), "SECRET-CONTENT-FROM-OUTSIDE\n").unwrap();
    std::fs::create_dir_all(ws.project()).unwrap();
    for (name, target) in [("abs", outside.join("secret").display().to_string()), ("rel", "../../../outside/secret".into())] {
        std::fs::write(ws.project().join("main.tex"), format!("\\documentclass{{article}}\\begin{{document}}\\input{{{target}}}\\end{{document}}\n")).unwrap();
        let r = run(&ws.req("main.tex", Engine::Pdflatex)).await;
        let read = r.output.contains("outside/secret.tex");
        println!("PROBE outside read ({name} \\input): status={} file opened={read}", r.status);
    }
    for (name, target) in [("abs", outside.join("written").display().to_string()), ("rel", "../written".into())] {
        std::fs::write(ws.project().join("main.tex"), format!("\\documentclass{{article}}\\begin{{document}}\\newwrite\\w\\immediate\\openout\\w={target}.tex\\immediate\\write\\w{{x}}\\immediate\\closeout\\w x\\end{{document}}\n")).unwrap();
        let r = run(&ws.req("main.tex", Engine::Pdflatex)).await;
        let refused = r.output.contains("Not writing to");
        println!("PROBE outside write ({name} \\openout): status={} refused={refused}", r.status);
        assert!(refused && !outside.join("written.tex").exists() && !ws.src().parent().unwrap().join("written.tex").exists(), "{name}: write escaped the snapshot");
    }
}

#[tokio::test]
async fn unicode_paths_with_spaces() {
    let mut ws = Ws::new();
    let p = ws.tmp.path().join("Tésis con espacios ñ");
    copy_dir(&fixture("multi-file"), &p);
    std::fs::rename(p.join("main.tex"), p.join("documento principal.tex")).unwrap();
    let mut req = ws.req("documento principal.tex", Engine::Pdflatex);
    req.project = p;
    let r = run(&req).await;
    println!("PROBE unicode+spaces project/main name: status={} {} ms", r.status, r.duration_ms);
    assert_eq!(r.status, "succeeded", "{:?}", errors(&r));
    assert!(r.artifact.unwrap().pdf.ends_with("documento principal.pdf"));
}

#[tokio::test]
async fn main_document_in_a_subdirectory() {
    let mut ws = Ws::new();
    copy_dir(&fixture("multi-file"), &ws.project().join("thesis"));
    std::fs::create_dir_all(ws.project().join("shared")).unwrap();
    std::fs::write(ws.project().join("shared/macros.tex"), "\\newcommand{\\sharedmacro}{shared}\n").unwrap();
    for cd in [false, true] {
        let mut req = ws.req("thesis/main.tex", Engine::Pdflatex);
        req.cd_to_main = cd;
        let r = run(&req).await;
        println!("PROBE subdirectory Main Document, -cd={cd}: status={} errors={:?}", r.status, errors(&r).into_iter().take(1).collect::<Vec<_>>());
    }
    // A Main Document in a subdirectory that includes ../shared under openin_any=p.
    let main = ws.project().join("thesis/main.tex");
    let src = std::fs::read_to_string(&main).unwrap().replace("\\begin{document}", "\\input{../shared/macros}\n\\begin{document}\\sharedmacro");
    std::fs::write(&main, src).unwrap();
    let mut req = ws.req("thesis/main.tex", Engine::Pdflatex);
    req.cd_to_main = true;
    let r = run(&req).await;
    println!("PROBE subdirectory Main Document including ../shared with -cd (outside the Main Document's dir, inside the snapshot): status={} errors={:?}", r.status, errors(&r).into_iter().take(1).collect::<Vec<_>>());
}

#[tokio::test]
async fn cancel_and_timeout_stop_a_runaway_build() {
    let mut ws = Ws::new();
    std::fs::create_dir_all(ws.project()).unwrap();
    std::fs::write(ws.project().join("main.tex"), "\\documentclass{article}\\begin{document}\\def\\x{\\x}\\x\\end{document}\n").unwrap();
    let req = ws.req("main.tex", Engine::Pdflatex);
    let (tx, rx) = oneshot::channel();
    let tc = toolchain();
    let task = tokio::spawn(async move { build(&tc, &req, rx).await });
    tokio::time::sleep(Duration::from_secs(2)).await;
    tx.send(()).unwrap();
    let r = task.await.unwrap().unwrap();
    assert_eq!(r.status, "canceled");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let src = ws.src().canonicalize().unwrap();
    let left = std::process::Command::new("pgrep").arg("-f").arg(src.to_string_lossy().as_ref()).output().unwrap();
    let pdftex = std::process::Command::new("pgrep").arg("-x").arg("pdftex").output().unwrap();
    println!("PROBE cancel after 2 s: status={} duration={} ms; processes left with snapshot path: {:?}; pdftex running: {:?}", r.status, r.duration_ms, String::from_utf8_lossy(&left.stdout).trim(), String::from_utf8_lossy(&pdftex.stdout).trim());
    assert!(left.stdout.is_empty(), "processes survived cancellation");

    let mut req = ws.req("main.tex", Engine::Pdflatex);
    req.timeout = Duration::from_secs(3);
    let r = run(&req).await;
    println!("PROBE timeout 3 s: status={} duration={} ms", r.status, r.duration_ms);
    assert_eq!(r.status, "failed");
}
