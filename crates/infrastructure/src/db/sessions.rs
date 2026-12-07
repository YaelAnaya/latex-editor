use super::{Database, db_err};
use application::error::AppErrorKind;
use application::ports::SessionRepository;
use domain::ids::ProjectId;
use domain::project::{Session, SessionTab};
use rusqlite::OptionalExtension;
use std::sync::Arc;

pub struct SqliteSessions {
    db: Arc<Database>,
}

impl SqliteSessions {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

impl SessionRepository for SqliteSessions {
    fn put(&self, s: &Session, updated_at: &str) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            let tx = c.transaction().map_err(db_err("begin session write"))?;
            // `viewer_json` only seeds a new row: afterwards it belongs to
            // `put_viewer`, so a session write never undoes a viewer write.
            tx.execute(
                "INSERT INTO session (project_id, active_path, layout_json, viewer_json, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(project_id) DO UPDATE SET active_path = excluded.active_path, layout_json = excluded.layout_json,
                   updated_at = excluded.updated_at",
                rusqlite::params![s.project_id.as_str(), s.active_path, s.layout_json, s.viewer_json, updated_at],
            )
            .map_err(db_err("write session"))?;
            tx.execute("DELETE FROM session_tab WHERE project_id = ?1", [s.project_id.as_str()]).map_err(db_err("write session"))?;
            for (order, t) in s.tabs.iter().enumerate() {
                tx.execute(
                    "INSERT INTO session_tab (project_id, relative_path, tab_order, cursor_line, cursor_character, scroll_top, anchor_line, anchor_character)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![
                        s.project_id.as_str(),
                        t.relative_path,
                        order as i64,
                        t.cursor_line,
                        t.cursor_character,
                        t.scroll_top,
                        t.anchor.map(|a| a.0),
                        t.anchor.map(|a| a.1)
                    ],
                )
                .map_err(db_err("write session tab"))?;
            }
            tx.commit().map_err(db_err("commit session"))
        })
    }

    fn get(&self, id: &ProjectId) -> Result<Option<Session>, AppErrorKind> {
        self.db.read(|c| {
            let head = c
                .query_row("SELECT active_path, layout_json, viewer_json FROM session WHERE project_id = ?1", [id.as_str()], |r| {
                    Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                })
                .optional()
                .map_err(db_err("read session"))?;
            let Some((active_path, layout_json, viewer_json)) = head else { return Ok(None) };
            let mut s = c
                .prepare(
                    "SELECT relative_path, cursor_line, cursor_character, scroll_top, anchor_line, anchor_character
                     FROM session_tab WHERE project_id = ?1 ORDER BY tab_order",
                )
                .map_err(db_err("read session tabs"))?;
            let tabs = s
                .query_map([id.as_str()], |r| {
                    let anchor = match (r.get::<_, Option<u32>>(4)?, r.get::<_, Option<u32>>(5)?) {
                        (Some(l), Some(c)) => Some((l, c)),
                        _ => None,
                    };
                    Ok(SessionTab {
                        relative_path: r.get(0)?,
                        cursor_line: r.get(1)?,
                        cursor_character: r.get(2)?,
                        anchor,
                        scroll_top: r.get(3)?,
                    })
                })
                .map_err(db_err("read session tabs"))?
                .collect::<Result<_, _>>()
                .map_err(db_err("read session tabs"))?;
            Ok(Some(Session { project_id: id.clone(), active_path, layout_json, viewer_json, tabs }))
        })
    }

    fn put_viewer(
        &self,
        id: &ProjectId,
        viewer_json: &str,
        updated_at: &str,
    ) -> Result<(), AppErrorKind> {
        // Without a session yet, the row starts with no tabs and an empty
        // layout (`session_get` falls back to the default layout).
        self.db.write(|c| {
            c.execute(
                "INSERT INTO session (project_id, active_path, layout_json, viewer_json, updated_at) VALUES (?1, NULL, '{}', ?2, ?3)
                 ON CONFLICT(project_id) DO UPDATE SET viewer_json = excluded.viewer_json, updated_at = excluded.updated_at",
                rusqlite::params![id.as_str(), viewer_json, updated_at],
            )
            .map(|_| ())
            .map_err(db_err("write viewer state"))
        })
    }

    fn get_viewer(&self, id: &ProjectId) -> Result<Option<String>, AppErrorKind> {
        self.db.read(|c| {
            c.query_row(
                "SELECT viewer_json FROM session WHERE project_id = ?1",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err("read viewer state"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::projects::SqliteProjects;
    use application::ports::ProjectRepository;

    #[test]
    fn replaces_tabs_atomically_and_rejects_invalid_json() {
        let (_tmp, db) = crate::db::test_util::db();
        let db = Arc::new(db);
        let projects = SqliteProjects::new(db.clone());
        let p = crate::db::projects::tests_support::project();
        projects.upsert(&p).unwrap();
        let repo = SqliteSessions::new(db);
        let tab = |path: &str| SessionTab {
            relative_path: path.into(),
            cursor_line: 3,
            cursor_character: 1,
            anchor: Some((2, 0)),
            scroll_top: 12.5,
        };
        let mut s = Session {
            project_id: p.id.clone(),
            active_path: Some("main.tex".into()),
            layout_json: "{}".into(),
            viewer_json: "{}".into(),
            tabs: vec![tab("main.tex"), tab("refs.bib")],
        };
        repo.put(&s, "t1").unwrap();
        s.tabs = vec![tab("refs.bib")];
        repo.put(&s, "t2").unwrap();
        assert_eq!(repo.get(&p.id).unwrap(), Some(s.clone()));
        s.layout_json = "{broken".into();
        s.tabs = vec![tab("other.tex")];
        assert!(repo.put(&s, "t3").is_err(), "json_valid CHECK");
        assert_eq!(
            repo.get(&p.id).unwrap().unwrap().tabs[0].relative_path,
            "refs.bib",
            "failed write left the previous session"
        );
    }

    #[test]
    fn the_viewer_state_survives_session_writes_and_goes_with_its_project() {
        let (_tmp, db) = crate::db::test_util::db();
        let db = Arc::new(db);
        let projects = SqliteProjects::new(db.clone());
        let p = crate::db::projects::tests_support::project();
        projects.upsert(&p).unwrap();
        let repo = SqliteSessions::new(db);
        assert_eq!(repo.get_viewer(&p.id).unwrap(), None);

        // Without a session row, the viewer state creates one (no tabs).
        let viewer = r#"{"main.tex":{"page":3,"offset":0.4,"zoom":"fitWidth"}}"#;
        repo.put_viewer(&p.id, viewer, "t1").unwrap();
        assert_eq!(repo.get_viewer(&p.id).unwrap().as_deref(), Some(viewer));
        let s = repo.get(&p.id).unwrap().unwrap();
        assert_eq!(
            (s.layout_json.as_str(), s.tabs.len(), s.active_path),
            ("{}", 0, None)
        );

        // A session write (whatever its `viewer_json`) keeps the viewer state.
        let session = Session {
            project_id: p.id.clone(),
            active_path: Some("main.tex".into()),
            layout_json: r#"{"sidebarVisible":true}"#.into(),
            viewer_json: "{}".into(),
            tabs: vec![],
        };
        repo.put(&session, "t2").unwrap();
        assert_eq!(repo.get_viewer(&p.id).unwrap().as_deref(), Some(viewer));
        let s = repo.get(&p.id).unwrap().unwrap();
        assert_eq!(
            s.layout_json, session.layout_json,
            "the session was written"
        );

        // A viewer write keeps the session.
        let viewer2 = r#"{"main.tex":{"page":1,"offset":0,"zoom":1.5}}"#;
        repo.put_viewer(&p.id, viewer2, "t3").unwrap();
        assert_eq!(repo.get_viewer(&p.id).unwrap().as_deref(), Some(viewer2));
        assert_eq!(
            repo.get(&p.id).unwrap().unwrap().active_path.as_deref(),
            Some("main.tex")
        );
        assert!(
            repo.put_viewer(&p.id, "{broken", "t4").is_err(),
            "json_valid CHECK"
        );
        assert_eq!(repo.get_viewer(&p.id).unwrap().as_deref(), Some(viewer2));

        // Dropped with its Project.
        projects.delete(&p.id).unwrap();
        assert_eq!(repo.get_viewer(&p.id).unwrap(), None);
        assert_eq!(repo.get(&p.id).unwrap(), None);
    }
}
