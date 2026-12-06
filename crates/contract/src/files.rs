use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum FileKind {
    File,
    Dir,
    /// Listed, never opened or edited (MVP).
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FileEntry {
    pub name: String,
    /// Project-relative, `/`-separated.
    pub path: String,
    pub kind: FileKind,
}

/// A Project-relative path in the open Project ("" = the Project Folder itself, for listing).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct FsPathInput {
    pub project_id: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum NewEntryKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct FsCreateInput {
    pub project_id: String,
    pub path: String,
    pub kind: NewEntryKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct FsRenameInput {
    pub project_id: String,
    pub from: String,
    pub to: String,
}

/// What a delete would remove; the user confirms `total` (APP_FLOW §3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeletePreview {
    /// First entries, for display.
    pub paths: Vec<String>,
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct FsDeleteInput {
    pub project_id: String,
    pub path: String,
    /// The `total` the user confirmed; the delete aborts if the contents changed.
    pub expected_entries: u32,
}

/// Event name of the Project watcher stream (`EventEnvelope<FsChanged>`).
pub const FS_CHANGED_EVENT: &str = "workspace://fs-changed";

/// What is at a changed path now (resolved after the debounce, not the raw OS event).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum FsChangeKind {
    File,
    Dir,
    Removed,
    /// Symlink or special file: only its listing is refreshed.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FsChange {
    /// Project-relative, `/`-separated ("" = the Project Folder itself).
    pub path: String,
    pub kind: FsChangeKind,
    /// SHA-256 of a regular file up to the 5 MiB text limit: equal to the buffer's
    /// base hash means nothing new (our own save, or a touch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disk_hash: Option<String>,
}

/// One debounced batch. `rescan`: events were lost (overflow, burst or watcher
/// error); refresh every listing and re-check every open buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FsChanged {
    pub changes: Vec<FsChange>,
    pub rescan: bool,
}
