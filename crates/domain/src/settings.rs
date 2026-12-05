//! Global settings and their invariants (brief §3: editor font 10–24 px).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    System,
    En,
    Es,
}

pub const EDITOR_FONT_MIN: u8 = 10;
pub const EDITOR_FONT_MAX: u8 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub theme: Theme,
    pub language: Language,
    pub editor_font_size: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            language: Language::System,
            editor_font_size: 14,
        }
    }
}

/// A partial update; `None` keeps the current value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettingsChange {
    pub theme: Option<Theme>,
    pub language: Option<Language>,
    pub editor_font_size: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsError {
    FontSizeOutOfRange { value: u8 },
}

impl Settings {
    /// Rejects (does not clamp) invalid input: the UI clamps, the backend validates.
    pub fn apply(self, change: SettingsChange) -> Result<Settings, SettingsError> {
        if let Some(v) = change.editor_font_size
            && !(EDITOR_FONT_MIN..=EDITOR_FONT_MAX).contains(&v)
        {
            return Err(SettingsError::FontSizeOutOfRange { value: v });
        }
        Ok(Settings {
            theme: change.theme.unwrap_or(self.theme),
            language: change.language.unwrap_or(self.language),
            editor_font_size: change.editor_font_size.unwrap_or(self.editor_font_size),
        })
    }

    /// Repairs a persisted value that may come from an older or hand-edited file.
    pub fn sanitized(self) -> Settings {
        Settings {
            editor_font_size: self
                .editor_font_size
                .clamp(EDITOR_FONT_MIN, EDITOR_FONT_MAX),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_partial_changes_and_rejects_out_of_range() {
        let s = Settings::default();
        let s2 = s
            .apply(SettingsChange {
                theme: Some(Theme::Dark),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            (s2.theme, s2.language, s2.editor_font_size),
            (Theme::Dark, Language::System, 14)
        );
        for bad in [0, 9, 25, 255] {
            let change = SettingsChange {
                editor_font_size: Some(bad),
                ..Default::default()
            };
            assert_eq!(
                s.apply(change),
                Err(SettingsError::FontSizeOutOfRange { value: bad })
            );
        }
        assert_eq!(
            Settings {
                editor_font_size: 99,
                ..s
            }
            .sanitized()
            .editor_font_size,
            24
        );
    }
}
