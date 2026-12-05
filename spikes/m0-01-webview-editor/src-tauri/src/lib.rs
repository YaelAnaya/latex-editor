use serde::Serialize;
use tauri::Manager;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebviewInfo {
    tauri_version: &'static str,
    webview_version: Option<String>,
    os: &'static str,
    arch: &'static str,
}

/// Versions for the M0-01 version matrix.
#[tauri::command]
fn webview_info() -> WebviewInfo {
    WebviewInfo {
        tauri_version: tauri::VERSION,
        webview_version: tauri::webview_version().ok(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
    }
}

/// `SPIKE_AUTORUN=1` runs the in-WebView self-test on startup.
#[tauri::command]
fn autorun_requested() -> bool {
    std::env::var("SPIKE_AUTORUN").as_deref() == Ok("1")
}

/// Diagnostic line from the WebView (progress and JS errors) to stdout.
#[tauri::command]
fn spike_log(line: String) {
    println!("SPIKE_LOG {line}");
}

/// Prints the self-test report on stdout so a terminal run captures evidence;
/// exits when `SPIKE_EXIT_AFTER_REPORT=1`.
#[tauri::command]
fn report_selftest(app: tauri::AppHandle, report: String) {
    println!("SELFTEST_REPORT {report}");
    if std::env::var("SPIKE_EXIT_AFTER_REPORT").as_deref() == Ok("1") {
        app.exit(0);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // An unbundled binary launched from a terminal opens behind other
            // windows on macOS; bring it to the front so rAF-driven tests run.
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            webview_info,
            autorun_requested,
            spike_log,
            report_selftest
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
