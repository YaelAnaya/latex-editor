//! Workspace use cases (FR-01, APP_FLOW §2): open, reopen, create, locate a
//! Project, and choose its Main Document.

use crate::error::AppErrorKind;
use crate::ports::{
    Clock, FolderError, FolderLocks, IdGenerator, LockHeld, MainDocumentRepository, ProjectFolders,
    ProjectRepository, TrustRepository,
};
use domain::ids::ProjectId;
use domain::project::Project;
use domain::template::{self, TemplateOptions};
use domain::trust::Trust;
use std::any::Any;
use std::path::Path;

pub struct Deps<'a> {
    pub projects: &'a dyn ProjectRepository,
    pub main_doc: &'a dyn MainDocumentRepository,
    pub trust: &'a dyn TrustRepository,
    pub folders: &'a dyn ProjectFolders,
    pub locks: &'a dyn FolderLocks,
    pub clock: &'a dyn Clock,
    pub ids: &'a dyn IdGenerator,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceState {
    pub project: Project,
    pub main_document: Option<String>,
    /// Main Document candidates when none is chosen yet (never picked silently among several).
    pub candidates: Vec<String>,
    /// First open of a folder: ask whether to trust it (APP_FLOW §2.5).
    pub trust_prompt: bool,
}

pub struct Opened {
    pub state: WorkspaceState,
    /// Holds the Project Folder lock while the Workspace is open.
    pub lock: Box<dyn Any + Send>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    FolderNotFound,
    NotADirectory,
    /// Another copy of the app has this folder open.
    Locked,
    /// Create: the folder already has content.
    NotEmpty,
    /// Locate: the folder already belongs to another Project.
    FolderInUse,
    /// Reopen: a different folder now sits at the remembered path; Locate it instead.
    FolderReplaced,
    ProjectNotFound,
    InvalidMainDocument(String),
    Storage(AppErrorKind),
}

impl From<AppErrorKind> for WorkspaceError {
    fn from(e: AppErrorKind) -> Self {
        Self::Storage(e)
    }
}

fn folder_err(e: FolderError) -> WorkspaceError {
    match e {
        FolderError::NotFound => WorkspaceError::FolderNotFound,
        FolderError::NotADirectory => WorkspaceError::NotADirectory,
        FolderError::Io(m) => WorkspaceError::Storage(AppErrorKind::Io {
            operation: "access project folder",
            message: m,
        }),
    }
}

fn locked(_: LockHeld) -> WorkspaceError {
    WorkspaceError::Locked
}

fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The stored Main Document if it still exists; otherwise the single candidate; otherwise ask.
fn resolve_main(d: &Deps, p: &Project) -> Result<(Option<String>, Vec<String>), WorkspaceError> {
    let root = Path::new(&p.root_path);
    if let Some(m) = d.main_doc.get(&p.id)?
        && d.folders.is_file(root, &m)
    {
        return Ok((Some(m), Vec::new()));
    }
    let candidates = d.folders.main_candidates(root).map_err(folder_err)?;
    if candidates.len() == 1 {
        d.main_doc.set(&p.id, Some(&candidates[0]))?;
        return Ok((Some(candidates[0].clone()), Vec::new()));
    }
    d.main_doc.set(&p.id, None)?;
    Ok((None, candidates))
}

fn opened(
    d: &Deps,
    project: Project,
    lock: Box<dyn Any + Send>,
    trust_prompt: bool,
) -> Result<Opened, WorkspaceError> {
    let (main_document, candidates) = resolve_main(d, &project)?;
    Ok(Opened {
        state: WorkspaceState {
            project,
            main_document,
            candidates,
            trust_prompt,
        },
        lock,
    })
}

/// "Open folder": an existing Project keeps its id and data; a new one starts untrusted.
pub fn open_folder(d: &Deps, path: &Path) -> Result<Opened, WorkspaceError> {
    let key = d.folders.key(path).map_err(folder_err)?;
    let lock = d.locks.acquire(&key).map_err(locked)?;
    let now = d.clock.now_utc();
    let root_path = path.to_string_lossy().into_owned();
    if let Some(mut p) = d.projects.find_by_root_key(&key)? {
        p.root_path = root_path; // the folder may have moved within the volume
        p.last_opened_at = now;
        d.projects.upsert(&p)?;
        return opened(d, p, lock, false);
    }
    let id = ProjectId::parse(&d.ids.new_id()).map_err(|_| AppErrorKind::Internal {
        message: "id generator".into(),
    })?;
    let p = Project {
        id,
        root_path,
        root_key: key,
        display_name: display_name(path),
        trusted: false,
        created_at: now.clone(),
        last_opened_at: now,
    };
    d.projects.upsert(&p)?;
    opened(d, p, lock, true)
}

/// Reopen from recents. A different folder at the same path is not trusted by inheritance.
pub fn open_recent(d: &Deps, id: &ProjectId) -> Result<Opened, WorkspaceError> {
    let mut p = d.projects.get(id)?.ok_or(WorkspaceError::ProjectNotFound)?;
    let root = Path::new(&p.root_path);
    if !d.folders.exists(root) {
        return Err(WorkspaceError::FolderNotFound);
    }
    let key = d.folders.key(root).map_err(folder_err)?;
    if key != p.root_key {
        return Err(WorkspaceError::FolderReplaced);
    }
    let lock = d.locks.acquire(&key).map_err(locked)?;
    p.last_opened_at = d.clock.now_utc();
    d.projects.upsert(&p)?;
    opened(d, p, lock, false)
}

/// "Create Project" from the template into an empty folder; born with Trust.
pub fn create(
    d: &Deps,
    path: &Path,
    title: &str,
    options: TemplateOptions,
) -> Result<Opened, WorkspaceError> {
    if !d.folders.is_empty(path).map_err(folder_err)? {
        return Err(WorkspaceError::NotEmpty);
    }
    let key = d.folders.key(path).map_err(folder_err)?;
    let lock = d.locks.acquire(&key).map_err(locked)?;
    let title = if title.trim().is_empty() {
        display_name(path)
    } else {
        title.trim().chars().take(200).collect()
    };
    d.folders
        .write_new(path, &template::files(&title, options))
        .map_err(folder_err)?;
    let now = d.clock.now_utc();
    let id = ProjectId::parse(&d.ids.new_id()).map_err(|_| AppErrorKind::Internal {
        message: "id generator".into(),
    })?;
    let p = Project {
        id,
        root_path: path.to_string_lossy().into_owned(),
        root_key: key,
        display_name: title,
        trusted: true,
        created_at: now.clone(),
        last_opened_at: now,
    };
    // A previously registered Project for this folder would be stale metadata; the folder was empty.
    if let Some(old) = d.projects.find_by_root_key(&p.root_key)? {
        d.projects.delete(&old.id)?;
    }
    d.projects.upsert(&p)?;
    d.trust.set(
        &p.id,
        Trust::Trusted {
            restricted_shell_escape: false,
        },
    )?;
    d.main_doc.set(&p.id, Some("main.tex"))?;
    opened(d, p, lock, false)
}

/// "Locate" a moved Project Folder: same Project (session, drafts, artifacts), Trust reset.
pub fn locate(d: &Deps, id: &ProjectId, path: &Path) -> Result<Opened, WorkspaceError> {
    let mut p = d.projects.get(id)?.ok_or(WorkspaceError::ProjectNotFound)?;
    let key = d.folders.key(path).map_err(folder_err)?;
    if let Some(other) = d.projects.find_by_root_key(&key)?
        && other.id != p.id
    {
        return Err(WorkspaceError::FolderInUse);
    }
    let lock = d.locks.acquire(&key).map_err(locked)?;
    p.root_path = path.to_string_lossy().into_owned();
    p.root_key = key;
    p.trusted = false;
    p.last_opened_at = d.clock.now_utc();
    d.projects.upsert(&p)?;
    d.trust.set(&p.id, Trust::Untrusted)?;
    opened(d, p, lock, true)
}

/// Explicit Main Document choice: a relative `.tex` file inside the Project.
pub fn set_main_document(
    d: &Deps,
    id: &ProjectId,
    rel: &str,
) -> Result<WorkspaceState, WorkspaceError> {
    let p = d.projects.get(id)?.ok_or(WorkspaceError::ProjectNotFound)?;
    domain::paths::validate(rel)
        .map_err(|e| WorkspaceError::InvalidMainDocument(format!("{e:?}")))?;
    if !rel.to_ascii_lowercase().ends_with(".tex")
        || !d.folders.is_file(Path::new(&p.root_path), rel)
    {
        return Err(WorkspaceError::InvalidMainDocument(
            "not an existing .tex file".into(),
        ));
    }
    d.main_doc.set(&p.id, Some(rel))?;
    Ok(WorkspaceState {
        project: p,
        main_document: Some(rel.to_owned()),
        candidates: Vec::new(),
        trust_prompt: false,
    })
}

/// Recents, most recent first, with whether the folder is gone.
pub fn recents(d: &Deps, limit: u32) -> Result<Vec<(Project, bool)>, WorkspaceError> {
    Ok(d.projects
        .list_recent(limit)?
        .into_iter()
        .map(|p| {
            let missing = !d.folders.exists(Path::new(&p.root_path));
            (p, missing)
        })
        .collect())
}
