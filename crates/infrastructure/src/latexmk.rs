//! The latexmk runner (M4-03, TRD §5, ADR-0011/0015): compiles a prepared
//! snapshot through the process supervisor with the closed argv and cleared
//! environment of `application::latexmk`. Tools are run by absolute path from
//! the TeX bin directory the request gate checked; a missing one fails with
//! `TOOL_MISSING` before anything is spawned, and so does a Main Document
//! whose name latexmk can't be given safely (`INVALID_ARGUMENT`). Output goes, as raw bytes per
//! channel, into a bounded in-memory log per Build (M4-04 streams it to the
//! UI). Cancellation and timeout stop the whole process tree (the supervisor
//! freezes and snapshots it, then SIGTERM → SIGKILL); neither produces an
//! Artifact, and the runner never touches `artifacts/`.

use application::latexmk::{self, HostEnv, Invocation};
use application::ports::{
    BoxFuture, BuildJob, BuildProgress, BuildRunner, Cancel, OutputChannel, OutputSink,
    PreparedSnapshot, ProcessRunner,
};
use domain::build::{Outcome, Phase};
use std::path::Path;
use std::sync::Arc;

pub use crate::buildlog::{BuildLog, BuildLogs, KEEP_LOGS, LogChunk};

/// A regular file the user can execute (what the gate's detection found ready
/// may have gone since).
pub(crate) fn executable(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// `<out_dir>/<job>.pdf`, the PDF latexmk makes for the Main Document.
fn pdf_path(snapshot: &PreparedSnapshot) -> Option<std::path::PathBuf> {
    let mut pdf = Path::new(&snapshot.root_rel).file_stem()?.to_os_string();
    pdf.push(".pdf");
    Some(snapshot.out_dir.join(pdf))
}

/// The output directory persists between Builds, so the previous PDF is
/// removed before latexmk runs: a PDF there afterwards was made by this
/// Build. Without this, a run that fails and a rerun that latexmk calls
/// "up-to-date" would report the older PDF as this Build's (M4-03). The
/// SyncTeX file is kept: with XeLaTeX only `xdvipdfmx` reruns to remake the
/// PDF, and the SyncTeX file belongs to the `.xdv` it is made from.
fn remove_previous_pdf(snapshot: &PreparedSnapshot) -> std::io::Result<()> {
    let Some(pdf) = pdf_path(snapshot) else {
        return Ok(());
    };
    match std::fs::remove_file(pdf) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The Build's PDF is in the output directory and looks like one. Full
/// validation and promotion are M4-05's.
fn pdf_written(snapshot: &PreparedSnapshot) -> bool {
    let Some(pdf) = pdf_path(snapshot) else {
        return false;
    };
    let mut head = [0u8; 5];
    std::fs::File::open(pdf)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .is_ok_and(|()| &head == b"%PDF-")
}

/// Runs latexmk (application port [`BuildRunner`]).
pub struct LatexmkRunner {
    process: Arc<dyn ProcessRunner>,
    host: HostEnv,
    logs: Arc<BuildLogs>,
}

impl LatexmkRunner {
    pub fn new(process: Arc<dyn ProcessRunner>) -> Self {
        Self {
            process,
            host: HostEnv::from_process(),
            logs: Arc::default(),
        }
    }

    /// `HOME`/`USER` to pass instead of this process's (tests).
    pub fn with_host(mut self, host: HostEnv) -> Self {
        self.host = host;
        self
    }

    /// Where Build logs go (shared with `build_logs`; persistent in the app, M4-04).
    pub fn with_logs(mut self, logs: Arc<BuildLogs>) -> Self {
        self.logs = logs;
        self
    }

    pub fn logs(&self) -> &Arc<BuildLogs> {
        &self.logs
    }
}

impl BuildRunner for LatexmkRunner {
    /// Process-tree termination exists on POSIX only; Windows needs Job Objects (#12).
    fn available(&self) -> bool {
        cfg!(unix)
    }

    fn run(
        &self,
        job: BuildJob,
        snapshot: PreparedSnapshot,
        cancel: Cancel,
        progress: BuildProgress,
    ) -> BoxFuture<'_, Outcome> {
        Box::pin(async move {
            let plan = &job.plan;
            // The gate refuses these already; checked again right before
            // latexmk, which would pass an unsafe name to `sh`.
            for name in [plan.main_document.as_str(), snapshot.root_rel.as_str()] {
                if let Err(why) = latexmk::check_main_document(name) {
                    eprintln!(
                        "build {}: the Main Document's name can't be passed to latexmk ({why:?})",
                        job.build_id
                    );
                    return Outcome::failed("INVALID_ARGUMENT");
                }
            }
            let texbin = plan.toolchain.texbin.as_path();
            if !texbin.is_absolute() {
                return Outcome::tool_failed("TOOL_MISSING", "latexmk");
            }
            for tool in ["latexmk", plan.engine.as_str()] {
                if !executable(&texbin.join(tool)) {
                    eprintln!("build {}: {tool} is missing, nothing ran", job.build_id);
                    return Outcome::tool_failed("TOOL_MISSING", tool);
                }
            }
            if cancel.is_cancelled() {
                return Outcome::Canceled;
            }
            if let Err(e) = remove_previous_pdf(&snapshot) {
                eprintln!(
                    "build {}: could not remove the previous PDF: {}",
                    job.build_id,
                    e.kind()
                );
                return Outcome::failed("IO_ERROR");
            }
            let invocation = Invocation {
                texbin,
                engine: plan.engine,
                shell_escape: plan.shell_escape,
                main: &snapshot.root_rel,
                out_dir: &snapshot.out_dir_rel,
            };
            let spec = latexmk::spec(&invocation, snapshot.cwd.clone(), plan.timeout, &self.host);
            let versions = &plan.toolchain.versions;
            eprintln!(
                "build {}: {} (latexmk {}; {} {})",
                job.build_id,
                latexmk::redacted(&spec),
                versions.latexmk.as_deref().unwrap_or("?"),
                plan.engine.as_str(),
                versions.engine.as_deref().unwrap_or("?"),
            );
            let log = self.logs.start_in(plan.project_id.as_str(), &job.build_id);
            progress(Phase::Running);
            let sink: Arc<dyn OutputSink> = log.clone();
            let started = std::time::SystemTime::now();
            let result = self.process.run_streaming(spec, cancel, sink).await;
            let ran = result.is_ok();
            let outcome = match result {
                Ok(o) => classify(&o, &snapshot, texbin, &log, &progress),
                Err(e) => {
                    eprintln!("build {}: latexmk could not start: {e}", job.build_id);
                    let code = if executable(&texbin.join("latexmk")) {
                        "TOOL_FAILED"
                    } else {
                        "TOOL_MISSING"
                    };
                    Outcome::tool_failed(code, "latexmk")
                }
            };
            // The log is complete: its diagnostics (M4-04; not for a canceled
            // Build, whose output is partial) and the copy kept on disk.
            let diagnose = ran && outcome != Outcome::Canceled;
            // A failed run may have stopped before the engine rewrote its
            // `.log` (left by an earlier Build): only one written by this run counts.
            let written_since = (outcome != Outcome::Succeeded).then_some(started);
            let (logs, project, build_id) = (
                self.logs.clone(),
                plan.project_id.as_str().to_owned(),
                job.build_id.clone(),
            );
            let ended = log.clone();
            let ending = tokio::task::spawn_blocking(move || {
                if diagnose {
                    crate::buildlog::record_diagnostics(&snapshot, &ended, written_since);
                }
                logs.finish(&project, &build_id, &ended);
            })
            .await;
            if let Err(e) = ending {
                eprintln!("build {}: could not read the log: {e}", job.build_id);
                log.finish();
            }
            outcome
        })
    }
}

/// How a latexmk run that started ended.
fn classify(
    o: &application::ports::ProcessOutcome,
    snapshot: &PreparedSnapshot,
    texbin: &Path,
    log: &BuildLog,
    progress: &BuildProgress,
) -> Outcome {
    if o.canceled {
        return Outcome::Canceled;
    }
    if o.timed_out {
        return Outcome::failed("TIMEOUT");
    }
    if o.success() {
        progress(Phase::Validating);
        return if pdf_written(snapshot) {
            Outcome::Succeeded
        } else {
            Outcome::failed("ARTIFACT_INVALID")
        };
    }
    // A bibliography or index tool that failed is named, as missing or as
    // failing to run; otherwise the document has errors (its diagnostics, M4-04).
    let output = format!(
        "{}\n{}",
        log.text(OutputChannel::Stdout),
        log.text(OutputChannel::Stderr)
    );
    match latexmk::failed_helper(&output) {
        Some(tool) if !executable(&texbin.join(tool)) => Outcome::tool_failed("TOOL_MISSING", tool),
        Some(tool) => Outcome::tool_failed("TOOL_FAILED", tool),
        None => Outcome::failed("TOOL_FAILED"),
    }
}

#[cfg(test)]
mod tests;
