use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AppInfo {
    pub name: String,
    pub identifier: String,
    pub version: String,
}

/// Input of `log_csp_violation`; strings are bounded by the handler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct CspViolation {
    pub directive: String,
    pub blocked: String,
    pub source: String,
}

/// Input of `system_open_url` (M5-02): an external link of the PDF the user
/// confirmed. Only `http`, `https` and `mailto` URLs (at most 2048 bytes,
/// none of the characters `domain::link` forbids, no `\` in `http(s)`, only
/// the `to`/`cc`/`bcc`/`subject`/`body` fields in `mailto`) already in their
/// normalized form (`new URL(u).href`, what the confirmation showed) are
/// opened, in the system's default handler; the backend validates again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct OpenUrlInput {
    pub url: String,
}
