//! Build history (`build` table) and the bookkeeping needed at startup (BACKEND_SCHEMA §6).

use super::{Database, db_err};
use application::error::AppErrorKind;
use application::ports::{BuildRecord, BuildRepository};
use domain::build::Status;
use std::sync::Arc;

pub struct SqliteBuilds {
    db: Arc<Database>,
}

impl SqliteBuilds {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

impl BuildRepository for SqliteBuilds {
    fn insert(&self, r: &BuildRecord) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            c.execute(
                "INSERT INTO build (id, project_id, root_tex, engine, trigger, status, started_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    r.id,
                    r.project_id.as_str(),
                    r.root_tex,
                    r.engine.as_str(),
                    r.trigger.as_str(),
                    r.status.as_str(),
                    r.started_at
                ],
            )
            .map(|_| ())
            .map_err(db_err("insert build"))
        })
    }

    fn update(
        &self,
        build_id: &str,
        status: Status,
        finished_at: Option<&str>,
        error_code: Option<&str>,
    ) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            // A terminal row is final: a late report never rewrites it.
            c.execute(
                "UPDATE build SET status = ?2, finished_at = COALESCE(?3, finished_at), error_code = COALESCE(?4, error_code)
                 WHERE id = ?1 AND status IN ('preparing', 'running', 'validating')",
                rusqlite::params![build_id, status.as_str(), finished_at, error_code],
            )
            .map(|_| ())
            .map_err(db_err("update build"))
        })
    }

    fn set_manifest_key(
        &self,
        build_id: &str,
        manifest_key: Option<&str>,
    ) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            c.execute(
                "UPDATE build SET manifest_key = ?2 WHERE id = ?1",
                rusqlite::params![build_id, manifest_key],
            )
            .map(|_| ())
            .map_err(db_err("record build manifest"))
        })
    }

    fn set_log(&self, build_id: &str, log_key: &str, truncated: bool) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            c.execute(
                "UPDATE build SET log_key = ?2, log_truncated = ?3 WHERE id = ?1",
                rusqlite::params![build_id, log_key, i64::from(truncated)],
            )
            .map(|_| ())
            .map_err(db_err("record build log"))
        })
    }

    fn clear_log(&self, build_id: &str) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            c.execute(
                "UPDATE build SET log_key = NULL, log_truncated = 0 WHERE id = ?1",
                [build_id],
            )
            .map(|_| ())
            .map_err(db_err("clear build log"))
        })
    }
}

/// Builds left preparing/running/validating by a crash or kill become `interrupted`.
pub fn mark_interrupted(db: &Database, now: &str) -> Result<usize, AppErrorKind> {
    db.write(|c| {
        c.execute(
            "UPDATE build SET status = 'interrupted', finished_at = ?1 WHERE status IN ('preparing', 'running', 'validating')",
            [now],
        )
        .map_err(db_err("mark interrupted builds"))
    })
}

/// Build ids whose artifacts are the Last Good Artifact of some Main Document.
pub fn last_good_build_ids(db: &Database, project_id: &str) -> Result<Vec<String>, AppErrorKind> {
    db.read(|c| {
        let mut s = c
            .prepare("SELECT a.build_id FROM last_good_artifact l JOIN artifact a ON a.project_id = l.project_id AND a.id = l.artifact_id WHERE l.project_id = ?1")
            .map_err(db_err("query last good artifacts"))?;
        let rows = s.query_map([project_id], |r| r.get(0)).map_err(db_err("query last good artifacts"))?;
        rows.collect::<Result<_, _>>().map_err(db_err("query last good artifacts"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::projects::{SqliteProjects, tests_support};
    use application::ports::ProjectRepository;
    use domain::build::Trigger;
    use domain::magic::Engine;

    fn row(db: &Database, id: &str) -> (String, Option<String>, Option<String>) {
        db.read(|c| {
            Ok(c.query_row(
                "SELECT status, finished_at, error_code FROM build WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap())
        })
        .unwrap()
    }

    #[test]
    fn rows_follow_the_durable_statuses() {
        let (_tmp, db) = crate::db::test_util::db();
        let db = Arc::new(db);
        let p = tests_support::project();
        SqliteProjects::new(db.clone()).upsert(&p).unwrap();
        let repo = SqliteBuilds::new(db.clone());
        repo.insert(&BuildRecord {
            id: "b1".into(),
            project_id: p.id.clone(),
            root_tex: "main.tex".into(),
            engine: Engine::Xelatex,
            trigger: Trigger::Auto,
            status: Status::Preparing,
            started_at: "2026-12-06T10:00:00Z".into(),
        })
        .unwrap();
        assert_eq!(row(&db, "b1"), ("preparing".into(), None, None));
        repo.set_manifest_key("b1", Some("artifacts/b1/manifest.json"))
            .unwrap();
        let key: Option<String> = db
            .read(|c| {
                Ok(
                    c.query_row("SELECT manifest_key FROM build WHERE id = 'b1'", [], |r| {
                        r.get(0)
                    })
                    .unwrap(),
                )
            })
            .unwrap();
        assert_eq!(key.as_deref(), Some("artifacts/b1/manifest.json"));
        repo.update("b1", Status::Running, None, None).unwrap();
        repo.update("b1", Status::Validating, None, None).unwrap();
        assert_eq!(row(&db, "b1").0, "validating");
        repo.update(
            "b1",
            Status::Failed,
            Some("2026-12-06T10:00:05Z"),
            Some("TIMEOUT"),
        )
        .unwrap();
        assert_eq!(
            row(&db, "b1"),
            (
                "failed".into(),
                Some("2026-12-06T10:00:05Z".into()),
                Some("TIMEOUT".into())
            )
        );
        repo.update("b1", Status::Succeeded, Some("later"), None)
            .unwrap();
        assert_eq!(row(&db, "b1").0, "failed", "terminal rows are final");
    }

    #[test]
    fn interrupted_builds_and_last_good() {
        let (_tmp, db) = crate::db::test_util::db();
        db.write(|c| {
            c.execute_batch(
                "INSERT INTO project VALUES ('p', '/x', 'k', 'X', 1, 't', 't');
                 INSERT INTO build (id, project_id, root_tex, engine, trigger, status, started_at) VALUES
                   ('b1', 'p', 'main.tex', 'pdflatex', 'manual', 'succeeded', '1'),
                   ('b2', 'p', 'main.tex', 'pdflatex', 'auto', 'running', '2'),
                   ('b3', 'p', 'main.tex', 'pdflatex', 'auto', 'validating', '3');
                 INSERT INTO artifact (id, project_id, build_id, pdf_key, pdf_sha256, byte_length, created_at) VALUES ('a1', 'p', 'b1', 'k', 'h', 10, '1');
                 INSERT INTO last_good_artifact VALUES ('p', 'main.tex', 'a1');",
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(mark_interrupted(&db, "2026-12-05T10:00:00Z").unwrap(), 2);
        let statuses: Vec<String> = db
            .read(|c| {
                let mut s = c.prepare("SELECT status FROM build ORDER BY id").unwrap();
                Ok(s.query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect())
            })
            .unwrap();
        assert_eq!(statuses, ["succeeded", "interrupted", "interrupted"]);
        assert_eq!(last_good_build_ids(&db, "p").unwrap(), ["b1"]);
    }
}
