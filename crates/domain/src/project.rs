//! Project metadata (BACKEND_SCHEMA §2). The Project Folder itself is the user's;
//! this is only what the app remembers about it.

use crate::ids::ProjectId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: ProjectId,
    /// Absolute path as the user chose it.
    pub root_path: String,
    /// Canonical key normalized per OS/volume rules; unique per Project Folder.
    pub root_key: String,
    pub display_name: String,
    pub trusted: bool,
    /// UTC ISO 8601.
    pub created_at: String,
    pub last_opened_at: String,
}

/// What a Workspace restores (APP_FLOW §2.6): panels, tabs and viewer state.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub project_id: ProjectId,
    pub active_path: Option<String>,
    pub layout_json: String,
    /// The PDF viewer state per Main Document (M5-02). Written on its own
    /// (`viewer_state_put`): a session write only seeds it on a new row.
    pub viewer_json: String,
    pub tabs: Vec<SessionTab>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionTab {
    pub relative_path: String,
    pub cursor_line: u32,
    pub cursor_character: u32,
    /// Where the selection starts (line, UTF-16 character); None = collapsed at the cursor.
    pub anchor: Option<(u32, u32)>,
    pub scroll_top: f64,
}

/// Unsaved buffer text kept for crash recovery (FR-12, BACKEND_SCHEMA §2).
/// `base_hash` is the disk state the edits started from (None: the file did not
/// exist); generation + version identify the buffer state it was taken from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub project_id: ProjectId,
    pub relative_path: String,
    pub base_hash: Option<String>,
    pub content: String,
    /// "LF", "CRLF" or "MIXED".
    pub eol: String,
    pub bom: bool,
    pub editor_generation: String,
    pub buffer_version: u32,
    pub updated_at: String,
}
