//! The active Main Document (`project_settings.root_tex`).

use super::{Database, db_err};
use application::error::AppErrorKind;
use application::ports::MainDocumentRepository;
use domain::ids::ProjectId;
use rusqlite::OptionalExtension;
use std::sync::Arc;

pub struct SqliteMainDocument {
    db: Arc<Database>,
}

impl SqliteMainDocument {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

impl MainDocumentRepository for SqliteMainDocument {
    fn get(&self, id: &ProjectId) -> Result<Option<String>, AppErrorKind> {
        let v: Option<Option<String>> = self.db.read(|c| {
            c.query_row(
                "SELECT root_tex FROM project_settings WHERE project_id = ?1",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err("read main document"))
        })?;
        Ok(v.flatten())
    }

    fn set(&self, id: &ProjectId, rel: Option<&str>) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            c.execute(
                "INSERT INTO project_settings (project_id, root_tex) VALUES (?1, ?2)
                 ON CONFLICT(project_id) DO UPDATE SET root_tex = excluded.root_tex",
                rusqlite::params![id.as_str(), rel],
            )
            .map(|_| ())
            .map_err(db_err("write main document"))
        })
    }
}
