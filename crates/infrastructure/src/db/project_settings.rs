//! `project_settings`: the active Main Document (`root_tex`) and the Build settings.

use super::{Database, db_err};
use application::error::AppErrorKind;
use application::ports::{MainDocumentRepository, ProjectSettingsRepository};
use domain::build::BuildSettings;
use domain::ids::ProjectId;
use domain::magic::Engine;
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

/// Build settings in `project_settings` (engine, auto_build, auto_save,
/// debounce_ms, timeout_seconds). `root_tex` and `shell_escape` have their own
/// owners (Main Document, Trust) and are never touched here.
pub struct SqliteProjectSettings {
    db: Arc<Database>,
}

impl SqliteProjectSettings {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

fn engine_of(s: &str) -> Engine {
    Engine::parse(s).unwrap_or(Engine::Pdflatex)
}

impl ProjectSettingsRepository for SqliteProjectSettings {
    fn get(&self, id: &ProjectId) -> Result<BuildSettings, AppErrorKind> {
        let row: Option<(String, bool, bool, i64, i64)> = self.db.read(|c| {
            c.query_row(
                "SELECT engine, auto_build, auto_save, debounce_ms, timeout_seconds FROM project_settings WHERE project_id = ?1",
                [id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(db_err("read project settings"))
        })?;
        let clamp = |v: i64| u32::try_from(v.max(0)).unwrap_or(u32::MAX);
        Ok(row
            .map(
                |(engine, auto_build, auto_save, debounce, timeout)| BuildSettings {
                    engine: engine_of(&engine),
                    auto_build,
                    auto_save,
                    debounce_ms: clamp(debounce),
                    timeout_seconds: clamp(timeout),
                },
            )
            .unwrap_or_default()
            .sanitized())
    }

    fn set(&self, id: &ProjectId, s: &BuildSettings) -> Result<(), AppErrorKind> {
        let s = s.sanitized();
        self.db.write(|c| {
            c.execute(
                "INSERT INTO project_settings (project_id, engine, auto_build, auto_save, debounce_ms, timeout_seconds)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(project_id) DO UPDATE SET engine = excluded.engine, auto_build = excluded.auto_build,
                   auto_save = excluded.auto_save, debounce_ms = excluded.debounce_ms, timeout_seconds = excluded.timeout_seconds",
                rusqlite::params![
                    id.as_str(),
                    s.engine.as_str(),
                    s.auto_build,
                    s.auto_save,
                    s.debounce_ms,
                    s.timeout_seconds
                ],
            )
            .map(|_| ())
            .map_err(db_err("write project settings"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::projects::{SqliteProjects, tests_support};
    use application::build::{settings, update_settings};
    use application::ports::ProjectRepository;
    use domain::build::BuildSettingsChange;

    #[test]
    fn build_settings_default_persist_clamp_and_leave_other_columns_alone() {
        let (_tmp, db) = crate::db::test_util::db();
        let db = Arc::new(db);
        let p = tests_support::project();
        SqliteProjects::new(db.clone()).upsert(&p).unwrap();
        let main = SqliteMainDocument::new(db.clone());
        main.set(&p.id, Some("thesis.tex")).unwrap();
        let repo = SqliteProjectSettings::new(db.clone());
        assert_eq!(settings(&repo, &p.id).unwrap(), BuildSettings::default());
        let s = update_settings(
            &repo,
            &p.id,
            BuildSettingsChange {
                engine: Some(Engine::Lualatex),
                auto_build: Some(false),
                auto_save: Some(true),
                debounce_ms: Some(5_000),
                timeout_seconds: Some(5),
            },
        )
        .unwrap();
        assert_eq!(
            (
                s.engine,
                s.auto_build,
                s.auto_save,
                s.debounce_ms,
                s.timeout_seconds
            ),
            (Engine::Lualatex, false, true, 3000, 30)
        );
        assert_eq!(repo.get(&p.id).unwrap(), s, "round trip");
        assert_eq!(main.get(&p.id).unwrap().as_deref(), Some("thesis.tex"));
        // A row created by another owner first (Main Document) gets the table defaults.
        let other = domain::project::Project {
            id: ProjectId::parse("00000000-0000-4000-8000-000000000002").unwrap(),
            root_key: "/other".into(),
            ..p
        };
        SqliteProjects::new(db.clone()).upsert(&other).unwrap();
        main.set(&other.id, Some("main.tex")).unwrap();
        assert_eq!(repo.get(&other.id).unwrap(), BuildSettings::default());
    }
}
