//! Recovery Drafts (FR-12, NFR-04): unsaved buffer text, one row per (Project, path).

use super::{Database, db_err};
use application::error::AppErrorKind;
use application::ports::DraftRepository;
use domain::ids::ProjectId;
use domain::project::Draft;
use std::collections::HashMap;
use std::sync::Arc;

pub struct SqliteDrafts {
    db: Arc<Database>,
}

impl SqliteDrafts {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

impl DraftRepository for SqliteDrafts {
    fn put(&self, d: &Draft) -> Result<bool, AppErrorKind> {
        self.db.write(|c| {
            // A stored later version of the same buffer generation wins: writes may
            // arrive out of order. Another generation (a reopened buffer) replaces it.
            let n = c
                .execute(
                    "INSERT INTO draft (project_id, relative_path, base_hash, content, eol, bom, editor_generation, buffer_version, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(project_id, relative_path) DO UPDATE SET
                       base_hash = excluded.base_hash, content = excluded.content, eol = excluded.eol, bom = excluded.bom,
                       editor_generation = excluded.editor_generation, buffer_version = excluded.buffer_version,
                       updated_at = excluded.updated_at
                     WHERE NOT (draft.editor_generation = excluded.editor_generation AND draft.buffer_version > excluded.buffer_version)",
                    rusqlite::params![
                        d.project_id.as_str(),
                        d.relative_path,
                        d.base_hash,
                        d.content,
                        d.eol,
                        d.bom,
                        d.editor_generation,
                        d.buffer_version,
                        d.updated_at
                    ],
                )
                .map_err(db_err("write draft"))?;
            Ok(n > 0)
        })
    }

    fn list(&self, id: &ProjectId) -> Result<Vec<Draft>, AppErrorKind> {
        self.db.read(|c| {
            let mut s = c
                .prepare(
                    "SELECT relative_path, base_hash, content, eol, bom, editor_generation, buffer_version, updated_at
                     FROM draft WHERE project_id = ?1 ORDER BY relative_path",
                )
                .map_err(db_err("read drafts"))?;
            s.query_map([id.as_str()], |r| {
                Ok(Draft {
                    project_id: id.clone(),
                    relative_path: r.get(0)?,
                    base_hash: r.get(1)?,
                    content: r.get(2)?,
                    eol: r.get(3)?,
                    bom: r.get(4)?,
                    editor_generation: r.get(5)?,
                    buffer_version: r.get(6)?,
                    updated_at: r.get(7)?,
                })
            })
            .map_err(db_err("read drafts"))?
            .collect::<Result<_, _>>()
            .map_err(db_err("read drafts"))
        })
    }

    fn discard(
        &self,
        id: &ProjectId,
        path: &str,
        saved: Option<(&str, u32)>,
    ) -> Result<bool, AppErrorKind> {
        self.db.write(|c| {
            let n = match saved {
                Some((generation, version)) => c.execute(
                    "DELETE FROM draft WHERE project_id = ?1 AND relative_path = ?2
                       AND editor_generation = ?3 AND buffer_version <= ?4",
                    rusqlite::params![id.as_str(), path, generation, version],
                ),
                None => c.execute(
                    "DELETE FROM draft WHERE project_id = ?1 AND relative_path = ?2",
                    rusqlite::params![id.as_str(), path],
                ),
            }
            .map_err(db_err("delete draft"))?;
            Ok(n > 0)
        })
    }

    fn counts(&self) -> Result<HashMap<String, u32>, AppErrorKind> {
        self.db.read(|c| {
            let mut s = c
                .prepare("SELECT project_id, count(*) FROM draft GROUP BY project_id")
                .map_err(db_err("count drafts"))?;
            s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db_err("count drafts"))?
                .collect::<Result<_, _>>()
                .map_err(db_err("count drafts"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::projects::SqliteProjects;
    use application::ports::ProjectRepository;

    fn draft(id: &ProjectId, path: &str, generation: &str, version: u32, text: &str) -> Draft {
        Draft {
            project_id: id.clone(),
            relative_path: path.into(),
            base_hash: Some("ab".repeat(32)),
            content: text.into(),
            eol: "LF".into(),
            bom: false,
            editor_generation: generation.into(),
            buffer_version: version,
            updated_at: "2026-12-05T00:00:00Z".into(),
        }
    }

    fn setup() -> (tempfile::TempDir, SqliteDrafts, ProjectId, SqliteProjects) {
        let (tmp, db) = crate::db::test_util::db();
        let db = Arc::new(db);
        let projects = SqliteProjects::new(db.clone());
        let p = crate::db::projects::tests_support::project();
        projects.upsert(&p).unwrap();
        (tmp, SqliteDrafts::new(db), p.id, projects)
    }

    #[test]
    fn later_version_of_the_same_generation_wins() {
        let (_t, repo, id, _p) = setup();
        assert!(repo.put(&draft(&id, "main.tex", "g1", 5, "five")).unwrap());
        assert!(
            !repo.put(&draft(&id, "main.tex", "g1", 3, "three")).unwrap(),
            "stale write ignored"
        );
        assert_eq!(repo.list(&id).unwrap()[0].content, "five");
        assert!(
            repo.put(&draft(&id, "main.tex", "g1", 5, "five again"))
                .unwrap(),
            "same version is idempotent"
        );
        assert!(
            repo.put(&draft(&id, "main.tex", "g2", 1, "reopened"))
                .unwrap(),
            "a new generation replaces it"
        );
        let all = repo.list(&id).unwrap();
        assert_eq!((all.len(), all[0].content.as_str()), (1, "reopened"));
        let mut none = draft(&id, "new.tex", "g3", 0, "");
        none.base_hash = None;
        repo.put(&none).unwrap();
        assert_eq!(
            repo.list(&id).unwrap()[1],
            none,
            "round trip, null base hash"
        );
    }

    #[test]
    fn saved_discard_keeps_drafts_with_later_edits() {
        let (_t, repo, id, _p) = setup();
        repo.put(&draft(&id, "main.tex", "g1", 7, "edited after save"))
            .unwrap();
        assert!(
            !repo.discard(&id, "main.tex", Some(("g1", 6))).unwrap(),
            "edit after the saved version"
        );
        assert!(
            !repo.discard(&id, "main.tex", Some(("g0", 9))).unwrap(),
            "another generation"
        );
        assert!(repo.discard(&id, "main.tex", Some(("g1", 7))).unwrap());
        assert!(repo.list(&id).unwrap().is_empty());
        repo.put(&draft(&id, "a.tex", "g1", 1, "x")).unwrap();
        assert!(
            repo.discard(&id, "a.tex", None).unwrap(),
            "explicit discard"
        );
        assert!(!repo.discard(&id, "a.tex", None).unwrap());
    }

    #[test]
    fn counts_per_project_and_cascade_on_project_delete() {
        let (_t, repo, id, projects) = setup();
        repo.put(&draft(&id, "a.tex", "g", 1, "a")).unwrap();
        repo.put(&draft(&id, "b.tex", "g", 1, "b")).unwrap();
        assert_eq!(repo.counts().unwrap().get(id.as_str()), Some(&2));
        projects.delete(&id).unwrap();
        assert!(repo.counts().unwrap().is_empty());
    }
}
