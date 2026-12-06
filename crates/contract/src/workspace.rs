use crate::build::ProjectSettings;
use crate::trust::Capabilities;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectSummary {
    pub id: String,
    pub display_name: String,
    pub root_path: String,
    pub last_opened_at: String,
    pub trusted: bool,
    /// The folder is gone: offer "Locate".
    pub missing: bool,
    /// Recovery Drafts left by a previous session (unsaved changes to review).
    pub recovery_drafts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceState {
    pub project: ProjectSummary,
    pub main_document: Option<String>,
    /// Main Document candidates when none is chosen yet.
    pub candidates: Vec<String>,
    /// First open of this folder: ask whether to trust it.
    pub trust_prompt: bool,
    pub capabilities: Capabilities,
    /// Build settings (M4-01).
    pub settings: ProjectSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum TemplateLanguage {
    Es,
    En,
}

/// Input of `project_create_dialog`; the folder itself is chosen in a native dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct CreateProjectInput {
    pub title: String,
    pub language: TemplateLanguage,
    pub bibliography: bool,
    pub git: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct SetMainDocumentInput {
    pub project_id: String,
    pub path: String,
}
