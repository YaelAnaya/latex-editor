//! Ordered migrations tracked with `PRAGMA user_version`. Each runs in its own
//! transaction; before a destructive one the database file is backed up
//! (`VACUUM INTO`) next to it. A failure rolls back and leaves the backup.

use super::db_err;
use application::error::AppErrorKind;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

pub struct Migration {
    pub version: u32,
    pub sql: &'static str,
    /// Drops or rewrites data: back up first.
    pub destructive: bool,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("../../migrations/0001_initial.sql"),
        destructive: false,
    },
    Migration {
        version: 2,
        sql: include_str!("../../migrations/0002_session_selection.sql"),
        destructive: false,
    },
];

pub fn backup_path(db: &Path, from_version: u32) -> PathBuf {
    let name = db
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    db.with_file_name(format!("{name}.backup-v{from_version}"))
}

pub fn migrate(conn: &mut Connection, path: &Path, list: &[Migration]) -> Result<(), AppErrorKind> {
    let current: u32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(db_err("read schema version"))?;
    let latest = list.last().map_or(0, |m| m.version);
    if current > latest {
        return Err(AppErrorKind::Internal {
            message: format!("database schema v{current} is newer than this app (v{latest})"),
        });
    }
    let pending: Vec<&Migration> = list.iter().filter(|m| m.version > current).collect();
    if current > 0 && pending.iter().any(|m| m.destructive) {
        let backup = backup_path(path, current);
        let _ = std::fs::remove_file(&backup);
        conn.execute("VACUUM INTO ?1", [backup.to_string_lossy()])
            .map_err(db_err("back up database"))?;
    }
    for m in pending {
        let tx = conn.transaction().map_err(db_err("begin migration"))?;
        tx.execute_batch(m.sql).map_err(db_err("apply migration"))?;
        tx.pragma_update(None, "user_version", m.version)
            .map_err(db_err("record schema version"))?;
        tx.commit().map_err(db_err("commit migration"))?;
    }
    // Catch FK violations a migration might have introduced.
    let violations: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .map_err(db_err("check foreign keys"))?;
    if violations > 0 {
        return Err(AppErrorKind::Internal {
            message: format!("{violations} foreign key violations after migration"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    const TABLES: &[&str] = &[
        "project",
        "project_settings",
        "app_setting",
        "session",
        "session_tab",
        "draft",
        "build",
        "artifact",
        "last_good_artifact",
    ];

    #[test]
    fn migrates_from_empty_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("w.sqlite3");
        let db = Database::open(&path).unwrap();
        let names: Vec<String> = db
            .read(|c| {
                let mut s = c
                    .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                    .unwrap();
                Ok(s.query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect())
            })
            .unwrap();
        for t in TABLES {
            assert!(names.iter().any(|n| n == t), "missing table {t}");
        }
        drop(db);
        assert_eq!(
            Database::open(&path).unwrap().schema_version().unwrap(),
            MIGRATIONS.last().unwrap().version,
            "reopening applies nothing twice"
        );
    }

    #[test]
    fn foreign_keys_and_checks_are_enforced() {
        let (_tmp, db) = crate::db::test_util::db();
        db.write(|c| {
            let orphan = c.execute(
                "INSERT INTO session VALUES ('missing', NULL, '{}', '{}', 't')",
                [],
            );
            assert!(orphan.is_err(), "session without project");
            c.execute(
                "INSERT INTO project VALUES ('p', '/x', 'k', 'X', 0, 't', 't')",
                [],
            )
            .unwrap();
            assert!(
                c.execute(
                    "INSERT INTO project_settings (project_id, engine) VALUES ('p', 'tectonic')",
                    []
                )
                .is_err(),
                "engine CHECK"
            );
            assert!(
                c.execute("INSERT INTO app_setting VALUES ('k', '{not json', 't')", [])
                    .is_err(),
                "json_valid CHECK"
            );
            c.execute(
                "INSERT INTO session VALUES ('p', NULL, '{}', '{}', 't')",
                [],
            )
            .unwrap();
            c.execute(
                "INSERT INTO session_tab (project_id, relative_path, tab_order, cursor_line, cursor_character)
                 VALUES ('p', 'main.tex', 0, 0, 0)",
                [],
            )
            .unwrap();
            c.execute("DELETE FROM project WHERE id = 'p'", []).unwrap();
            let tabs: i64 = c
                .query_row("SELECT count(*) FROM session_tab", [], |r| r.get(0))
                .unwrap();
            assert_eq!(tabs, 0, "ON DELETE CASCADE through session");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_failing_destructive_migration_rolls_back_and_leaves_a_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("w.sqlite3");
        let db = Database::open(&path).unwrap();
        db.write(|c| {
            c.execute(
                "INSERT INTO project VALUES ('p', '/x', 'k', 'Mine', 1, 't', 't')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        drop(db);

        let broken = [
            Migration {
                version: 1,
                sql: include_str!("../../migrations/0001_initial.sql"),
                destructive: false,
            },
            Migration {
                version: 2,
                sql: include_str!("../../migrations/0002_session_selection.sql"),
                destructive: false,
            },
            Migration {
                version: 3,
                sql: "DROP TABLE project_settings; CREATE TABLE broken (",
                destructive: true,
            },
        ];
        let err = Database::open_with(&path, &broken)
            .err()
            .expect("migration must fail");
        assert!(
            matches!(
                err,
                AppErrorKind::Io {
                    operation: "apply migration",
                    ..
                }
            ),
            "{err:?}"
        );

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 2, "rolled back to v2");
        let kept: String = db
            .read(|c| {
                Ok(
                    c.query_row("SELECT display_name FROM project", [], |r| r.get(0))
                        .unwrap(),
                )
            })
            .unwrap();
        assert_eq!(kept, "Mine");
        let still: i64 = db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name = 'project_settings'",
                    [],
                    |r| r.get(0),
                )
                .unwrap())
            })
            .unwrap();
        assert_eq!(still, 1, "the DROP was rolled back");

        let backup = Connection::open(backup_path(&path, 2)).unwrap();
        let backed: String = backup
            .query_row("SELECT display_name FROM project", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            backed, "Mine",
            "backup taken before the destructive migration"
        );
    }

    #[test]
    fn v1_session_tabs_survive_the_selection_migration_without_a_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("w.sqlite3");
        let db = Database::open_with(&path, &MIGRATIONS[..1]).unwrap();
        db.write(|c| {
            c.execute_batch(
                "INSERT INTO project VALUES ('p', '/x', 'k', 'X', 0, 't', 't');
                 INSERT INTO session VALUES ('p', 'main.tex', '{}', '{}', 't');
                 INSERT INTO session_tab VALUES ('p', 'main.tex', 0, 4, 2, 10);",
            )
            .map_err(db_err("seed"))
        })
        .unwrap();
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 2);
        let row: (u32, Option<u32>) = db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT cursor_line, anchor_line FROM session_tab",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap())
            })
            .unwrap();
        assert_eq!(row, (4, None));
        assert!(!backup_path(&path, 1).exists(), "not destructive");
    }

    #[test]
    fn refuses_a_database_from_a_newer_app() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("w.sqlite3");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(matches!(
            Database::open(&path),
            Err(AppErrorKind::Internal { .. })
        ));
    }
}
