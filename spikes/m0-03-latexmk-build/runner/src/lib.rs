//! M0-03 spike: build a Main Document with latexmk using a closed argv, a
//! sanitized environment and a persistent incremental snapshot (ADR-0012),
//! then promote an immutable Artifact (PDF + SyncTeX).

pub mod logparse;
pub mod magic;
pub mod process;
pub mod snapshot;

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::oneshot;

pub use magic::Engine;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellEscape {
    Off,
    /// TeX Live's restricted list (ADR-0015); requires Trust + confirmation upstream.
    Restricted,
}

#[derive(Clone, Debug)]
pub struct Toolchain {
    /// Directory with latexmk and the engines (e.g. /Library/TeX/texbin).
    pub texbin: PathBuf,
    /// Directory with perl (latexmk is a Perl script).
    pub perl_dir: PathBuf,
    /// Directories searched before `texbin` (e.g. a thin arm64 biber, see FINDINGS).
    pub extra_path: Vec<PathBuf>,
}

impl Toolchain {
    pub fn latexmk(&self) -> PathBuf {
        self.texbin.join("latexmk")
    }
}

#[derive(Clone, Debug)]
pub struct BuildRequest {
    pub project: PathBuf,
    pub build_dir: PathBuf,
    pub artifacts_dir: PathBuf,
    pub build_id: String,
    pub main: String,
    pub engine: Engine,
    pub shell_escape: ShellEscape,
    pub timeout: Duration,
    /// latexmk `-cd`: run in the Main Document's directory so `\input` paths
    /// resolve relative to it (Main Document in a subdirectory).
    pub cd_to_main: bool,
}

#[derive(Debug, Serialize)]
pub struct Artifact {
    pub dir: PathBuf,
    pub pdf: PathBuf,
    pub synctex: Option<PathBuf>,
    pub pdf_sha256: String,
}

#[derive(Debug, Serialize)]
pub struct BuildResult {
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub duration_ms: u128,
    pub copied: usize,
    pub unchanged: usize,
    pub diagnostics: Vec<logparse::Diag>,
    pub artifact: Option<Artifact>,
    pub log_truncated: bool,
    pub argv: Vec<String>,
    #[serde(skip)]
    pub output: String,
}

/// The closed argument vector. Nothing here comes from project content except
/// the validated, project-relative Main Document path.
pub fn latexmk_args(main: &str, engine: Engine, shell: ShellEscape, cd: bool) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec!["-norc".into()];
    a.push(match engine {
        Engine::Pdflatex => "-pdf",
        Engine::Xelatex => "-xelatex",
        Engine::Lualatex => "-lualatex",
    }.into());
    a.extend(["-synctex=1", "-interaction=nonstopmode", "-file-line-error", "-halt-on-error"].map(OsString::from));
    a.push(format!("-outdir={}", snapshot::OUT_DIR).into());
    // latexmk 4.88 has no shell-escape switch of its own; pass it to every *latex engine.
    a.push(match shell {
        ShellEscape::Off => "-latexoption=-no-shell-escape",
        ShellEscape::Restricted => "-latexoption=-shell-restricted",
    }.into());
    if cd {
        a.push("-cd".into());
    }
    // latexmk does not accept `--`; a project-relative path is made unambiguous
    // with `./` so a file named like an option is never parsed as one.
    a.push(if main.starts_with('-') { format!("./{main}") } else { main.to_owned() }.into());
    a
}

/// Sanitized environment: only what TeX needs. `openout_any=p` confines TeX
/// writes to the cwd tree (the snapshot, which contains the out dir). There is
/// no read equivalent: TeX Live 2026 ignores `openin_any=p` for `\input` and
/// `\openin` (verified in M0-03), so reads outside the snapshot are possible.
pub fn latexmk_command(tc: &Toolchain, cwd: &Path, args: &[OsString], shell: ShellEscape) -> Command {
    let mut cmd = Command::new(tc.latexmk());
    cmd.args(args).current_dir(cwd).env_clear();
    let dirs = tc.extra_path.iter().map(PathBuf::as_path).chain([tc.texbin.as_path(), tc.perl_dir.as_path(), Path::new("/usr/bin"), Path::new("/bin")]);
    let path = std::env::join_paths(dirs).unwrap();
    cmd.env("PATH", path)
        .env("openout_any", "p")
        .env("shell_escape", match shell { ShellEscape::Off => "f", ShellEscape::Restricted => "p" })
        .env("LANG", "en_US.UTF-8")
        .env("max_print_line", "10000");
    for var in ["HOME", "USER"] {
        // HOME: TEXMFHOME and font caches; USER: latexmk interpolates it at startup.
        if let Some(v) = std::env::var_os(var) {
            cmd.env(var, v);
        }
    }
    cmd
}

pub async fn build(tc: &Toolchain, req: &BuildRequest, cancel: oneshot::Receiver<()>) -> Result<BuildResult> {
    let sync = snapshot::sync(&req.project, &req.build_dir, snapshot::Limits::default())?;
    let src = req.build_dir.join("src");
    if !src.join(&req.main).is_file() {
        bail!("Main Document {} is not in the snapshot", req.main);
    }
    let args = latexmk_args(&req.main, req.engine, req.shell_escape, req.cd_to_main);
    let cmd = latexmk_command(tc, &src, &args, req.shell_escape);
    let outcome = process::run(cmd, req.timeout, cancel).await.context("spawn latexmk")?;

    let out = if req.cd_to_main {
        src.join(Path::new(&req.main).parent().unwrap_or(Path::new(""))).join(snapshot::OUT_DIR)
    } else {
        snapshot::out_dir(&req.build_dir)
    };
    let job = Path::new(&req.main).file_stem().ok_or_else(|| anyhow!("bad main"))?.to_string_lossy().into_owned();
    let log = std::fs::read_to_string(out.join(format!("{job}.log"))).unwrap_or_default();
    let src_str = src.canonicalize().unwrap_or(src.clone()).to_string_lossy().into_owned();
    let mut diagnostics = logparse::parse(&log, &src_str);
    if diagnostics.is_empty() && !outcome.success() {
        diagnostics = logparse::parse(&outcome.output, &src_str);
    }

    let status;
    let mut artifact = None;
    if outcome.canceled {
        status = "canceled";
    } else if outcome.timed_out {
        status = "failed";
    } else if outcome.success() {
        match promote(&out, &job, &req.artifacts_dir.join(&req.build_id)) {
            Ok(a) => {
                artifact = Some(a);
                status = "succeeded";
            }
            Err(_) => status = "failed",
        }
        if artifact.is_some() {
            write_manifest(req, &sync.entries, artifact.as_ref().unwrap())?;
        }
    } else {
        status = "failed";
    }
    Ok(BuildResult {
        status,
        exit_code: outcome.exit_code,
        duration_ms: outcome.duration.as_millis(),
        copied: sync.copied,
        unchanged: sync.unchanged,
        diagnostics,
        artifact,
        log_truncated: outcome.truncated,
        argv: args.iter().map(|a| a.to_string_lossy().into_owned()).collect(),
        output: outcome.output,
    })
}

/// Copies the PDF + SyncTeX pair into an immutable per-Build directory.
fn promote(out: &Path, job: &str, dest: &Path) -> Result<Artifact> {
    let pdf_src = out.join(format!("{job}.pdf"));
    let head = std::fs::read(&pdf_src).context("no PDF produced")?;
    if !head.starts_with(b"%PDF-") {
        bail!("output is not a PDF");
    }
    std::fs::create_dir_all(dest)?;
    let pdf = dest.join(format!("{job}.pdf"));
    std::fs::copy(&pdf_src, &pdf)?;
    let sync_src = out.join(format!("{job}.synctex.gz"));
    let synctex = if sync_src.is_file() {
        let p = dest.join(format!("{job}.synctex.gz"));
        std::fs::copy(&sync_src, &p)?;
        Some(p)
    } else {
        None
    };
    Ok(Artifact { pdf_sha256: snapshot::sha256_file(&pdf)?, dir: dest.to_path_buf(), pdf, synctex })
}

fn write_manifest(req: &BuildRequest, entries: &[snapshot::Entry], a: &Artifact) -> Result<()> {
    let manifest = serde_json::json!({
        "schemaVersion": 1,
        "buildId": req.build_id,
        "rootTex": req.main,
        "engine": req.engine,
        "shellEscape": req.shell_escape,
        "entries": entries.iter().map(|e| serde_json::json!({"path": e.path, "sha256": e.sha256})).collect::<Vec<_>>(),
        "snapshotRootKey": "src",
        "outputRootKey": snapshot::OUT_DIR,
        "pdfSha256": a.pdf_sha256,
    });
    std::fs::write(a.dir.join("manifest.json"), serde_json::to_vec_pretty(&manifest)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_is_closed() {
        let a: Vec<String> = latexmk_args("chapters/main file.tex", Engine::Xelatex, ShellEscape::Off, false).iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(a, ["-norc", "-xelatex", "-synctex=1", "-interaction=nonstopmode", "-file-line-error", "-halt-on-error", "-outdir=_latex-editor-out", "-latexoption=-no-shell-escape", "chapters/main file.tex"]);
        let a = latexmk_args("-pdf.tex", Engine::Pdflatex, ShellEscape::Off, false);
        assert_eq!(a.last().unwrap(), "./-pdf.tex");
    }
}
