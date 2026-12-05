//! The configured TeX bin directory, as the `app_setting` row `toolchain`.

use super::{Database, db_err};
use application::error::AppErrorKind;
use application::ports::{Clock, ToolchainConfig};
use rusqlite::OptionalExtension;
use std::sync::Arc;

pub struct SqliteToolchainConfig {
    db: Arc<Database>,
    clock: Arc<dyn Clock>,
}

impl SqliteToolchainConfig {
    pub fn new(db: Arc<Database>, clock: Arc<dyn Clock>) -> Self {
        Self { db, clock }
    }
}

impl ToolchainConfig for SqliteToolchainConfig {
    fn texbin(&self) -> Result<Option<String>, AppErrorKind> {
        let raw: Option<String> = self.db.read(|c| {
            c.query_row(
                "SELECT value_json FROM app_setting WHERE key = 'toolchain'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err("read toolchain"))
        })?;
        Ok(raw
            .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
            .and_then(|v| {
                v.get("texbinDir")
                    .and_then(|d| d.as_str())
                    .map(str::to_owned)
            }))
    }

    fn set_texbin(&self, dir: Option<&str>) -> Result<(), AppErrorKind> {
        let json = serde_json::json!({ "texbinDir": dir }).to_string();
        let now = self.clock.now_utc();
        self.db.write(|c| {
            c.execute(
                "INSERT INTO app_setting (key, value_json, updated_at) VALUES ('toolchain', ?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                [json.as_str(), now.as_str()],
            )
            .map(|_| ())
            .map_err(db_err("write toolchain"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FixedClock;

    #[test]
    fn stores_and_clears_the_texbin_dir() {
        let (_tmp, db) = crate::db::test_util::db();
        let cfg = SqliteToolchainConfig::new(Arc::new(db), Arc::new(FixedClock("t".into())));
        assert_eq!(cfg.texbin().unwrap(), None);
        cfg.set_texbin(Some("/opt/texlive/2026/bin/universal-darwin"))
            .unwrap();
        assert_eq!(
            cfg.texbin().unwrap().as_deref(),
            Some("/opt/texlive/2026/bin/universal-darwin")
        );
        cfg.set_texbin(None).unwrap();
        assert_eq!(cfg.texbin().unwrap(), None);
    }
}
