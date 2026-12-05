//! Composition root: builds adapters, registers IPC commands. No business
//! logic lives here (TRD §1: IPC composes adapters).

mod dto;
mod errors;

use application::app_info::app_info as describe;
use application::settings::{self as settings_uc, SettingsRepository};
use contract::error::AppError;
use contract::settings::{Settings, SettingsPatch};
use contract::system::{AppInfo, CspViolation};
use infrastructure::settings_file::JsonFileSettings;
use infrastructure::version::CrateVersion;
use std::sync::Mutex;
use tauri::{Manager, State};

struct AppState {
    settings: Box<dyn SettingsRepository>,
    /// Serializes read-modify-write of settings.
    settings_lock: Mutex<()>,
}

#[tauri::command]
fn app_info() -> AppInfo {
    let i = describe(&CrateVersion(env!("CARGO_PKG_VERSION")));
    AppInfo {
        name: i.name,
        identifier: i.identifier,
        version: i.version,
    }
}

#[tauri::command]
fn settings_get(state: State<AppState>) -> Result<Settings, AppError> {
    settings_uc::get(state.settings.as_ref())
        .map(dto::settings_to_dto)
        .map_err(errors::to_app_error)
}

#[tauri::command]
fn settings_update(state: State<AppState>, patch: serde_json::Value) -> Result<Settings, AppError> {
    let patch: SettingsPatch = errors::parse_payload(patch, "patch", 4096)?;
    let _guard = state
        .settings_lock
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    settings_uc::update(state.settings.as_ref(), dto::patch_from_dto(patch))
        .map(dto::settings_to_dto)
        .map_err(errors::to_app_error)
}

/// CSP violations reported by the WebView. Goes to the app log (stderr until
/// the rotating log exists); never includes document content.
#[tauri::command]
fn log_csp_violation(violation: CspViolation) {
    let clip = |s: &str| s.chars().take(200).collect::<String>();
    eprintln!(
        "csp-violation directive={} blocked={} source={}",
        clip(&violation.directive),
        clip(&violation.blocked),
        clip(&violation.source)
    );
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let data = app.path().app_data_dir()?;
            app.manage(AppState {
                settings: Box::new(JsonFileSettings::new(data.join("settings.json"))),
                settings_lock: Mutex::new(()),
            });
            // An unbundled binary started from a terminal opens behind other windows otherwise (M0-01).
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            settings_get,
            settings_update,
            log_csp_violation
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}

#[cfg(test)]
mod tests {
    /// The handler list above and the contract's command list must agree.
    #[test]
    fn registered_commands_match_the_contract() {
        let src = include_str!("lib.rs");
        let start = src.find("generate_handler![").unwrap() + "generate_handler![".len();
        let end = start + src[start..].find(']').unwrap();
        let mut registered: Vec<&str> = src[start..end]
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let mut contract: Vec<&str> = contract::COMMANDS.to_vec();
        registered.sort_unstable();
        contract.sort_unstable();
        assert_eq!(registered, contract);
    }
}
