use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// Error taxonomy (BACKEND_SCHEMA §3). `invoke` rejects with an `AppError`; nothing is wrapped twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[ts(export)]
pub enum ErrorCode {
    InvalidArgument,
    PathDenied,
    NotFound,
    ProjectBusy,
    NotTrusted,
    ToolMissing,
    ToolFailed,
    Conflict,
    IoError,
    EncodingUnsupported,
    LimitExceeded,
    Timeout,
    Canceled,
    LspUnavailable,
    StaleVersion,
    SyncUnavailable,
    ArtifactInvalid,
    GitRestricted,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(untagged)]
#[ts(export)]
pub enum DetailValue {
    Text(String),
    Number(f64),
    Flag(bool),
}

/// User-facing text is looked up by `messageKey` in the frontend catalogue; `details`
/// carries parameters, never document content or Rust internals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AppError {
    pub code: ErrorCode,
    pub message_key: String,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub details: Option<BTreeMap<String, DetailValue>>,
}

impl AppError {
    pub fn new(code: ErrorCode, message_key: impl Into<String>) -> Self {
        Self {
            code,
            message_key: message_key.into(),
            retryable: false,
            details: None,
        }
    }

    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }

    pub fn detail(mut self, key: &str, value: DetailValue) -> Self {
        self.details
            .get_or_insert_with(BTreeMap::new)
            .insert(key.to_owned(), value);
        self
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message_key)
    }
}

impl std::error::Error for AppError {}
