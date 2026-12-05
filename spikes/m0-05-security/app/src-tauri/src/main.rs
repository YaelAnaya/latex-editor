//! Single instance (TRD §2): a second launch hands its arguments to the first
//! instance and exits; the first focuses its window and would open the
//! requested folder through the close flow. Each Project Folder is also
//! guarded by an OS lock against other copies of the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use security_guard::lock::{LockError, ProjectLock};
use std::sync::Mutex;
use tauri::Manager;

struct Held(Mutex<Option<ProjectLock>>);

fn main() {
    let project = std::env::args().skip_while(|a| a != "--project").nth(1);
    tauri::Builder::default()
        // Must be the first plugin registered.
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            println!("SPIKE_LOG second-instance argv={:?} cwd={cwd}", &argv[1..]);
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
            if std::env::var("SPIKE_EXIT_ON_SECOND").as_deref() == Ok("1") {
                app.exit(0);
            }
        }))
        .manage(Held(Mutex::new(None)))
        .setup(move |app| {
            println!("SPIKE_LOG first-instance pid={}", std::process::id());
            if let Some(p) = &project {
                let dir = app.path().app_data_dir()?.join("locks");
                let state = match ProjectLock::acquire(&dir, std::path::Path::new(p)) {
                    Ok(l) => {
                        let s = format!("acquired {}", l.path.display());
                        *app.state::<Held>().0.lock().unwrap() = Some(l);
                        s
                    }
                    Err(LockError::Held) => "held by another process: open read-only or refuse".into(),
                    Err(LockError::Io(e)) => format!("error {e}"),
                };
                println!("SPIKE_LOG project-lock {state}");
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
