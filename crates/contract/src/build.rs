//! Build requests, Build state and Project Build settings (BACKEND_SCHEMA §3–§5, M4-01).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Event carrying `BuildStatus` in the event envelope.
pub const BUILD_STATE_EVENT: &str = "workspace://build-state";

/// The engine allowlist (`project_settings.engine`, `% !TEX program`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Engine {
    Pdflatex,
    Xelatex,
    Lualatex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum BuildTrigger {
    Manual,
    Auto,
}

/// What the Workspace's Build scheduler is doing (TRD §5). `queued`: a request
/// waits for its debounce with nothing running; `canceling`: a cancel is
/// stopping the active Build. Both are runtime states, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum BuildStateKind {
    Idle,
    Queued,
    Preparing,
    Running,
    Validating,
    Canceling,
}

/// How a finished Build ended (durable `build.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum BuildResultStatus {
    Succeeded,
    Failed,
    Canceled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ActiveBuild {
    pub build_id: String,
    pub trigger: BuildTrigger,
    pub main_document: String,
    pub engine: Engine,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BuildResult {
    pub build_id: String,
    pub trigger: BuildTrigger,
    pub main_document: String,
    pub engine: Engine,
    pub status: BuildResultStatus,
    /// An `AppError` code (`TIMEOUT`, `TOOL_FAILED`…) for a failed Build.
    pub error_code: Option<String>,
    /// The tool that is missing or could not run (`latexmk`, the engine,
    /// `biber`, `bibtex`…) for `TOOL_MISSING`/`TOOL_FAILED`; null when the
    /// document itself has errors (M4-03).
    pub failed_tool: Option<String>,
}

/// Result of `build_status` / `build_cancel` and payload of `workspace://build-state`.
/// Derived from the backend; the UI never infers it optimistically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BuildStatus {
    pub state: BuildStateKind,
    pub active: Option<ActiveBuild>,
    /// The coalesced request waiting to run (at most one, the latest).
    pub pending: Option<BuildTrigger>,
    /// The last Build that ended in this Workspace.
    pub last: Option<BuildResult>,
    /// False where no runner can enforce the process policy (no process-tree
    /// termination on this platform yet): the controls stay disabled.
    pub available: bool,
}

/// Input of `build_request`. The backend resolves the Main Document from the
/// active file's `% !TEX root`, or the Project's active Main Document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct BuildRequest {
    pub project_id: String,
    pub trigger: BuildTrigger,
    /// Correlates the answer with the request (≤ 64 characters).
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub active_path: Option<String>,
    /// "Clean and rebuild" (M4-02): empty the Main Document's output directory
    /// (auxiliaries) before this Build. Manual requests only; absent = false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub clean: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum BuildDisposition {
    /// It became the active Build.
    Accepted,
    /// It waits behind the active Build or for the debounce (replacing an earlier pending one).
    Queued,
    /// An automatic request while Auto build is off: nothing happens.
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BuildRequestOutcome {
    pub request_id: String,
    pub disposition: BuildDisposition,
    /// The Main Document this request builds (null when ignored).
    pub main_document: Option<String>,
    /// `% !TEX root` made it the active Main Document (now persisted).
    pub main_document_changed: bool,
    pub engine: Option<Engine>,
    /// A `% !TEX program` value outside the allowlist: reported, ignored.
    pub rejected_program: Option<String>,
    pub status: BuildStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct BuildCancelInput {
    pub project_id: String,
    /// Only this Build (if it is still the active one); the queue is cleared either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub build_id: Option<String>,
}

/// Project Build settings (`project_settings`). `autoBuild` is effective only
/// with Trust; restricted shell-escape goes through `project_set_trust`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectSettings {
    pub engine: Engine,
    pub auto_build: bool,
    pub auto_save: bool,
    /// 300–3000.
    pub debounce_ms: u32,
    /// 30–600.
    pub timeout_seconds: u32,
}

/// Whitelisted patch; numbers out of range are clamped, unknown fields rejected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ProjectSettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub engine: Option<Engine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auto_build: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auto_save: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub debounce_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timeout_seconds: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ProjectUpdateSettings {
    pub project_id: String,
    pub patch: ProjectSettingsPatch,
}
