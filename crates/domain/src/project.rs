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
    pub viewer_json: String,
    pub tabs: Vec<SessionTab>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionTab {
    pub relative_path: String,
    pub cursor_line: u32,
    pub cursor_character: u32,
    pub scroll_top: f64,
}
