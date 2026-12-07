//! Diagnostics shown in the Problems panel (BACKEND_SCHEMA §3, FR-09). LSP
//! diagnostics are built in the frontend from TexLab's notifications (M3-05);
//! Build diagnostics come from the engine's log through
//! `workspace://diagnostics` (M4-04). The two sources stay separate.

use crate::build::BuildResultStatus;
use crate::session::Position;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Event carrying `BuildDiagnostics` in the event envelope.
pub const DIAGNOSTICS_EVENT: &str = "workspace://diagnostics";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum DiagnosticSource {
    Lsp,
    Build,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

/// How far a Build diagnostic's location can be trusted (M4-04).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum LocationAccuracy {
    /// File and line as the engine printed them (`file:line:`); the column is
    /// unknown, so the range is the start of the line.
    Exact,
    /// The line the message states, in the file TeX was reading according to
    /// its file stack (warnings): usually right, not guaranteed.
    Approximate,
}

/// UTF-16, 0-based, end exclusive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TextRange {
    pub start: Position,
    pub end: Position,
}

/// A place in a Project file (`Location` in BACKEND_SCHEMA §3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SourceLocation {
    /// Project-relative path.
    pub path: String,
    pub range: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Diagnostic {
    /// Unique within its source and Build.
    pub id: String,
    pub source: DiagnosticSource,
    pub severity: DiagnosticSeverity,
    /// As the tool printed it. A Build error's source context (`l.3 \foo`)
    /// follows on a second line.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code: Option<String>,
    /// Absent when the log names no Project file for it: never invented.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub location: Option<SourceLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub build_id: Option<String>,
    /// Build diagnostics with a location only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub accuracy: Option<LocationAccuracy>,
    /// The file changed since; the backend always sends false (the frontend
    /// compares against the text that was compiled).
    pub stale: bool,
}

/// Payload of `workspace://diagnostics`: every diagnostic of one Build that
/// ended (succeeded or failed; a canceled Build sends nothing). It replaces the
/// previous Build's diagnostics as a whole, so a sequence gap needs no snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BuildDiagnostics {
    pub build_id: String,
    pub status: BuildResultStatus,
    /// The Build's `AppError` code when it failed (`TOOL_FAILED`, `TIMEOUT`…).
    pub error_code: Option<String>,
    /// The tool behind `TOOL_MISSING`/`TOOL_FAILED`, as in `BuildResult`.
    pub failed_tool: Option<String>,
    /// From the engine's `.log` (or the captured output without one), at most 1000.
    pub diagnostics: Vec<Diagnostic>,
    /// The manifest hash of each file a diagnostic points at: once the file
    /// (on disk or in its buffer) differs, its diagnostics are stale.
    pub compiled: Vec<CompiledFile>,
}

/// A file as the Build compiled it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CompiledFile {
    pub path: String,
    /// Hex SHA-256 of the bytes compiled (the manifest's).
    pub sha256: String,
}
