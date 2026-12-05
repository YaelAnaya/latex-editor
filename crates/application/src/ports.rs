//! Ports implemented by infrastructure adapters.

use crate::error::AppErrorKind;
use domain::ids::ProjectId;
use domain::project::{Project, Session};

pub trait Clock: Send + Sync {
    /// Current time, UTC ISO 8601 (`2026-12-05T10:00:00Z`).
    fn now_utc(&self) -> String;
}

pub trait ProjectRepository: Send + Sync {
    fn upsert(&self, project: &Project) -> Result<(), AppErrorKind>;
    fn get(&self, id: &ProjectId) -> Result<Option<Project>, AppErrorKind>;
    fn find_by_root_key(&self, root_key: &str) -> Result<Option<Project>, AppErrorKind>;
    /// Most recently opened first.
    fn list_recent(&self, limit: u32) -> Result<Vec<Project>, AppErrorKind>;
    fn set_trusted(&self, id: &ProjectId, trusted: bool) -> Result<(), AppErrorKind>;
    fn delete(&self, id: &ProjectId) -> Result<(), AppErrorKind>;
}

pub trait SessionRepository: Send + Sync {
    /// Replaces the session and its tabs atomically.
    fn put(&self, session: &Session, updated_at: &str) -> Result<(), AppErrorKind>;
    fn get(&self, project_id: &ProjectId) -> Result<Option<Session>, AppErrorKind>;
}

/// Cancellation flag shared with a running process; the runner polls it.
#[derive(Debug, Clone, Default)]
pub struct Cancel(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// A closed process invocation: absolute program, fixed argv, explicit
/// environment (nothing inherited), working directory, limits. Built only by
/// application code; never from IPC input (TRD §9).
#[derive(Debug, Clone)]
pub struct ProcessSpec {
    pub program: std::path::PathBuf,
    pub args: Vec<std::ffi::OsString>,
    pub env: Vec<(String, std::ffi::OsString)>,
    pub cwd: std::path::PathBuf,
    pub timeout: std::time::Duration,
    pub max_output_bytes: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessOutcome {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub timed_out: bool,
    pub canceled: bool,
}

impl ProcessOutcome {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out && !self.canceled
    }
}

pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Port: the process supervisor. Cancellation and timeout terminate the whole tree.
pub trait ProcessRunner: Send + Sync {
    fn run(
        &self,
        spec: ProcessSpec,
        cancel: Cancel,
    ) -> BoxFuture<'_, Result<ProcessOutcome, AppErrorKind>>;
}

/// Port: per-Project Trust persistence (project.trusted + project_settings.shell_escape).
pub trait TrustRepository: Send + Sync {
    fn get(&self, id: &ProjectId) -> Result<Option<domain::trust::Trust>, AppErrorKind>;
    fn set(&self, id: &ProjectId, trust: domain::trust::Trust) -> Result<(), AppErrorKind>;
}

/// Port: the user-chosen TeX bin directory (None = platform default).
pub trait ToolchainConfig: Send + Sync {
    fn texbin(&self) -> Result<Option<String>, AppErrorKind>;
    fn set_texbin(&self, dir: Option<&str>) -> Result<(), AppErrorKind>;
}
