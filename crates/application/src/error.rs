//! Application-level failures. The shell maps them to the IPC `AppError` taxonomy
//! in one place (src-tauri/src/errors.rs); nothing here knows about IPC.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppErrorKind {
    InvalidArgument {
        field: &'static str,
        reason: String,
    },
    NotFound {
        what: &'static str,
    },
    Io {
        operation: &'static str,
        message: String,
    },
    Internal {
        message: String,
    },
}

impl std::fmt::Display for AppErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for AppErrorKind {}
