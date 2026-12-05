//! M1-03 settings file. Since M1-04 settings live in SQLite; this reader remains
//! only for the one-time import (`SqliteSettings::import_legacy_json`).
//! Atomic replace (temp file + fsync + rename) so a crash never leaves half a file.

use application::error::AppErrorKind;
use application::settings::SettingsRepository;
use domain::settings::{Language, Settings, Theme};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

pub struct JsonFileSettings {
    path: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    version: u32,
    theme: String,
    language: String,
    editor_font_size: u8,
}

impl JsonFileSettings {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

fn io(operation: &'static str) -> impl Fn(std::io::Error) -> AppErrorKind {
    move |e| AppErrorKind::Io {
        operation,
        message: e.kind().to_string(),
    }
}

impl SettingsRepository for JsonFileSettings {
    fn load(&self) -> Result<Option<Settings>, AppErrorKind> {
        let bytes = match std::fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io("read settings")(e)),
        };
        // A corrupt or foreign file falls back to defaults; it is replaced on the next save.
        let Ok(s) = serde_json::from_slice::<Stored>(&bytes) else {
            return Ok(None);
        };
        let theme = match s.theme.as_str() {
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => Theme::System,
        };
        let language = match s.language.as_str() {
            "en" => Language::En,
            "es" => Language::Es,
            _ => Language::System,
        };
        Ok(Some(
            Settings {
                theme,
                language,
                editor_font_size: s.editor_font_size,
            }
            .sanitized(),
        ))
    }

    fn save(&self, s: &Settings) -> Result<(), AppErrorKind> {
        let stored = Stored {
            version: 1,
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
        };
        let dir = self.path.parent().ok_or(AppErrorKind::Internal {
            message: "settings path has no parent".into(),
        })?;
        std::fs::create_dir_all(dir).map_err(io("create settings dir"))?;
        let tmp = self
            .path
            .with_extension(format!("json.tmp-{}", std::process::id()));
        let bytes = serde_json::to_vec_pretty(&stored).map_err(|e| AppErrorKind::Internal {
            message: e.to_string(),
        })?;
        let mut f = std::fs::File::create(&tmp).map_err(io("write settings"))?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(io("write settings"))?;
        drop(f);
        std::fs::rename(&tmp, &self.path).map_err(io("replace settings"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_survives_corruption() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nested/settings.json");
        let repo = JsonFileSettings::new(path.clone());
        assert_eq!(repo.load().unwrap(), None);
        let s = Settings {
            theme: Theme::Dark,
            language: Language::Es,
            editor_font_size: 18,
        };
        repo.save(&s).unwrap();
        assert_eq!(repo.load().unwrap(), Some(s));
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1,
            "no temp file left"
        );
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(repo.load().unwrap(), None);
        std::fs::write(
            &path,
            r#"{"version":1,"theme":"neon","language":"fr","editorFontSize":99}"#,
        )
        .unwrap();
        assert_eq!(
            repo.load().unwrap(),
            Some(Settings {
                editor_font_size: 24,
                ..Settings::default()
            })
        );
    }
}
