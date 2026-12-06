//! Language server status (TRD §4, M3-01).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Event carrying `LspStatus` in the event envelope.
pub const LSP_STATE_EVENT: &str = "workspace://lsp-state";

/// TRD §4 states. `degraded`: the server died and is being restarted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum LspStateKind {
    Stopped,
    Starting,
    Ready,
    Degraded,
    Failed,
}

/// Result of `lsp_start` / `lsp_stop` / `lsp_restart` and payload of `workspace://lsp-state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LspStatus {
    pub state: LspStateKind,
    /// Why it isn't running (failed): a message key such as `lsp.missing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}
