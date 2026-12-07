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

use application::build::{View, ViewState};
use contract::build as cb;
use domain::build as db;
use domain::magic::Engine;

pub fn engine_to_dto(e: Engine) -> cb::Engine {
    match e {
        Engine::Pdflatex => cb::Engine::Pdflatex,
        Engine::Xelatex => cb::Engine::Xelatex,
        Engine::Lualatex => cb::Engine::Lualatex,
    }
}

fn engine_from_dto(e: cb::Engine) -> Engine {
    match e {
        cb::Engine::Pdflatex => Engine::Pdflatex,
        cb::Engine::Xelatex => Engine::Xelatex,
        cb::Engine::Lualatex => Engine::Lualatex,
    }
}

pub fn trigger_from_dto(t: cb::BuildTrigger) -> db::Trigger {
    match t {
        cb::BuildTrigger::Manual => db::Trigger::Manual,
        cb::BuildTrigger::Auto => db::Trigger::Auto,
    }
}

fn trigger_to_dto(t: db::Trigger) -> cb::BuildTrigger {
    match t {
        db::Trigger::Manual => cb::BuildTrigger::Manual,
        db::Trigger::Auto => cb::BuildTrigger::Auto,
    }
}

pub fn project_settings_to_dto(s: db::BuildSettings) -> cb::ProjectSettings {
    cb::ProjectSettings {
        engine: engine_to_dto(s.engine),
        auto_build: s.auto_build,
        auto_save: s.auto_save,
        debounce_ms: s.debounce_ms,
        timeout_seconds: s.timeout_seconds,
    }
}

pub fn settings_change_from_dto(p: cb::ProjectSettingsPatch) -> db::BuildSettingsChange {
    db::BuildSettingsChange {
        engine: p.engine.map(engine_from_dto),
        auto_build: p.auto_build,
        auto_save: p.auto_save,
        debounce_ms: p.debounce_ms,
        timeout_seconds: p.timeout_seconds,
    }
}

pub fn build_status_to_dto(v: &View, available: bool) -> cb::BuildStatus {
    cb::BuildStatus {
        state: match v.state {
            ViewState::Idle => cb::BuildStateKind::Idle,
            ViewState::Queued => cb::BuildStateKind::Queued,
            ViewState::Preparing => cb::BuildStateKind::Preparing,
            ViewState::Running => cb::BuildStateKind::Running,
            ViewState::Validating => cb::BuildStateKind::Validating,
            ViewState::Canceling => cb::BuildStateKind::Canceling,
        },
        active: v.active.as_ref().map(|a| cb::ActiveBuild {
            build_id: a.build_id.clone(),
            trigger: trigger_to_dto(a.trigger),
            main_document: a.plan.main_document.clone(),
            engine: engine_to_dto(a.plan.engine),
        }),
        pending: v.pending.map(trigger_to_dto),
        last: v.last.as_ref().map(|l| cb::BuildResult {
            build_id: l.build_id.clone(),
            trigger: trigger_to_dto(l.trigger),
            main_document: l.main_document.clone(),
            engine: engine_to_dto(l.engine),
            status: match l.status {
                db::Status::Succeeded => cb::BuildResultStatus::Succeeded,
                db::Status::Canceled | db::Status::Interrupted => cb::BuildResultStatus::Canceled,
                _ => cb::BuildResultStatus::Failed,
            },
            error_code: l.error_code.clone(),
            failed_tool: l.failed_tool.clone(),
        }),
        available,
    }
}

/// The state before the Workspace's scheduler exists.
pub fn idle_build_status(available: bool) -> cb::BuildStatus {
    cb::BuildStatus {
        state: cb::BuildStateKind::Idle,
        active: None,
        pending: None,
        last: None,
        available,
    }
}
