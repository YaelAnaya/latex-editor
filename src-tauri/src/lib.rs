//! Composition root: builds adapters, registers IPC commands. No business
//! logic lives here (TRD §1: IPC composes adapters).

use application::app_info::{AppInfo, app_info as describe};
use infrastructure::version::CrateVersion;
use tauri::Manager;

#[tauri::command]
fn app_info() -> AppInfo {
    describe(&CrateVersion(env!("CARGO_PKG_VERSION")))
}

/// CSP violations reported by the WebView. Goes to the app log (stderr until
/// the rotating log exists); never includes document content.
#[tauri::command]
fn log_csp_violation(directive: String, blocked: String, source: String) {
    let clip = |s: &str| s.chars().take(200).collect::<String>();
    eprintln!(
        "csp-violation directive={} blocked={} source={}",
        clip(&directive),
        clip(&blocked),
        clip(&source)
    );
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // An unbundled binary started from a terminal opens behind other windows otherwise (M0-01).
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![app_info, log_csp_violation])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}
