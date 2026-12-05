use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Payload envelope for every backend event (BACKEND_SCHEMA §5). `sequence` is
/// monotonic per stream and workspace generation; a gap means "refresh the snapshot".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EventEnvelope<T> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    pub workspace_generation: u32,
    pub sequence: u32,
    /// UTC ISO 8601.
    pub emitted_at: String,
    pub payload: T,
}

/// High-frequency text (build logs) goes through a Tauri Channel in chunks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LogChunk {
    pub stream: LogStream,
    pub offset: u32,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum LogStream {
    Stdout,
    Stderr,
}
