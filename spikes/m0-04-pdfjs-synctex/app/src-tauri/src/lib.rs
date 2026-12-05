//! M0-04 spike app: builds the `synctex-geometry` fixture with the M0-03
//! runner, serves Artifact bytes to PDF.js three ways (benchmark) and answers
//! forward/inverse SyncTeX queries behind the manifest freshness check.

use anyhow::{anyhow, Context, Result};
use build_runner::{build, BuildRequest, Engine, ShellEscape, Toolchain};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use synctex_sync::{freshness, Freshness, Manifest, PageBoxes, ViewHit};
use tauri::http::{header, Response as HttpResponse, StatusCode};
use tauri::ipc::Response;
use tauri::{Manager, State};

const TEXBIN: &str = "/Library/TeX/texbin";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../tests/fixtures/synctex-geometry")
}

#[derive(Clone)]
struct Artifact {
    pdf: PathBuf,
    /// For Builds: snapshot root, manifest. None for benchmark PDFs.
    build: Option<(PathBuf, Manifest)>,
}

#[derive(Default)]
struct AppState {
    project: Mutex<Option<PathBuf>>,
    artifacts: Mutex<HashMap<String, Artifact>>,
    protocol_requests: AtomicU64,
    protocol_bytes: AtomicU64,
}

impl AppState {
    fn artifact(&self, id: &str) -> Result<Artifact, String> {
        self.artifacts.lock().unwrap().get(id).cloned().ok_or_else(|| format!("unknown artifact {id}"))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArtifactInfo {
    id: String,
    main: Option<String>,
    size: u64,
    boxes: Vec<PageBoxes>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    artifact: String,
    file: String,
    marker: String,
    line: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Prepared {
    artifacts: Vec<ArtifactInfo>,
    markers: Vec<Marker>,
    /// Source text of every fixture file (the "open buffers" of the self-test).
    sources: HashMap<String, String>,
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

/// A valid PDF of `pages` pages, each with an uncompressed random RGB image:
/// large and incompressible, to benchmark byte transport.
fn make_big_pdf(path: &Path, pages: usize, side: usize) -> Result<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut offsets = Vec::new();
    let mut pos: usize = 0;
    let put = |f: &mut std::io::BufWriter<std::fs::File>, bytes: &[u8], pos: &mut usize| -> Result<()> {
        f.write_all(bytes)?;
        *pos += bytes.len();
        Ok(())
    };
    put(&mut f, b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n", &mut pos)?;
    // 1: catalog, 2: pages, then per page: page, content, image.
    let n_obj = 2 + pages * 3;
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 3 + i * 3)).collect();
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    for id in 1..=n_obj {
        offsets.push(pos);
        let head = format!("{id} 0 obj\n");
        put(&mut f, head.as_bytes(), &mut pos)?;
        if id == 1 {
            put(&mut f, b"<< /Type /Catalog /Pages 2 0 R >>\n", &mut pos)?;
        } else if id == 2 {
            put(&mut f, format!("<< /Type /Pages /Count {pages} /Kids [{}] >>\n", kids.join(" ")).as_bytes(), &mut pos)?;
        } else {
            let k = (id - 3) % 3;
            match k {
                0 => put(&mut f, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {} 0 R /Resources << /XObject << /Im0 {} 0 R >> >> >>\n", id + 1, id + 2).as_bytes(), &mut pos)?,
                1 => {
                    let content = "q 500 0 0 500 56 146 cm /Im0 Do Q";
                    put(&mut f, format!("<< /Length {} >>\nstream\n{content}\nendstream\n", content.len()).as_bytes(), &mut pos)?;
                }
                _ => {
                    let len = side * side * 3;
                    put(&mut f, format!("<< /Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {len} >>\nstream\n").as_bytes(), &mut pos)?;
                    let mut buf = vec![0u8; len];
                    for chunk in buf.chunks_mut(8) {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        let b = seed.to_le_bytes();
                        chunk.copy_from_slice(&b[..chunk.len()]);
                    }
                    put(&mut f, &buf, &mut pos)?;
                    put(&mut f, b"\nendstream\n", &mut pos)?;
                }
            }
        }
        put(&mut f, b"endobj\n", &mut pos)?;
    }
    let xref = pos;
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", n_obj + 1);
    for o in &offsets {
        table.push_str(&format!("{o:010} 00000 n \n"));
    }
    table.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", n_obj + 1));
    put(&mut f, table.as_bytes(), &mut pos)?;
    f.flush()?;
    Ok(())
}

fn markers_of(project: &Path, rel: &str) -> Vec<(String, u32)> {
    std::fs::read_to_string(project.join(rel))
        .unwrap_or_default()
        .lines()
        .enumerate()
        .filter_map(|(i, l)| l.split_whitespace().find(|w| w.starts_with("MARK")).map(|w| (w.to_owned(), i as u32 + 1)))
        .collect()
}

#[tauri::command]
async fn prepare(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<Prepared, String> {
    let r: Result<Prepared> = async {
        let base = app.path().app_cache_dir()?.join("spike-m0-04");
        let _ = std::fs::remove_dir_all(&base);
        let project = base.join("project");
        copy_dir(&fixture(), &project)?;
        let tc = Toolchain { texbin: TEXBIN.into(), perl_dir: "/usr/bin".into(), extra_path: vec![] };
        let mut infos = Vec::new();
        let mut markers = Vec::new();
        let mut arts = HashMap::new();
        for (main, files) in [("main.tex", vec!["main.tex", "capítulos/sección.tex"]), ("cropped.tex", vec!["cropped.tex"]), ("rotated.tex", vec!["rotated.tex"])] {
            let id = main.trim_end_matches(".tex").to_owned();
            let req = BuildRequest {
                project: project.clone(),
                build_dir: base.join(format!("cache/main/{id}")),
                artifacts_dir: base.join("cache/artifacts"),
                build_id: id.clone(),
                main: main.into(),
                engine: Engine::Pdflatex,
                shell_escape: ShellEscape::Off,
                timeout: Duration::from_secs(120),
                cd_to_main: true,
            };
            let (_tx, rx) = tokio::sync::oneshot::channel();
            let res = build(&tc, &req, rx).await?;
            let a = res.artifact.ok_or_else(|| anyhow!("{main} failed: {}", res.output))?;
            let manifest = Manifest::load(&a.dir)?;
            let snapshot = req.build_dir.join("src").canonicalize()?;
            infos.push(ArtifactInfo { id: id.clone(), main: Some(main.into()), size: std::fs::metadata(&a.pdf)?.len(), boxes: synctex_sync::page_boxes(&a.pdf)? });
            for f in files {
                for (marker, line) in markers_of(&project, f) {
                    markers.push(Marker { artifact: id.clone(), file: f.into(), marker, line });
                }
            }
            arts.insert(id, Artifact { pdf: a.pdf, build: Some((snapshot, manifest)) });
        }
        for (id, pages, side) in [("bench-20mb", 7usize, 1000usize), ("bench-90mb", 30, 1000)] {
            let pdf = base.join(format!("{id}.pdf"));
            make_big_pdf(&pdf, pages, side)?;
            infos.push(ArtifactInfo { id: id.into(), main: None, size: std::fs::metadata(&pdf)?.len(), boxes: synctex_sync::page_boxes(&pdf)? });
            arts.insert(id.into(), Artifact { pdf, build: None });
        }
        let mut sources = HashMap::new();
        for f in ["main.tex", "capítulos/sección.tex", "cropped.tex", "rotated.tex"] {
            sources.insert(f.to_owned(), std::fs::read_to_string(project.join(f))?);
        }
        *state.artifacts.lock().unwrap() = arts;
        *state.project.lock().unwrap() = Some(project);
        Ok(Prepared { artifacts: infos, markers, sources })
    }
    .await;
    r.map_err(|e| format!("{e:#}"))
}

/// Transport A: the whole PDF as one binary IPC response (ArrayBuffer, no base64).
#[tauri::command]
fn pdf_bytes(state: State<AppState>, id: String) -> Result<Response, String> {
    let a = state.artifact(&id)?;
    std::fs::read(&a.pdf).map(Response::new).map_err(|e| e.to_string())
}

/// Transport C: one byte range over binary IPC (for PDF.js PDFDataRangeTransport).
#[tauri::command]
fn pdf_range(state: State<AppState>, id: String, begin: u64, end: u64) -> Result<Response, String> {
    use std::io::{Read, Seek, SeekFrom};
    let a = state.artifact(&id)?;
    let mut f = std::fs::File::open(&a.pdf).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let end = end.min(len);
    if begin >= end {
        return Err("empty range".into());
    }
    f.seek(SeekFrom::Start(begin)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; (end - begin) as usize];
    f.read_exact(&mut buf).map_err(|e| e.to_string())?;
    state.protocol_requests.fetch_add(1, Ordering::Relaxed);
    state.protocol_bytes.fetch_add(buf.len() as u64, Ordering::Relaxed);
    Ok(Response::new(buf))
}

/// Transport B: private `artifact:` scheme with HTTP Range support, keyed by
/// artifact id (never a filesystem path).
fn serve_artifact(app: &tauri::AppHandle, req: &tauri::http::Request<Vec<u8>>) -> HttpResponse<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let state = app.state::<AppState>();
    let cors = |b: tauri::http::response::Builder| {
        b.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range")
            .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "Accept-Ranges, Content-Range, Content-Length")
    };
    if req.method() == tauri::http::Method::OPTIONS {
        return cors(HttpResponse::builder().status(StatusCode::NO_CONTENT)).body(Vec::new()).unwrap();
    }
    let id = req.uri().path().trim_start_matches('/').to_owned();
    let Ok(a) = state.artifact(&id) else {
        return cors(HttpResponse::builder().status(StatusCode::NOT_FOUND)).body(Vec::new()).unwrap();
    };
    let Ok(mut f) = std::fs::File::open(&a.pdf) else {
        return cors(HttpResponse::builder().status(StatusCode::NOT_FOUND)).body(Vec::new()).unwrap();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|v| {
        let (a, b) = v.strip_prefix("bytes=")?.split_once('-')?;
        let start: u64 = a.parse().ok()?;
        let end: u64 = if b.is_empty() { len - 1 } else { b.parse().ok()? };
        (start <= end && start < len).then_some((start, end.min(len - 1)))
    });
    state.protocol_requests.fetch_add(1, Ordering::Relaxed);
    let (status, start, end) = match range {
        Some((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e),
        None => (StatusCode::OK, 0, len.saturating_sub(1)),
    };
    let mut buf = vec![0u8; (end + 1 - start) as usize];
    if f.seek(SeekFrom::Start(start)).and_then(|_| f.read_exact(&mut buf)).is_err() {
        return cors(HttpResponse::builder().status(StatusCode::INTERNAL_SERVER_ERROR)).body(Vec::new()).unwrap();
    }
    state.protocol_bytes.fetch_add(buf.len() as u64, Ordering::Relaxed);
    let mut b = cors(HttpResponse::builder().status(status))
        .header(header::CONTENT_TYPE, "application/pdf")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, buf.len().to_string());
    if status == StatusCode::PARTIAL_CONTENT {
        b = b.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    b.body(buf).unwrap()
}

#[tauri::command]
fn transport_counters(state: State<AppState>, reset: bool) -> (u64, u64) {
    let r = (state.protocol_requests.load(Ordering::Relaxed), state.protocol_bytes.load(Ordering::Relaxed));
    if reset {
        state.protocol_requests.store(0, Ordering::Relaxed);
        state.protocol_bytes.store(0, Ordering::Relaxed);
    }
    r
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ForwardResult {
    freshness: Freshness,
    hits: Vec<ViewHit>,
}

fn build_of(a: &Artifact) -> Result<&(PathBuf, Manifest), String> {
    a.build.as_ref().ok_or_else(|| "not a Build artifact".to_owned())
}

/// Forward search, blocked unless the file (disk and open buffer) matches the manifest.
#[tauri::command]
fn synctex_forward(state: State<AppState>, id: String, file: String, line: u32, column: u32, buffer: Option<String>) -> Result<ForwardResult, String> {
    let a = state.artifact(&id)?;
    let (snapshot, manifest) = build_of(&a)?;
    let project = state.project.lock().unwrap().clone().ok_or("not prepared")?;
    let fr = freshness(&project, manifest, &file, buffer.as_deref());
    if fr != Freshness::Fresh {
        return Ok(ForwardResult { freshness: fr, hits: vec![] });
    }
    let hits = synctex_sync::view(&Path::new(TEXBIN).join("synctex"), &a.pdf, &snapshot.join(&file), line, column).map_err(|e| format!("{e:#}"))?;
    Ok(ForwardResult { freshness: fr, hits })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InverseResult {
    freshness: Option<Freshness>,
    file: Option<String>,
    line: Option<u32>,
    column: Option<i32>,
    raw_input: Option<String>,
}

/// Inverse search at SyncTeX coordinates; the target is mapped back through
/// the manifest and checked for freshness against `buffers` (open editors).
#[tauri::command]
fn synctex_inverse(state: State<AppState>, id: String, page: u32, x: f64, y: f64, buffers: HashMap<String, String>) -> Result<InverseResult, String> {
    let a = state.artifact(&id)?;
    let (snapshot, manifest) = build_of(&a)?;
    let project = state.project.lock().unwrap().clone().ok_or("not prepared")?;
    let hit = synctex_sync::edit(&Path::new(TEXBIN).join("synctex"), &a.pdf, page, x, y).map_err(|e| format!("{e:#}"))?;
    let Some(hit) = hit else {
        return Ok(InverseResult { freshness: None, file: None, line: None, column: None, raw_input: None });
    };
    let file = synctex_sync::to_project_path(snapshot, &hit.input, manifest);
    let fr = file.as_deref().map(|f| freshness(&project, manifest, f, buffers.get(f).map(String::as_str)));
    let fresh = fr == Some(Freshness::Fresh);
    Ok(InverseResult {
        freshness: fr,
        line: fresh.then_some(hit.line),
        column: fresh.then_some(hit.column),
        file: if fresh { file } else { None },
        raw_input: Some(hit.input),
    })
}

/// Test hook: rewrite a fixture file on disk (spike only).
#[tauri::command]
fn write_project_file(state: State<AppState>, file: String, text: String) -> Result<(), String> {
    let project = state.project.lock().unwrap().clone().ok_or("not prepared")?;
    if file.contains("..") || file.starts_with('/') {
        return Err("bad path".into());
    }
    std::fs::write(project.join(file), text).context("write").map_err(|e| format!("{e:#}"))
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
fn report_selftest(app: tauri::AppHandle, report: String) {
    println!("SELFTEST_REPORT {report}");
    if std::env::var("SPIKE_EXIT_AFTER_REPORT").as_deref() == Ok("1") {
        app.exit(0);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .register_asynchronous_uri_scheme_protocol("artifact", |ctx, req, responder| {
            let app = ctx.app_handle().clone();
            std::thread::spawn(move || responder.respond(serve_artifact(&app, &req)));
        })
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            prepare,
            pdf_bytes,
            pdf_range,
            transport_counters,
            synctex_forward,
            synctex_inverse,
            write_project_file,
            autorun_requested,
            spike_log,
            report_selftest
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
