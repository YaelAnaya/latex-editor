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
/// `offset..end` are the source bytes of the stream that `text` decodes (M4-04):
/// resume from `end`, never from the text's length, since an invalid byte
/// becomes U+FFFD (three bytes of text for one of source). Chunks end on a
/// character boundary (a multi-byte sequence split by the process waits for
/// its last byte). `truncated`: the stream hit its limit and this chunk ends
/// at it; later output was dropped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LogChunk {
    pub stream: LogStream,
    pub offset: u32,
    /// M4-04: the stream's byte offset after this chunk (where to resume).
    pub end: u32,
    pub text: String,
    pub truncated: bool,
}

/// Where to resume a Build's log: bytes already received per stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct LogCursor {
    pub stdout: u32,
    pub stderr: u32,
}

/// Input of `build_logs` (M4-04): stream one Build's log from `cursor` (the
/// start when absent) into the `onChunk` channel, following it while it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct BuildLogsInput {
    pub project_id: String,
    pub build_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cursor: Option<LogCursor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum LogStream {
    Stdout,
    Stderr,
}
