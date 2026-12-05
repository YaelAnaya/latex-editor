//! Conversions between domain types and the IPC contract. Kept in the shell so
//! neither the domain nor the contract depends on the other.

use contract::settings as c;
use domain::settings as d;

pub fn settings_to_dto(s: d::Settings) -> c::Settings {
    c::Settings {
        theme: match s.theme {
            d::Theme::System => c::ThemePreference::System,
            d::Theme::Light => c::ThemePreference::Light,
            d::Theme::Dark => c::ThemePreference::Dark,
        },
        language: match s.language {
            d::Language::System => c::LanguagePreference::System,
            d::Language::En => c::LanguagePreference::En,
            d::Language::Es => c::LanguagePreference::Es,
        },
        editor_font_size: s.editor_font_size,
    }
}

pub fn patch_from_dto(p: c::SettingsPatch) -> d::SettingsChange {
    d::SettingsChange {
        theme: p.theme.map(|t| match t {
            c::ThemePreference::System => d::Theme::System,
            c::ThemePreference::Light => d::Theme::Light,
            c::ThemePreference::Dark => d::Theme::Dark,
        }),
        language: p.language.map(|l| match l {
            c::LanguagePreference::System => d::Language::System,
            c::LanguagePreference::En => d::Language::En,
            c::LanguagePreference::Es => d::Language::Es,
        }),
        editor_font_size: p.editor_font_size,
    }
}
