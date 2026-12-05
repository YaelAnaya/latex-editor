use lsp_bridge::{Bridge, BridgeConfig, LspState};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::ipc::Channel;
use tauri::{Manager, State};
use tokio::sync::mpsc;

/// The spike opens the repo fixture read-only (nothing is ever written).
fn project_root() -> PathBuf {
    std::env::var_os("SPIKE_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../tests/fixtures/multi-file"))
        .canonicalize()
        .expect("project folder")
}

fn texlab_path() -> PathBuf {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
    let os = if cfg!(target_os = "macos") { "macos" } else if cfg!(windows) { "windows" } else { "linux" };
    let exe = if cfg!(windows) { "texlab.exe" } else { "texlab" };
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../bin/{arch}-{os}/{exe}"))
}

#[derive(Default)]
struct AppState {
    bridge: Mutex<Option<Bridge>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectInfo {
    root_uri: String,
    files: Vec<String>,
}

#[tauri::command]
fn project_info() -> Result<ProjectInfo, String> {
    let root = project_root();
    let mut files = Vec::new();
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else if matches!(p.extension().and_then(|x| x.to_str()), Some("tex" | "bib")) {
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    walk(&root, &root, &mut files);
    files.sort();
    let root_uri = tauri::Url::from_directory_path(&root).map_err(|_| "root uri")?.to_string();
    Ok(ProjectInfo { root_uri, files })
}

/// Reads a file by URI, confined to the Project Folder by the bridge policy.
#[tauri::command]
fn read_file(state: State<AppState>, uri: String) -> Result<String, String> {
    let guard = state.bridge.lock().unwrap();
    let bridge = guard.as_ref().ok_or("not connected")?;
    let path = bridge.policy().check_uri(&uri).map_err(|e| e.to_string())?;
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// Starts TexLab behind the bridge; server→client messages stream on `on_message`.
#[tauri::command]
async fn lsp_connect(state: State<'_, AppState>, on_message: Channel<String>) -> Result<(), String> {
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let cfg = BridgeConfig::new(texlab_path(), project_root()); // empty PATH: restricted mode
    let bridge = Bridge::start(cfg, tx).await.map_err(|e| format!("{e:#}"))?;
    let mut st = bridge.state();
    tauri::async_runtime::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if on_message.send(msg).is_err() {
                break;
            }
        }
    });
    tauri::async_runtime::spawn(async move {
        while st.changed().await.is_ok() {
            let s: LspState = *st.borrow();
            println!("SPIKE_LOG lsp-state {s:?}");
        }
    });
    *state.bridge.lock().unwrap() = Some(bridge);
    Ok(())
}

#[tauri::command]
fn lsp_send(state: State<AppState>, message: String) -> Result<(), String> {
    let guard = state.bridge.lock().unwrap();
    guard.as_ref().ok_or("not connected")?.client_message(&message);
    Ok(())
}

/// Test hook: kill TexLab to exercise restart + buffer replay.
#[tauri::command]
async fn lsp_kill(state: State<'_, AppState>) -> Result<u64, String> {
    let bridge = state.bridge.lock().unwrap().clone().ok_or("not connected")?;
    let generation = bridge.generation();
    bridge.kill_server().await;
    Ok(generation)
}

#[tauri::command]
fn lsp_status(state: State<AppState>) -> Result<(String, u64, Vec<String>), String> {
    let guard = state.bridge.lock().unwrap();
    let b = guard.as_ref().ok_or("not connected")?;
    let s = format!("{:?}", *b.state().borrow());
    Ok((s, b.generation(), b.events()))
}

#[tauri::command]
fn autorun_requested() -> bool {
    std::env::var("SPIKE_AUTORUN").as_deref() == Ok("1")
}

#[tauri::command]
fn spike_log(line: String) {
    println!("SPIKE_LOG {line}");
}

#[tauri::command]
async fn report_selftest(app: tauri::AppHandle, state: State<'_, AppState>, report: String) -> Result<(), String> {
    println!("SELFTEST_REPORT {report}");
    if std::env::var("SPIKE_EXIT_AFTER_REPORT").as_deref() == Ok("1") {
        let bridge = state.bridge.lock().unwrap().clone();
        if let Some(b) = bridge {
            b.shutdown().await;
        }
        app.exit(0);
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            project_info,
            read_file,
            lsp_connect,
            lsp_send,
            lsp_kill,
            lsp_status,
            autorun_requested,
            spike_log,
            report_selftest
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
