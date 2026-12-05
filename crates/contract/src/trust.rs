use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ShellEscapeMode {
    Off,
    Restricted,
}

/// What a Project may run (ADR-0011). Derived by the backend from its Trust.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Capabilities {
    pub build: bool,
    pub git: bool,
    pub shell_escape: Option<ShellEscapeMode>,
    pub texlab_path: bool,
}

/// Trust changes the user can request; opening, templates and Locate are internal flows (M2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TrustChange {
    Grant,
    Revoke,
    EnableRestrictedShellEscape,
    DisableRestrictedShellEscape,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ProjectSetTrust {
    pub project_id: String,
    pub change: TrustChange,
    /// The second confirmation restricted shell-escape requires (ADR-0015).
    #[serde(default)]
    pub confirmed: bool,
}
