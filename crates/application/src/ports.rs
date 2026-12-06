//! Ports implemented by infrastructure adapters.

use crate::error::AppErrorKind;
use domain::ids::ProjectId;
use domain::project::{Draft, Project, Session};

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

/// Recovery Drafts, one per (Project, path).
pub trait DraftRepository: Send + Sync {
    /// Stores the draft unless the stored one is a later version of the same
    /// buffer generation (writes can arrive out of order). False when ignored.
    fn put(&self, draft: &Draft) -> Result<bool, AppErrorKind>;
    fn list(&self, project_id: &ProjectId) -> Result<Vec<Draft>, AppErrorKind>;
    /// Deletes the draft. With `saved` (generation, version), only if it was taken
    /// from that generation at or before that version: a later edit keeps it.
    fn discard(
        &self,
        project_id: &ProjectId,
        path: &str,
        saved: Option<(&str, u32)>,
    ) -> Result<bool, AppErrorKind>;
    /// Number of drafts per Project id.
    fn counts(&self) -> Result<std::collections::HashMap<String, u32>, AppErrorKind>;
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

/// Port: the active Main Document per Project (relative `.tex` path).
pub trait MainDocumentRepository: Send + Sync {
    fn get(&self, id: &ProjectId) -> Result<Option<String>, AppErrorKind>;
    fn set(&self, id: &ProjectId, rel: Option<&str>) -> Result<(), AppErrorKind>;
}

/// Port: new UUIDs (v4, lowercase canonical).
pub trait IdGenerator: Send + Sync {
    fn new_id(&self) -> String;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderError {
    NotFound,
    NotADirectory,
    Io(String),
}

/// Port: what the workspace needs from Project Folders on disk.
pub trait ProjectFolders: Send + Sync {
    /// Stable identity (device + inode on Unix) for `project.root_key`.
    fn key(&self, path: &std::path::Path) -> Result<String, FolderError>;
    fn exists(&self, path: &std::path::Path) -> bool;
    /// True if the folder has nothing but OS metadata files (`.DS_Store`…).
    fn is_empty(&self, path: &std::path::Path) -> Result<bool, FolderError>;
    /// Writes new files only (never overwrites), through the path policy.
    fn write_new(
        &self,
        path: &std::path::Path,
        files: &[(&str, String)],
    ) -> Result<(), FolderError>;
    /// `.tex` files that look like Main Documents (`\documentclass`).
    fn main_candidates(&self, path: &std::path::Path) -> Result<Vec<String>, FolderError>;
    fn is_file(&self, path: &std::path::Path, rel: &str) -> bool;
}

/// Port: the per-folder lock; the returned guard holds it until dropped.
pub trait FolderLocks: Send + Sync {
    fn acquire(&self, key: &str) -> Result<Box<dyn std::any::Any + Send>, LockHeld>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockHeld;

/// Port: the Project's Build settings (`project_settings`, defaults when no row exists).
pub trait ProjectSettingsRepository: Send + Sync {
    fn get(&self, id: &ProjectId) -> Result<domain::build::BuildSettings, AppErrorKind>;
    fn set(
        &self,
        id: &ProjectId,
        settings: &domain::build::BuildSettings,
    ) -> Result<(), AppErrorKind>;
}

/// Port: the leading text of a Project file, read through the path policy.
/// Magic comments live in the first lines; `None` if it can't be read.
pub trait SourceReader: Send + Sync {
    fn head(&self, root: &std::path::Path, rel: &str) -> Option<String>;
}

/// Port: whether a TeX tool can be used, without running anything.
pub trait ToolReadiness: Send + Sync {
    fn state(&self, tool: &str) -> domain::toolchain::ToolState;
}

/// One row of the `build` table as it is created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRecord {
    pub id: String,
    pub project_id: ProjectId,
    pub root_tex: String,
    pub engine: domain::magic::Engine,
    pub trigger: domain::build::Trigger,
    pub status: domain::build::Status,
    pub started_at: String,
}

/// Port: durable Build history (`build` table). Only durable statuses are written.
pub trait BuildRepository: Send + Sync {
    fn insert(&self, record: &BuildRecord) -> Result<(), AppErrorKind>;
    /// `finished_at` is set with a terminal status.
    fn update(
        &self,
        build_id: &str,
        status: domain::build::Status,
        finished_at: Option<&str>,
        error_code: Option<&str>,
    ) -> Result<(), AppErrorKind>;
}

/// What one Build compiles (decided when it is requested; never from IPC input).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildPlan {
    pub project_id: ProjectId,
    /// The Project Folder (absolute).
    pub project_root: std::path::PathBuf,
    /// Validated, Project-relative `.tex` path.
    pub main_document: String,
    /// The active file the request was made from (re-resolved when a queued request starts).
    pub active_path: Option<String>,
    pub engine: domain::magic::Engine,
    pub shell_escape: domain::trust::ShellEscape,
    pub timeout: std::time::Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildJob {
    pub build_id: String,
    pub trigger: domain::build::Trigger,
    pub plan: BuildPlan,
}

/// Reports the phases a Build goes through (running, validating).
pub type BuildProgress = std::sync::Arc<dyn Fn(domain::build::Phase) + Send + Sync>;

/// Port: runs one Build (snapshot M4-02, latexmk M4-03). Cancellation stops the
/// whole process tree and answers `Canceled`; it never holds workspace locks
/// while compiling.
pub trait BuildExecutor: Send + Sync {
    /// False until a real runner is wired: requests are refused before anything starts.
    fn available(&self) -> bool;
    fn execute(
        &self,
        job: BuildJob,
        cancel: Cancel,
        progress: BuildProgress,
    ) -> BoxFuture<'_, domain::build::Outcome>;
}
