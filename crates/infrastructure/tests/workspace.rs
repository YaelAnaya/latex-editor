//! Workspace use cases over the real adapters (SQLite, disk, locks), FR-01.
#![allow(clippy::unwrap_used)] // test helpers

use application::ports::TrustRepository;
use application::workspace::{self, Deps, WorkspaceError};
use domain::template::{TemplateLanguage, TemplateOptions};
use domain::trust::{Trust, TrustEvent};
use infrastructure::clock::FixedClock;
use infrastructure::db::Database;
use infrastructure::db::project_settings::SqliteMainDocument;
use infrastructure::db::projects::SqliteProjects;
use infrastructure::db::trust::SqliteTrust;
use infrastructure::folders::{DiskFolders, DiskLocks, UuidV4};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Env {
    tmp: tempfile::TempDir,
    projects: SqliteProjects,
    main_doc: SqliteMainDocument,
    trust: SqliteTrust,
    locks: DiskLocks,
    clock: FixedClock,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&tmp.path().join("data/workspace.sqlite3")).unwrap());
        Env {
            projects: SqliteProjects::new(db.clone()),
            main_doc: SqliteMainDocument::new(db.clone()),
            trust: SqliteTrust::new(db),
            locks: DiskLocks(tmp.path().join("data/locks")),
            clock: FixedClock("2026-12-05T10:00:00Z".into()),
            tmp,
        }
    }
    fn deps(&self) -> Deps<'_> {
        Deps {
            projects: &self.projects,
            main_doc: &self.main_doc,
            trust: &self.trust,
            folders: &DiskFolders,
            locks: &self.locks,
            clock: &self.clock,
            ids: &UuidV4,
        }
    }
    fn folder(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let p = self.tmp.path().join(name);
        std::fs::create_dir_all(&p).unwrap();
        for (rel, text) in files {
            let f = p.join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        p
    }
}

const MAIN: &str = "\\documentclass{article}\n\\begin{document}x\\end{document}\n";
const OPTS: TemplateOptions = TemplateOptions {
    language: TemplateLanguage::Spanish,
    bibliography: true,
    git: false,
};

#[test]
fn open_folder_creates_untrusted_project_then_reopens_it_and_locks() {
    let env = Env::new();
    let dir = env.folder(
        "Tésis con espacios",
        &[("main.tex", MAIN), ("capítulos/intro.tex", "\\section{x}")],
    );
    let first = workspace::open_folder(&env.deps(), &dir).unwrap();
    let s = &first.state;
    assert!(
        !s.project.trusted && s.trust_prompt,
        "a new folder starts untrusted and asks"
    );
    assert_eq!(
        (s.main_document.as_deref(), s.project.display_name.as_str()),
        (Some("main.tex"), "Tésis con espacios")
    );
    assert!(
        matches!(
            workspace::open_folder(&env.deps(), &dir),
            Err(WorkspaceError::Locked)
        ),
        "second open while the lock is held"
    );
    let id = s.project.id.clone();
    drop(first);
    let again = workspace::open_folder(&env.deps(), &dir).unwrap();
    assert_eq!(again.state.project.id, id, "same folder, same Project");
    assert!(!again.state.trust_prompt);
}

#[test]
fn several_candidates_require_an_explicit_main_document() {
    let env = Env::new();
    let dir = env.folder(
        "multi",
        &[
            ("thesis.tex", MAIN),
            ("slides.tex", MAIN),
            ("ch/intro.tex", "\\section{x}"),
            ("notes.txt", ""),
        ],
    );
    let o = workspace::open_folder(&env.deps(), &dir).unwrap();
    assert_eq!(o.state.main_document, None, "never picked silently");
    assert_eq!(o.state.candidates, ["slides.tex", "thesis.tex"]);
    let id = o.state.project.id.clone();
    for bad in ["../x.tex", "notes.txt", "missing.tex", ".git/x.tex"] {
        assert!(
            matches!(
                workspace::set_main_document(&env.deps(), &id, bad),
                Err(WorkspaceError::InvalidMainDocument(_))
            ),
            "{bad}"
        );
    }
    assert_eq!(
        workspace::set_main_document(&env.deps(), &id, "ch/intro.tex")
            .unwrap()
            .main_document
            .as_deref(),
        Some("ch/intro.tex"),
        "any .tex can be chosen"
    );
    drop(o);
    assert_eq!(
        workspace::open_recent(&env.deps(), &id)
            .unwrap()
            .state
            .main_document
            .as_deref(),
        Some("ch/intro.tex"),
        "remembered"
    );
}

#[test]
fn create_never_overwrites_and_is_born_trusted() {
    let env = Env::new();
    let busy = env.folder("busy", &[("main.tex", "mine")]);
    assert!(matches!(
        workspace::create(&env.deps(), &busy, "x", OPTS),
        Err(WorkspaceError::NotEmpty)
    ));
    assert_eq!(
        std::fs::read_to_string(busy.join("main.tex")).unwrap(),
        "mine"
    );
    let empty = env.folder("nuevo", &[(".DS_Store", "")]);
    let o = workspace::create(&env.deps(), &empty, "Mi tesis", OPTS).unwrap();
    assert!(o.state.project.trusted && !o.state.trust_prompt);
    assert_eq!(o.state.main_document.as_deref(), Some("main.tex"));
    assert_eq!(
        env.trust.get(&o.state.project.id).unwrap(),
        Some(Trust::Trusted {
            restricted_shell_escape: false
        })
    );
    let main = std::fs::read_to_string(empty.join("main.tex")).unwrap();
    assert!(main.contains("[spanish]{babel}") && main.contains("\\title{Mi tesis}"));
    assert!(empty.join("references.bib").exists() && !empty.join(".gitignore").exists());
    drop(o);
    assert!(matches!(
        workspace::create(&env.deps(), &empty, "x", OPTS),
        Err(WorkspaceError::NotEmpty)
    ));
}

#[test]
fn reopen_detects_missing_and_replaced_folders_and_locate_resets_trust() {
    let env = Env::new();
    let dir = env.folder("paper", &[("main.tex", MAIN)]);
    let o = workspace::open_folder(&env.deps(), &dir).unwrap();
    let id = o.state.project.id.clone();
    application::trust::apply(&env.trust, &id, TrustEvent::Grant).unwrap();
    drop(o);

    // Replaced: another folder now sits at the same path; it must not inherit Trust.
    std::fs::remove_dir_all(&dir).unwrap();
    env.folder("paper", &[("main.tex", MAIN)]);
    assert!(matches!(
        workspace::open_recent(&env.deps(), &id),
        Err(WorkspaceError::FolderReplaced)
    ));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(matches!(
        workspace::open_recent(&env.deps(), &id),
        Err(WorkspaceError::FolderNotFound)
    ));
    let recents = workspace::recents(&env.deps(), 10).unwrap();
    assert!(recents.iter().any(|(p, missing)| p.id == id && *missing));

    let moved = env.folder("paper (moved)", &[("main.tex", MAIN)]);
    let o = workspace::locate(&env.deps(), &id, &moved).unwrap();
    assert_eq!(o.state.project.id, id, "same Project");
    assert!(
        !o.state.project.trusted && o.state.trust_prompt,
        "Locate resets Trust"
    );
    assert_eq!(env.trust.get(&id).unwrap(), Some(Trust::Untrusted));
    drop(o);

    let other = env.folder("other", &[("main.tex", MAIN)]);
    let o2 = workspace::open_folder(&env.deps(), &other).unwrap();
    drop(o2);
    assert!(matches!(
        workspace::locate(&env.deps(), &id, &other),
        Err(WorkspaceError::FolderInUse)
    ));
}

#[test]
fn a_folder_moved_within_the_volume_keeps_its_project() {
    let env = Env::new();
    let dir = env.folder("a", &[("main.tex", MAIN)]);
    let id = workspace::open_folder(&env.deps(), &dir)
        .unwrap()
        .state
        .project
        .id;
    let to = env.tmp.path().join("b");
    std::fs::rename(&dir, &to).unwrap();
    let o = workspace::open_folder(&env.deps(), Path::new(&to)).unwrap();
    assert_eq!(o.state.project.id, id);
    assert_eq!(o.state.project.root_path, to.to_string_lossy());
}
