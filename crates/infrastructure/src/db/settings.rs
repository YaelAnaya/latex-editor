//! Global settings in `app_setting` (key `settings`, JSON value).

use super::{Database, db_err};
use crate::settings_file::JsonFileSettings;
use application::error::AppErrorKind;
use application::ports::Clock;
use application::settings::SettingsRepository;
use domain::settings::{Language, Settings, Theme};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

const KEY: &str = "settings";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Value {
    theme: String,
    language: String,
    editor_font_size: u8,
}

fn to_value(s: &Settings) -> Value {
    Value {
        theme: match s.theme {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
        .into(),
        language: match s.language {
            Language::System => "system",
            Language::En => "en",
            Language::Es => "es",
        }
        .into(),
        editor_font_size: s.editor_font_size,
    }
}

fn from_value(v: Value) -> Settings {
    let theme = match v.theme.as_str() {
        "light" => Theme::Light,
        "dark" => Theme::Dark,
        _ => Theme::System,
    };
    let language = match v.language.as_str() {
        "en" => Language::En,
        "es" => Language::Es,
        _ => Language::System,
    };
    Settings {
        theme,
        language,
        editor_font_size: v.editor_font_size,
    }
    .sanitized()
}

pub struct SqliteSettings {
    db: Arc<Database>,
    clock: Arc<dyn Clock>,
}

impl SqliteSettings {
    pub fn new(db: Arc<Database>, clock: Arc<dyn Clock>) -> Self {
        Self { db, clock }
    }

    /// One-time import of the M1-03 `settings.json`; the file is removed once stored.
    pub fn import_legacy_json(&self, legacy: &Path) -> Result<bool, AppErrorKind> {
        if !legacy.exists() || self.load()?.is_some() {
            return Ok(false);
        }
        let Some(s) = JsonFileSettings::new(legacy.to_path_buf()).load()? else {
            return Ok(false);
        };
        self.save(&s)?;
        let _ = std::fs::remove_file(legacy);
        Ok(true)
    }
}

impl SettingsRepository for SqliteSettings {
    fn load(&self) -> Result<Option<Settings>, AppErrorKind> {
        let raw: Option<String> = self.db.read(|c| {
            c.query_row(
                "SELECT value_json FROM app_setting WHERE key = ?1",
                [KEY],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err("read settings"))
        })?;
        // A value that no longer parses is treated as absent and replaced on the next save.
        Ok(raw
            .and_then(|j| serde_json::from_str::<Value>(&j).ok())
            .map(from_value))
    }

    fn save(&self, s: &Settings) -> Result<(), AppErrorKind> {
        let json = serde_json::to_string(&to_value(s)).map_err(|e| AppErrorKind::Internal {
            message: e.to_string(),
        })?;
        let now = self.clock.now_utc();
        self.db.write(|c| {
            c.execute(
                "INSERT INTO app_setting (key, value_json, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                [KEY, json.as_str(), now.as_str()],
            )
            .map(|_| ())
            .map_err(db_err("write settings"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FixedClock;

    #[test]
    fn round_trip_survives_restart_and_imports_legacy_json() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("workspace.sqlite3");
        let legacy = tmp.path().join("settings.json");
        std::fs::write(
            &legacy,
            r#"{"version":1,"theme":"dark","language":"es","editorFontSize":18}"#,
        )
        .unwrap();
        {
            let repo = SqliteSettings::new(
                Arc::new(Database::open(&path).unwrap()),
                Arc::new(FixedClock("t1".into())),
            );
            assert!(repo.import_legacy_json(&legacy).unwrap());
            assert!(!legacy.exists(), "legacy file removed after import");
            assert_eq!(
                repo.load().unwrap(),
                Some(Settings {
                    theme: Theme::Dark,
                    language: Language::Es,
                    editor_font_size: 18
                })
            );
            repo.save(&Settings {
                theme: Theme::Light,
                ..Settings::default()
            })
            .unwrap();
        }
        let repo = SqliteSettings::new(
            Arc::new(Database::open(&path).unwrap()),
            Arc::new(FixedClock("t2".into())),
        );
        assert_eq!(
            repo.load().unwrap().map(|s| s.theme),
            Some(Theme::Light),
            "persisted across a restart"
        );
        std::fs::write(
            &legacy,
            r#"{"version":1,"theme":"dark","language":"es","editorFontSize":18}"#,
        )
        .unwrap();
        assert!(
            !repo.import_legacy_json(&legacy).unwrap(),
            "never overrides existing settings"
        );
    }
}
