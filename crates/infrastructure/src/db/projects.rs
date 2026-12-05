use super::{Database, db_err};
use application::error::AppErrorKind;
use application::ports::ProjectRepository;
use domain::ids::ProjectId;
use domain::project::Project;
use rusqlite::{OptionalExtension, Row};
use std::sync::Arc;

pub struct SqliteProjects {
    db: Arc<Database>,
}

impl SqliteProjects {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

const COLUMNS: &str = "id, root_path, root_key, display_name, trusted, created_at, last_opened_at";

fn row(r: &Row) -> rusqlite::Result<Project> {
    let id: String = r.get(0)?;
    Ok(Project {
        // Ids are validated before insert; a corrupt row surfaces as a conversion error.
        id: ProjectId::parse(&id).map_err(|_| {
            rusqlite::Error::InvalidColumnType(0, "id".into(), rusqlite::types::Type::Text)
        })?,
        root_path: r.get(1)?,
        root_key: r.get(2)?,
        display_name: r.get(3)?,
        trusted: r.get(4)?,
        created_at: r.get(5)?,
        last_opened_at: r.get(6)?,
    })
}

impl ProjectRepository for SqliteProjects {
    fn upsert(&self, p: &Project) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            c.execute(
                &format!(
                    "INSERT INTO project ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(id) DO UPDATE SET root_path = excluded.root_path, root_key = excluded.root_key,
                       display_name = excluded.display_name, trusted = excluded.trusted, last_opened_at = excluded.last_opened_at"
                ),
                rusqlite::params![p.id.as_str(), p.root_path, p.root_key, p.display_name, p.trusted, p.created_at, p.last_opened_at],
            )
            .map(|_| ())
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
                    AppErrorKind::InvalidArgument { field: "rootKey", reason: "another Project already uses this folder".into() }
                }
                e => db_err("save project")(e),
            })
        })
    }

    fn get(&self, id: &ProjectId) -> Result<Option<Project>, AppErrorKind> {
        self.db.read(|c| {
            c.query_row(
                &format!("SELECT {COLUMNS} FROM project WHERE id = ?1"),
                [id.as_str()],
                row,
            )
            .optional()
            .map_err(db_err("read project"))
        })
    }

    fn find_by_root_key(&self, key: &str) -> Result<Option<Project>, AppErrorKind> {
        self.db.read(|c| {
            c.query_row(
                &format!("SELECT {COLUMNS} FROM project WHERE root_key = ?1"),
                [key],
                row,
            )
            .optional()
            .map_err(db_err("read project"))
        })
    }

    fn list_recent(&self, limit: u32) -> Result<Vec<Project>, AppErrorKind> {
        self.db.read(|c| {
            let mut s = c
                .prepare(&format!(
                    "SELECT {COLUMNS} FROM project ORDER BY last_opened_at DESC LIMIT ?1"
                ))
                .map_err(db_err("list projects"))?;
            let rows = s.query_map([limit], row).map_err(db_err("list projects"))?;
            rows.collect::<Result<_, _>>()
                .map_err(db_err("list projects"))
        })
    }

    fn set_trusted(&self, id: &ProjectId, trusted: bool) -> Result<(), AppErrorKind> {
        let n = self.db.write(|c| {
            c.execute(
                "UPDATE project SET trusted = ?1 WHERE id = ?2",
                rusqlite::params![trusted, id.as_str()],
            )
            .map_err(db_err("set trust"))
        })?;
        if n == 0 {
            Err(AppErrorKind::NotFound { what: "project" })
        } else {
            Ok(())
        }
    }

    fn delete(&self, id: &ProjectId) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            c.execute("DELETE FROM project WHERE id = ?1", [id.as_str()])
                .map(|_| ())
                .map_err(db_err("delete project"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, key: &str, opened: &str) -> Project {
        Project {
            id: ProjectId::parse(id).unwrap(),
            root_path: format!("/Users/me/{key}"),
            root_key: key.into(),
            display_name: key.into(),
            trusted: false,
            created_at: "2026-12-01T00:00:00Z".into(),
            last_opened_at: opened.into(),
        }
    }

    #[test]
    fn crud_recents_trust_and_unique_folder() {
        let (_tmp, db) = crate::db::test_util::db();
        let repo = SqliteProjects::new(Arc::new(db));
        let a = project(
            "00000000-0000-4000-8000-00000000000a",
            "tesis",
            "2026-12-02T00:00:00Z",
        );
        let b = project(
            "00000000-0000-4000-8000-00000000000b",
            "paper",
            "2026-12-03T00:00:00Z",
        );
        repo.upsert(&a).unwrap();
        repo.upsert(&b).unwrap();
        assert_eq!(
            repo.list_recent(10)
                .unwrap()
                .iter()
                .map(|p| p.display_name.as_str())
                .collect::<Vec<_>>(),
            ["paper", "tesis"]
        );
        repo.set_trusted(&a.id, true).unwrap();
        assert!(repo.get(&a.id).unwrap().unwrap().trusted);
        assert_eq!(repo.find_by_root_key("paper").unwrap().unwrap().id, b.id);
        let dup = project(
            "00000000-0000-4000-8000-00000000000c",
            "tesis",
            "2026-12-04T00:00:00Z",
        );
        assert!(matches!(
            repo.upsert(&dup),
            Err(AppErrorKind::InvalidArgument {
                field: "rootKey",
                ..
            })
        ));
        repo.delete(&a.id).unwrap();
        assert!(repo.get(&a.id).unwrap().is_none());
        assert!(matches!(
            repo.set_trusted(&a.id, true),
            Err(AppErrorKind::NotFound { .. })
        ));
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    use domain::ids::ProjectId;
    use domain::project::Project;

    pub fn project() -> Project {
        Project {
            id: ProjectId::parse("00000000-0000-4000-8000-000000000001").unwrap(),
            root_path: "/Users/me/tesis".into(),
            root_key: "/users/me/tesis".into(),
            display_name: "tesis".into(),
            trusted: false,
            created_at: "2026-12-01T00:00:00Z".into(),
            last_opened_at: "2026-12-01T00:00:00Z".into(),
        }
    }
}
