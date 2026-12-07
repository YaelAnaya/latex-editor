//! SQLite metadata store (BACKEND_SCHEMA §1): one DB per OS user in appData, WAL,
//! `foreign_keys=ON` on every connection, `busy_timeout=5000`, a single serialized
//! writer and a small pool of read connections.

pub mod artifacts;
pub mod builds;
pub mod drafts;
pub mod migrations;
pub mod project_settings;
pub mod projects;
pub mod sessions;
pub mod settings;
pub mod toolchain;
pub mod trust;

use application::error::AppErrorKind;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const READ_POOL: usize = 4;

pub struct Database {
    path: PathBuf,
    writer: Mutex<Connection>,
    readers: Mutex<Vec<Connection>>,
}

pub(crate) fn db_err(operation: &'static str) -> impl Fn(rusqlite::Error) -> AppErrorKind {
    move |e| AppErrorKind::Io {
        operation,
        message: e.to_string(),
    }
}

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(std::time::Duration::from_millis(5000))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

impl Database {
    /// Opens (creating if needed) and migrates the database at `path`.
    pub fn open(path: &Path) -> Result<Self, AppErrorKind> {
        Self::open_with(path, migrations::MIGRATIONS)
    }

    pub(crate) fn open_with(
        path: &Path,
        list: &[migrations::Migration],
    ) -> Result<Self, AppErrorKind> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| AppErrorKind::Io {
                operation: "create data dir",
                message: e.kind().to_string(),
            })?;
        }
        let mut writer = Connection::open(path).map_err(db_err("open database"))?;
        writer
            .pragma_update(None, "journal_mode", "WAL")
            .map_err(db_err("enable WAL"))?;
        configure(&writer).map_err(db_err("configure connection"))?;
        migrations::migrate(&mut writer, path, list)?;
        Ok(Self {
            path: path.to_path_buf(),
            writer: Mutex::new(writer),
            readers: Mutex::new(Vec::new()),
        })
    }

    /// Runs `f` on the single writer connection (serialized).
    pub fn write<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, AppErrorKind>,
    ) -> Result<T, AppErrorKind> {
        let mut conn = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut conn)
    }

    /// Runs `f` on a pooled read-only connection; readers never block the writer (WAL).
    pub fn read<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, AppErrorKind>,
    ) -> Result<T, AppErrorKind> {
        let pooled = self.readers.lock().unwrap_or_else(|p| p.into_inner()).pop();
        let conn = match pooled {
            Some(c) => c,
            None => {
                let c = Connection::open_with_flags(
                    &self.path,
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )
                .map_err(db_err("open read connection"))?;
                configure(&c).map_err(db_err("configure connection"))?;
                c
            }
        };
        let out = f(&conn);
        let mut pool = self.readers.lock().unwrap_or_else(|p| p.into_inner());
        if pool.len() < READ_POOL {
            pool.push(conn);
        }
        out
    }

    pub fn schema_version(&self) -> Result<u32, AppErrorKind> {
        self.read(|c| {
            c.pragma_query_value(None, "user_version", |r| r.get(0))
                .map_err(db_err("read schema version"))
        })
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use super::Database;

    pub fn db() -> (tempfile::TempDir, Database) {
        let tmp = tempfile::tempdir().unwrap();
        let db = Database::open(&tmp.path().join("workspace.sqlite3")).unwrap();
        (tmp, db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_with_wal_fk_and_busy_timeout_on_every_connection() {
        let (_tmp, db) = test_util::db();
        assert_eq!(
            db.schema_version().unwrap(),
            migrations::MIGRATIONS.len() as u32
        );
        let mode: String = db
            .write(|c| {
                c.pragma_query_value(None, "journal_mode", |r| r.get(0))
                    .map_err(db_err("x"))
            })
            .unwrap();
        assert_eq!(mode, "wal");
        for (fk, timeout) in [
            db.write(|c| {
                Ok((
                    c.pragma_query_value(None, "foreign_keys", |r| r.get::<_, i64>(0))
                        .unwrap(),
                    c.pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
                        .unwrap(),
                ))
            })
            .unwrap(),
            db.read(|c| {
                Ok((
                    c.pragma_query_value(None, "foreign_keys", |r| r.get::<_, i64>(0))
                        .unwrap(),
                    c.pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
                        .unwrap(),
                ))
            })
            .unwrap(),
        ] {
            assert_eq!((fk, timeout), (1, 5000));
        }
    }

    #[test]
    fn readers_see_committed_data_while_a_write_transaction_is_open() {
        let (_tmp, db) = test_util::db();
        db.write(|c| {
            c.execute("INSERT INTO app_setting VALUES ('a', '1', 't')", [])
                .unwrap();
            Ok(())
        })
        .unwrap();
        db.write(|c| {
            let tx = c.transaction().unwrap();
            tx.execute(
                "UPDATE app_setting SET value_json = '2' WHERE key = 'a'",
                [],
            )
            .unwrap();
            // WAL: a reader is not blocked and sees the last committed value.
            let seen: String = db
                .read(|r| {
                    Ok(r.query_row(
                        "SELECT value_json FROM app_setting WHERE key = 'a'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap())
                })
                .unwrap();
            assert_eq!(seen, "1");
            tx.commit().unwrap();
            Ok(())
        })
        .unwrap();
        let seen: String = db
            .read(|r| {
                Ok(r.query_row(
                    "SELECT value_json FROM app_setting WHERE key = 'a'",
                    [],
                    |row| row.get(0),
                )
                .unwrap())
            })
            .unwrap();
        assert_eq!(seen, "2");
    }

    #[test]
    fn a_second_writer_waits_for_busy_timeout_instead_of_failing() {
        let (tmp, db) = test_util::db();
        let path = tmp.path().join("workspace.sqlite3");
        let other = Connection::open(&path).unwrap();
        configure(&other).unwrap();
        db.write(|c| {
            let tx = c
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
            let handle = std::thread::spawn(move || {
                let t = std::time::Instant::now();
                other
                    .execute("INSERT INTO app_setting VALUES ('b', '1', 't')", [])
                    .unwrap();
                t.elapsed()
            });
            std::thread::sleep(std::time::Duration::from_millis(300));
            tx.commit().unwrap();
            let waited = handle.join().unwrap();
            assert!(
                waited >= std::time::Duration::from_millis(250),
                "second writer waited {waited:?}"
            );
            Ok(())
        })
        .unwrap();
    }
}
