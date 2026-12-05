//! Settings use cases behind the `SettingsRepository` port.

use crate::error::AppErrorKind;
use domain::settings::{EDITOR_FONT_MAX, EDITOR_FONT_MIN, Settings, SettingsChange, SettingsError};

/// Port: where global settings are persisted (JSON file now, SQLite in M1-04).
pub trait SettingsRepository: Send + Sync {
    fn load(&self) -> Result<Option<Settings>, AppErrorKind>;
    fn save(&self, settings: &Settings) -> Result<(), AppErrorKind>;
}

pub fn get(repo: &dyn SettingsRepository) -> Result<Settings, AppErrorKind> {
    Ok(repo.load()?.unwrap_or_default().sanitized())
}

pub fn update(
    repo: &dyn SettingsRepository,
    change: SettingsChange,
) -> Result<Settings, AppErrorKind> {
    let next = get(repo)?.apply(change).map_err(|e| match e {
        SettingsError::FontSizeOutOfRange { value } => AppErrorKind::InvalidArgument {
            field: "editorFontSize",
            reason: format!("{value} is outside {EDITOR_FONT_MIN}–{EDITOR_FONT_MAX}"),
        },
    })?;
    repo.save(&next)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::settings::Theme;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Memory(Mutex<Option<Settings>>);
    impl SettingsRepository for Memory {
        fn load(&self) -> Result<Option<Settings>, AppErrorKind> {
            Ok(*self.0.lock().unwrap())
        }
        fn save(&self, s: &Settings) -> Result<(), AppErrorKind> {
            *self.0.lock().unwrap() = Some(*s);
            Ok(())
        }
    }

    #[test]
    fn defaults_then_persists_updates() {
        let repo = Memory::default();
        assert_eq!(get(&repo).unwrap(), Settings::default());
        let s = update(
            &repo,
            SettingsChange {
                theme: Some(Theme::Dark),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(get(&repo).unwrap(), s);
        let err = update(
            &repo,
            SettingsChange {
                editor_font_size: Some(40),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(
            err,
            AppErrorKind::InvalidArgument {
                field: "editorFontSize",
                ..
            }
        ));
        assert_eq!(get(&repo).unwrap(), s, "a rejected update changes nothing");
    }
}
