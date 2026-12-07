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
    /// Replaces the session and its tabs atomically. The viewer state is not
    /// touched: `session.viewer_json` is taken from `session` only when the
    /// row is created, and afterwards only [`Self::put_viewer`] writes it, so
    /// a session write never undoes a viewer write racing it.
    fn put(&self, session: &Session, updated_at: &str) -> Result<(), AppErrorKind>;
    fn get(&self, project_id: &ProjectId) -> Result<Option<Session>, AppErrorKind>;
    /// Replaces `session.viewer_json` (M5-02), creating the session row (no
    /// tabs, an empty layout) when there is none. The JSON is validated by
    /// the caller.
    fn put_viewer(
        &self,
        project_id: &ProjectId,
        viewer_json: &str,
        updated_at: &str,
    ) -> Result<(), AppErrorKind>;
    /// `session.viewer_json`, when a session row exists.
    fn get_viewer(&self, project_id: &ProjectId) -> Result<Option<String>, AppErrorKind>;
}

/// Port: where the user wants a copy written, asked in a native save dialog
/// (never a path from the renderer, TRD §9). Blocking: it waits for the user.
pub trait SaveDestination: Send + Sync {
    /// `suggested_name` is the proposed file name (`<Main Document stem>.pdf`).
    /// The absolute path chosen, or `None` when the dialog was canceled.
    fn choose(&self, suggested_name: &str) -> Option<std::path::PathBuf>;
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

/// The output stream of a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputChannel {
    Stdout,
    Stderr,
}

/// Receives a process's output as it arrives: raw bytes per channel, never
/// split into lines or decoded (console encodings vary; TRD §5). Called from
/// the supervisor's reader tasks, so it must be quick and must not block.
pub trait OutputSink: Send + Sync {
    fn chunk(&self, channel: OutputChannel, bytes: &[u8]);
    /// The channel reached its byte limit: later output is dropped.
    fn truncated(&self, _channel: OutputChannel) {}
}

/// Port: the process supervisor. Cancellation and timeout terminate the whole tree.
pub trait ProcessRunner: Send + Sync {
    /// Buffers the output: stdout up to `max_output_bytes`, stderr up to a quarter of it.
    fn run(
        &self,
        spec: ProcessSpec,
        cancel: Cancel,
    ) -> BoxFuture<'_, Result<ProcessOutcome, AppErrorKind>>;

    /// Like [`ProcessRunner::run`] with the same per-channel limits, but the
    /// output goes to `sink` as it arrives instead of being buffered: the
    /// outcome's `stdout`/`stderr` stay empty and `truncated` tells whether a
    /// limit was reached. The default buffers and forwards at the end.
    fn run_streaming(
        &self,
        spec: ProcessSpec,
        cancel: Cancel,
        sink: std::sync::Arc<dyn OutputSink>,
    ) -> BoxFuture<'_, Result<ProcessOutcome, AppErrorKind>> {
        Box::pin(async move {
            let mut o = self.run(spec, cancel).await?;
            for (channel, text) in [
                (OutputChannel::Stdout, std::mem::take(&mut o.stdout)),
                (OutputChannel::Stderr, std::mem::take(&mut o.stderr)),
            ] {
                if !text.is_empty() {
                    sink.chunk(channel, text.as_bytes());
                }
            }
            Ok(o)
        })
    }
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
    /// The TeX bin directory the states refer to (absolute); `None` when there is none.
    fn texbin(&self) -> Option<std::path::PathBuf>;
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
    /// `build.manifest_key`: the cache key of the Build's manifest (M4-02);
    /// `None` clears it when the manifest of a failed or canceled Build is discarded.
    fn set_manifest_key(
        &self,
        build_id: &str,
        manifest_key: Option<&str>,
    ) -> Result<(), AppErrorKind>;
    /// `build.log_key` / `build.log_truncated`: where the Build's log was kept
    /// (relative to the Project's cache directory) and whether it hit its cap (M4-04).
    fn set_log(
        &self,
        _build_id: &str,
        _log_key: &str,
        _truncated: bool,
    ) -> Result<(), AppErrorKind> {
        Ok(())
    }
    /// The Build's kept log was pruned: `build.log_key` back to NULL (M4-04).
    fn clear_log(&self, _build_id: &str) -> Result<(), AppErrorKind> {
        Ok(())
    }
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
    /// "Clean and rebuild": empty the output directory before compiling (M4-02).
    pub clean: bool,
    /// The TeX tools the gate judged ready.
    pub toolchain: BuildToolchain,
}

/// The TeX bin directory a Build runs latexmk and the engine from (absolute,
/// the one the gate checked) and the versions the last detection reported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildToolchain {
    pub texbin: std::path::PathBuf,
    pub versions: ToolVersions,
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
    /// False when no runner can enforce the process policy here (no runner
    /// wired, or a platform without process-tree termination): requests are
    /// refused before anything starts.
    fn available(&self) -> bool;
    fn execute(
        &self,
        job: BuildJob,
        cancel: Cancel,
        progress: BuildProgress,
    ) -> BoxFuture<'_, domain::build::Outcome>;
}

/// `schemaVersion` of the Build manifest (BACKEND_SCHEMA §6).
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// One file of the snapshot: its Project-relative path (the same relative to
/// the snapshot root) and the SHA-256 of the bytes that were copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    pub path: String,
    pub sha256: String,
}

/// Tool versions of the Build as the last toolchain detection reported them
/// (M4-03); `None` when the tool was not detected with a version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolVersions {
    pub latexmk: Option<String>,
    pub engine: Option<String>,
}

/// What one Build compiled (BACKEND_SCHEMA §6). Generated by the backend only,
/// never accepted from the UI. Keys are relative to the Project's cache
/// directory (`appCache/projects/<projectId>/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildManifest {
    pub build_id: String,
    pub project_id: ProjectId,
    pub root_tex: String,
    pub engine: domain::magic::Engine,
    pub shell_escape: domain::trust::ShellEscape,
    /// Sorted by path.
    pub entries: Vec<ManifestEntry>,
    pub main_key: String,
    /// `main/<mainKey>/src`.
    pub snapshot_root_key: String,
    /// `main/<mainKey>/src/<Main Document dir>/_latex-editor-out`.
    pub output_root_key: String,
    pub tools: ToolVersions,
}

/// Counters of one snapshot preparation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncStats {
    /// Files copied into the snapshot (new or changed).
    pub copied: usize,
    /// Entries removed from the snapshot (gone from the Project, or left there by a Build).
    pub deleted: usize,
    pub unchanged: usize,
    /// Symlinks, special files and names that can't be addressed, not copied.
    pub skipped: usize,
    /// 1, or 2 when the Project changed during the first pass.
    pub attempts: u32,
    /// The output directory was emptied: "Clean and rebuild", or the engine
    /// or shell-escape mode differs from the Build that last used it.
    pub cleaned: bool,
}

/// A frozen copy of the Project ready to compile (ADR-0012). The workspace
/// operation lock is already released: nothing here is held while compiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSnapshot {
    /// Absolute snapshot root (`…/main/<mainKey>/src`).
    pub src_dir: std::path::PathBuf,
    /// The Main Document's directory in the snapshot: the compile `cwd` (latexmk `-cd`).
    pub cwd: std::path::PathBuf,
    /// The Main Document relative to `cwd` (its file name).
    pub root_rel: String,
    /// Absolute output directory (`<cwd>/_latex-editor-out`), persistent between Builds.
    pub out_dir: std::path::PathBuf,
    /// The output directory relative to `cwd` (latexmk `-outdir`).
    pub out_dir_rel: String,
    pub manifest: BuildManifest,
    /// `build.manifest_key`: where the manifest was written, relative to the Project's cache directory.
    pub manifest_key: String,
    pub stats: SyncStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotLimit {
    Files(u64),
    Bytes(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotError {
    /// More than the file or byte limit (`LIMIT_EXCEEDED`).
    LimitExceeded(SnapshotLimit),
    /// A file kept changing while it was copied, also on the retry (`CONFLICT`, retryable).
    SourceChanged {
        path: String,
    },
    /// The Main Document is not a regular file of the Project (`NOT_FOUND`).
    MainDocumentMissing,
    /// Two Project paths that only differ in letter case or Unicode
    /// normalization would be one file in the cache (`PATH_DENIED`).
    NameCollision {
        first: String,
        second: String,
    },
    Canceled,
    Io {
        operation: &'static str,
        message: String,
    },
}

impl SnapshotError {
    /// The `AppError` code recorded in `build.error_code`.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::LimitExceeded(_) => "LIMIT_EXCEEDED",
            Self::SourceChanged { .. } => "CONFLICT",
            Self::MainDocumentMissing => "NOT_FOUND",
            Self::NameCollision { .. } => "PATH_DENIED",
            Self::Canceled => "CANCELED",
            Self::Io { .. } => "IO_ERROR",
        }
    }

    /// Trying again may succeed without the user changing anything.
    pub fn retryable(&self) -> bool {
        matches!(self, Self::SourceChanged { .. } | Self::Io { .. })
    }
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LimitExceeded(SnapshotLimit::Files(n)) => {
                write!(f, "the Project has more than {n} files to build")
            }
            Self::LimitExceeded(SnapshotLimit::Bytes(n)) => {
                write!(f, "the Project's files add up to more than {n} bytes")
            }
            Self::SourceChanged { path } => {
                write!(f, "{path} kept changing while the Build was being prepared")
            }
            Self::MainDocumentMissing => write!(f, "the Main Document is not in the Project"),
            Self::NameCollision { first, second } => write!(
                f,
                "{first} and {second} differ only in letter case or accents and can't both be built"
            ),
            Self::Canceled => write!(f, "canceled"),
            Self::Io { operation, message } => write!(f, "{operation}: {message}"),
        }
    }
}

/// Port: the persistent snapshot of a Project per Main Document (M4-02,
/// ADR-0012). Blocking: run it off the async runtime. It holds the workspace
/// operation lock while syncing and releases it before returning.
pub trait Snapshotter: Send + Sync {
    /// Syncs the Project into the Main Document's snapshot, empties the output
    /// directory when `job.plan.clean`, and writes the manifest.
    fn prepare(&self, job: &BuildJob, cancel: &Cancel) -> Result<PreparedSnapshot, SnapshotError>;
    /// The Build failed or was canceled: removes its manifest, and its
    /// Artifact directory when nothing else is in it.
    fn discard(&self, project: &ProjectId, build_id: &str);
}

/// Port: compiles a prepared snapshot (latexmk, M4-03). It reports `running`
/// and `validating`; the snapshot is already frozen and no lock is held.
pub trait BuildRunner: Send + Sync {
    fn available(&self) -> bool;
    fn run(
        &self,
        job: BuildJob,
        snapshot: PreparedSnapshot,
        cancel: Cancel,
        progress: BuildProgress,
    ) -> BoxFuture<'_, domain::build::Outcome>;
}
