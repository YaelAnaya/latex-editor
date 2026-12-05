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

use contract::toolchain as ct;
use contract::trust as cr;
use domain::toolchain::ToolState;
use domain::trust as dt;

pub fn tool_status(name: &str, state: ToolState) -> ct::ToolStatus {
    match state {
        ToolState::Ready { version } => ct::ToolStatus {
            name: name.into(),
            state: ct::ToolStateKind::Ready,
            version: Some(version),
            reason: None,
        },
        ToolState::Missing => ct::ToolStatus {
            name: name.into(),
            state: ct::ToolStateKind::Missing,
            version: None,
            reason: None,
        },
        ToolState::Invalid { reason } => ct::ToolStatus {
            name: name.into(),
            state: ct::ToolStateKind::Invalid,
            version: None,
            reason: Some(reason),
        },
    }
}

pub fn capabilities_to_dto(c: dt::Capabilities) -> cr::Capabilities {
    cr::Capabilities {
        build: c.build,
        git: c.git,
        shell_escape: c.shell_escape.map(|s| match s {
            dt::ShellEscape::Off => cr::ShellEscapeMode::Off,
            dt::ShellEscape::Restricted => cr::ShellEscapeMode::Restricted,
        }),
        texlab_path: c.texlab_path,
    }
}

pub fn trust_event(change: cr::TrustChange, confirmed: bool) -> dt::TrustEvent {
    match change {
        cr::TrustChange::Grant => dt::TrustEvent::Grant,
        cr::TrustChange::Revoke => dt::TrustEvent::Revoke,
        cr::TrustChange::EnableRestrictedShellEscape => {
            dt::TrustEvent::EnableRestrictedShellEscape { confirmed }
        }
        cr::TrustChange::DisableRestrictedShellEscape => {
            dt::TrustEvent::DisableRestrictedShellEscape
        }
    }
}
