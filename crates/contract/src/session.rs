//! Session and Recovery Draft DTOs (FR-12, BACKEND_SCHEMA §3–§4).

use crate::documents::{DocumentVersion, Eol};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The window asks to close (or the app to quit): the frontend resolves unsaved
/// changes, flushes Recovery Drafts and the session, then calls `app_exit`.
pub const CLOSE_REQUESTED_EVENT: &str = "app://close-requested";

/// A position in a document: 0-based line, UTF-16 character within the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Activity {
    Explorer,
    Outline,
}

/// Which Workspace panels are shown (sizes are kept per window by the frontend).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct SessionLayout {
    pub sidebar_visible: bool,
    pub pdf_visible: bool,
    pub bottom_visible: bool,
    pub activity: Activity,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct SessionTab {
    pub path: String,
    pub cursor: Position,
    /// Where the selection starts; absent = collapsed at the cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub anchor: Option<Position>,
    pub scroll_top: f64,
}

/// Input of `session_put` and result of `session_get`. Undo history is not kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct SessionState {
    pub project_id: String,
    pub active_path: Option<String>,
    pub layout: SessionLayout,
    pub tabs: Vec<SessionTab>,
}

/// Input of `draft_put`: the buffer's current text and the disk state it is based on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct DraftPut {
    pub project_id: String,
    pub path: String,
    pub text: String,
    /// The disk hash the edits started from; null = the file did not exist.
    pub base_hash: Option<String>,
    pub buffer: DocumentVersion,
    pub eol: Eol,
    pub bom: bool,
}

/// `draft_put` acknowledgement. `stored` is false when a later version of the
/// same buffer was already stored (an out-of-order write).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DraftAck {
    pub path: String,
    pub buffer: DocumentVersion,
    pub stored: bool,
}

/// Input of `draft_discard`. With `saved`, the draft goes only if it was taken
/// from that buffer generation at or before that version (a later edit keeps it);
/// without it, the user discarded the changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct DraftDiscard {
    pub project_id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub saved: Option<DocumentVersion>,
}

/// One entry of `draft_list`: unsaved text left by a previous session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RecoveryDraft {
    pub path: String,
    pub text: String,
    pub base_hash: Option<String>,
    pub eol: Eol,
    pub bom: bool,
    pub updated_at: String,
}
