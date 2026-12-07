//! Build log streaming and Build diagnostics (M4-04, BACKEND_SCHEMA §5).
//!
//! `build_logs` streams one Build's log into a Tauri Channel from a cursor and
//! follows it while the Build runs; calling it again (a reconnect, another
//! Build) supersedes the previous stream. When a Build of the open Workspace
//! ends normally, its diagnostics go out as `workspace://diagnostics`, as a
//! whole: a canceled Build sends nothing, so the previous diagnostics stay.

use crate::{AppState, errors};
use application::build::View;
use application::ports::OutputChannel;
use contract::build::BuildResultStatus;
use contract::diagnostics::{
    BuildDiagnostics, CompiledFile, DIAGNOSTICS_EVENT, Diagnostic, DiagnosticSeverity,
    DiagnosticSource, LocationAccuracy, SourceLocation, TextRange,
};
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::event::{BuildLogsInput, EventEnvelope, LogChunk, LogStream};
use contract::session::Position;
use domain::build::Outcome;
use domain::logparse;
use infrastructure::build::BuildSink;
use infrastructure::buildlog::{BuildLog, Cursor};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State};

/// Bumped by every `build_logs`: an older stream stops.
static FOLLOW: AtomicU64 = AtomicU64::new(0);
/// How long a caught-up stream lets output accumulate before reading again.
const COALESCE: Duration = Duration::from_millis(40);
/// A caught-up stream checks whether it was superseded at least this often.
const IDLE_CHECK: Duration = Duration::from_millis(250);

/// Several sinks for one Build service (the state stream, diagnostics…).
pub(crate) struct Sinks(pub Vec<Arc<dyn BuildSink>>);

impl BuildSink for Sinks {
    fn state(&self, sequence: u32, view: &View) {
        for s in &self.0 {
            s.state(sequence, view);
        }
    }
    fn completed(&self, build_id: &str, outcome: &Outcome) {
        for s in &self.0 {
            s.completed(build_id, outcome);
        }
    }
}

/// Emits `workspace://diagnostics` for one Workspace generation.
pub(crate) struct DiagnosticsSink {
    app: AppHandle,
    project_id: String,
    generation: u32,
    sequence: AtomicU32,
}

impl DiagnosticsSink {
    pub(crate) fn new(app: &AppHandle, project_id: &str, generation: u32) -> Self {
        Self {
            app: app.clone(),
            project_id: project_id.to_owned(),
            generation,
            sequence: AtomicU32::new(0),
        }
    }
}

impl BuildSink for DiagnosticsSink {
    fn state(&self, _: u32, _: &View) {}

    fn completed(&self, build_id: &str, outcome: &Outcome) {
        let state = self.app.state::<AppState>();
        if state.generation.load(Ordering::SeqCst) != self.generation {
            return;
        }
        let Some(payload) =
            build_diagnostics(build_id, outcome, state.build_logs.get(build_id).as_deref())
        else {
            return;
        };
        let envelope = EventEnvelope {
            project_id: Some(self.project_id.clone()),
            workspace_generation: self.generation,
            sequence: self.sequence.fetch_add(1, Ordering::SeqCst),
            emitted_at: state.clock.now_utc(),
            payload,
        };
        if let Err(e) = self.app.emit(DIAGNOSTICS_EVENT, envelope) {
            eprintln!("build: emit diagnostics failed: {e}");
        }
    }
}

/// The payload for a Build that ended; `None` for a canceled one.
fn build_diagnostics(
    build_id: &str,
    outcome: &Outcome,
    log: Option<&BuildLog>,
) -> Option<BuildDiagnostics> {
    let (status, error_code, failed_tool) = match outcome {
        Outcome::Succeeded => (BuildResultStatus::Succeeded, None, None),
        Outcome::Failed { error_code, tool } => (
            BuildResultStatus::Failed,
            Some(error_code.clone()),
            tool.clone(),
        ),
        Outcome::Canceled => return None,
    };
    let parsed = log.and_then(BuildLog::diagnostics).unwrap_or_default();
    Some(BuildDiagnostics {
        build_id: build_id.to_owned(),
        status,
        error_code,
        failed_tool,
        diagnostics: parsed
            .iter()
            .enumerate()
            .map(|(n, d)| diagnostic_to_dto(build_id, n, d))
            .collect(),
        compiled: log
            .map(BuildLog::compiled)
            .unwrap_or_default()
            .into_iter()
            .map(|(path, sha256)| CompiledFile { path, sha256 })
            .collect(),
    })
}

fn diagnostic_to_dto(build_id: &str, n: usize, d: &logparse::Diagnostic) -> Diagnostic {
    let message = match &d.context {
        Some(c) => format!("{}\n{c}", d.message),
        None => d.message.clone(),
    };
    // TeX lines are 1-based; the column is never known.
    let location = d.location.as_ref().map(|l| {
        let at = Position {
            line: l.line.saturating_sub(1),
            character: 0,
        };
        SourceLocation {
            path: l.path.clone(),
            range: TextRange { start: at, end: at },
        }
    });
    Diagnostic {
        id: format!("build-{build_id}-{n}"),
        source: DiagnosticSource::Build,
        severity: match d.severity {
            logparse::Severity::Error => DiagnosticSeverity::Error,
            logparse::Severity::Warning => DiagnosticSeverity::Warning,
        },
        message,
        code: None,
        location,
        build_id: Some(build_id.to_owned()),
        accuracy: d.location.as_ref().map(|l| match l.accuracy {
            logparse::Accuracy::Exact => LocationAccuracy::Exact,
            logparse::Accuracy::Approximate => LocationAccuracy::Approximate,
        }),
        stale: false,
    }
}

fn chunk_to_dto(t: infrastructure::buildlog::LogText) -> LogChunk {
    LogChunk {
        stream: match t.channel {
            OutputChannel::Stdout => LogStream::Stdout,
            OutputChannel::Stderr => LogStream::Stderr,
        },
        offset: u32::try_from(t.offset).unwrap_or(u32::MAX),
        end: u32::try_from(t.end).unwrap_or(u32::MAX),
        text: t.text,
        truncated: t.truncated,
    }
}

/// Streams the log of `buildId` (a Build of the open Workspace, running or
/// kept) from `cursor` into `onChunk`, then follows it until the Build ends.
/// Answers at once; `NOT_FOUND` when there is no log (the Build never ran
/// latexmk, or its log is gone).
#[tauri::command]
pub async fn build_logs(
    app: AppHandle,
    state: State<'_, AppState>,
    input: serde_json::Value,
    on_chunk: Channel<LogChunk>,
) -> Result<(), AppError> {
    let input: BuildLogsInput = errors::parse_payload(input, "input", 4096)?;
    let (id, generation, _, _) = crate::lsp_cmds::open_workspace(&state, &input.project_id)?;
    // Build ids are UUIDs like Project ids; they also name the log directory.
    if domain::ids::ProjectId::parse(&input.build_id).is_err() {
        return Err(
            AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                .detail("field", DetailValue::Text("buildId".into())),
        );
    }
    let logs = state.build_logs.clone();
    let (project, build_id) = (id.as_str().to_owned(), input.build_id.clone());
    let log = tokio::task::spawn_blocking(move || logs.get_or_load(&project, &build_id))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| {
            AppError::new(ErrorCode::NotFound, "error.notFound")
                .detail("what", DetailValue::Text("buildLog".into()))
        })?;
    let cursor = input.cursor.map_or_else(Cursor::default, |c| Cursor {
        stdout: u64::from(c.stdout),
        stderr: u64::from(c.stderr),
    });
    let follow = FOLLOW.fetch_add(1, Ordering::SeqCst) + 1;
    let build_id = input.build_id;
    tauri::async_runtime::spawn(stream(
        app, log, build_id, cursor, on_chunk, follow, generation,
    ));
    Ok(())
}

async fn stream(
    app: AppHandle,
    log: Arc<BuildLog>,
    build_id: String,
    mut cursor: Cursor,
    channel: Channel<LogChunk>,
    follow: u64,
    generation: u32,
) {
    loop {
        let changed = log.changed();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let current = app.state::<AppState>().generation.load(Ordering::SeqCst) == generation;
        if FOLLOW.load(Ordering::SeqCst) != follow || !current {
            return;
        }
        let read = log.read(cursor);
        for t in read.texts {
            if channel.send(chunk_to_dto(t)).is_err() {
                return;
            }
        }
        let progressed = read.cursor != cursor;
        cursor = read.cursor;
        if read.done {
            return;
        }
        if !progressed {
            // A Build no longer running whose log was never finished (its
            // runner stopped abnormally) gets no more output: end the stream.
            let state = app.state::<AppState>();
            if !log.is_finished()
                && crate::build_cmds::active_build_id(&state).as_deref() != Some(build_id.as_str())
            {
                log.finish();
                continue;
            }
            let _ = tokio::time::timeout(IDLE_CHECK, changed).await;
            tokio::time::sleep(COALESCE).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use application::ports::OutputSink;

    #[test]
    fn diagnostics_payload_maps_lines_accuracy_and_context() {
        let log = BuildLog::default();
        log.chunk(OutputChannel::Stdout, b"x");
        log.set_diagnostics(vec![
            logparse::Diagnostic {
                severity: logparse::Severity::Error,
                message: "Undefined control sequence.".into(),
                context: Some("l.3 \\foo".into()),
                location: Some(logparse::Location {
                    path: "chapters/broken.tex".into(),
                    line: 3,
                    accuracy: logparse::Accuracy::Exact,
                }),
                line: Some(3),
            },
            logparse::Diagnostic {
                severity: logparse::Severity::Warning,
                message: "LaTeX Warning: There were undefined references.".into(),
                context: None,
                location: None,
                line: None,
            },
        ]);
        log.set_compiled(vec![("chapters/broken.tex".into(), "ab".repeat(32))]);
        let p = build_diagnostics("b-1", &Outcome::failed("TOOL_FAILED"), Some(&log)).unwrap();
        assert_eq!(
            p.compiled,
            vec![CompiledFile {
                path: "chapters/broken.tex".into(),
                sha256: "ab".repeat(32)
            }]
        );
        assert_eq!(
            (p.status, p.error_code.as_deref(), p.failed_tool),
            (BuildResultStatus::Failed, Some("TOOL_FAILED"), None)
        );
        let d = &p.diagnostics;
        assert_eq!(d[0].message, "Undefined control sequence.\nl.3 \\foo");
        assert_eq!(
            d[0].location
                .as_ref()
                .map(|l| (l.path.as_str(), l.range.start.line)),
            Some(("chapters/broken.tex", 2)),
            "0-based for the editor"
        );
        assert_eq!(d[0].accuracy, Some(LocationAccuracy::Exact));
        assert_eq!(
            (d[0].source, d[0].build_id.as_deref()),
            (DiagnosticSource::Build, Some("b-1"))
        );
        assert_eq!((d[1].location.is_none(), d[1].accuracy), (true, None));
        assert_ne!(d[0].id, d[1].id);
        // A canceled Build publishes nothing; one that never ran latexmk
        // publishes its failure with no diagnostics (the UI explains it).
        assert!(build_diagnostics("b-2", &Outcome::Canceled, Some(&log)).is_none());
        let p =
            build_diagnostics("b-3", &Outcome::tool_failed("TOOL_MISSING", "biber"), None).unwrap();
        assert_eq!(
            (
                p.error_code.as_deref(),
                p.failed_tool.as_deref(),
                p.diagnostics.len()
            ),
            (Some("TOOL_MISSING"), Some("biber"), 0)
        );
    }

    #[test]
    fn chunks_carry_their_stream_offset_and_truncation() {
        let c = chunk_to_dto(infrastructure::buildlog::LogText {
            channel: OutputChannel::Stderr,
            offset: 12,
            end: 13,
            text: "\u{FFFD}".into(),
            truncated: true,
        });
        assert_eq!(
            (c.stream, c.offset, c.end, c.truncated),
            (LogStream::Stderr, 12, 13, true)
        );
    }
}
