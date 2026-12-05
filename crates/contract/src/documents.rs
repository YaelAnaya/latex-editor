use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum Eol {
    #[serde(rename = "LF")]
    Lf,
    #[serde(rename = "CRLF")]
    Crlf,
    #[serde(rename = "MIXED")]
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ReadOnlyReason {
    /// Not UTF-8: `text` is a decoded view; editing needs "Convert to UTF-8".
    NonUtf8,
}

/// BACKEND_SCHEMA §3 `DocumentSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DocumentSnapshot {
    pub path: String,
    pub text: String,
    /// SHA-256 of the bytes on disk; the base for saving and conflicts.
    pub disk_hash: String,
    pub eol: Eol,
    pub bom: bool,
    /// "UTF-8" or the legacy encoding the view was decoded from.
    pub encoding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read_only: Option<ReadOnlyReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ConvertUtf8Input {
    pub project_id: String,
    pub path: String,
    /// The hash the user saw when confirming; a changed file is not converted.
    pub expected_disk_hash: String,
}
