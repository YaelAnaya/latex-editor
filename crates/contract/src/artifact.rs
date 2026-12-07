//! Artifacts: the candidate of a successful Build and the Last Good Artifact
//! per Main Document (BACKEND_SCHEMA §3–§5, M4-05).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A Build published an Artifact candidate (`Artifact` in the event envelope):
/// the viewer opens it through `artifact_read_pdf` and answers `artifact_ack`.
pub const ARTIFACT_CANDIDATE_EVENT: &str = "workspace://artifact-candidate";
/// A candidate was promoted to Last Good Artifact of its Main Document.
pub const ARTIFACT_READY_EVENT: &str = "workspace://artifact-ready";

/// Metadata of an Artifact: the PDF + SyncTeX pair of one Build, immutable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Artifact {
    pub id: String,
    pub build_id: String,
    /// The Main Document it was built from (`build.root_tex`).
    pub main_document: String,
    /// Size of the PDF in bytes (`artifact_read_pdf` ranges lie within it).
    pub byte_length: u32,
    /// False when the engine wrote no SyncTeX file: the PDF is still shown,
    /// but source ↔ PDF navigation is unavailable.
    pub has_sync_tex: bool,
    /// The viewer opened it: it is (or was) the Last Good Artifact.
    pub viewer_validated: bool,
    /// Some Project Folder file differs from what this Build compiled
    /// (disk only; unsaved buffers never count). UI: "Out of date".
    pub stale: bool,
    /// When the Build produced it (UTC ISO 8601): the timestamp of
    /// "Last successful build".
    pub built_at: String,
}

/// Result of `artifact_status` and `artifact_ack`: the Artifacts of one Main
/// Document. `lastGood` is what the UI shows when a later Build fails.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ArtifactStatus {
    /// The Main Document these Artifacts belong to; null when the Project has none.
    pub main_document: Option<String>,
    pub last_good: Option<Artifact>,
    /// A candidate waiting for the viewer's ack.
    pub candidate: Option<Artifact>,
}

/// Input of `artifact_status`. Without `mainDocument`, the Project's active Main Document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ArtifactStatusInput {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub main_document: Option<String>,
}

/// Input of `artifact_get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ArtifactGetInput {
    pub project_id: String,
    pub artifact_id: String,
}

/// Input of `artifact_read_pdf` (TRD §6 `pdf_range`): bytes `begin..end` of
/// a registered Artifact's PDF (`end` exclusive, clamped to its length; at
/// most 16 MiB per call). The answer is a raw `ArrayBuffer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ArtifactReadInput {
    pub project_id: String,
    pub artifact_id: String,
    pub begin: u32,
    pub end: u32,
}

/// The viewer's answer about a candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ArtifactVerdict {
    /// PDF.js opened it: promote it to Last Good Artifact.
    Valid,
    /// PDF.js could not open it: the Build fails with `ARTIFACT_INVALID`.
    Invalid,
}

/// Input of `artifact_ack`. The backend re-checks that the candidate is still
/// the active one of its Main Document and that its files are unchanged; the
/// ack never grants anything by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ArtifactAck {
    pub project_id: String,
    pub artifact_id: String,
    pub verdict: ArtifactVerdict,
}

/// Result of `artifact_export` (M5-02): where the copy of the PDF was
/// written, as chosen in the native save dialog; `artifact_export` answers
/// null when the dialog was canceled. Its input is [`ArtifactGetInput`]: the
/// destination never comes from the renderer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ExportResult {
    /// Absolute path of the exported file.
    pub path: String,
}
