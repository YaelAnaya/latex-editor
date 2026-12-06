//! The bridge against the real pinned TexLab (`scripts/fetch-texlab.sh`).
//! Without the binary these tests are skipped locally; CI fetches it, so there
//! they must run.
#![allow(clippy::unwrap_used)] // test helpers outside #[test] functions

use infrastructure::lsp::{Bridge, BridgeConfig, LspState};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;

fn texlab() -> Option<PathBuf> {
    let triple = match (std::env::consts::ARCH, std::env::consts::OS) {
        ("aarch64", "macos") => "aarch64-apple-darwin",
        ("x86_64", "macos") => "x86_64-apple-darwin",
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu",
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu",
        ("x86_64", "windows") => "x86_64-pc-windows-msvc.exe",
        ("aarch64", "windows") => "aarch64-pc-windows-msvc.exe",
        _ => return None,
    };
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../src-tauri/binaries/texlab-{triple}"));
    if p.exists() {
        return Some(p);
    }
    assert!(
        std::env::var_os("CI").is_none(),
        "CI must fetch TexLab first: {}",
        p.display()
    );
    eprintln!(
        "skipped: {} missing (run scripts/fetch-texlab.sh)",
        p.display()
    );
    None
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

/// (line, UTF-16 character) just after `needle` in `text`.
fn after(text: &str, needle: &str) -> Value {
    let idx = text.find(needle).unwrap() + needle.trim_end_matches('\n').len();
    let before = &text[..idx];
    json!({ "line": before.matches('\n').count(), "character": before.rsplit('\n').next().unwrap().encode_utf16().count() })
}

struct Harness {
    bridge: Bridge,
    rx: mpsc::UnboundedReceiver<String>,
    tmp: tempfile::TempDir,
    next: i64,
}

impl Harness {
    async fn start(texlab: PathBuf, customize: impl FnOnce(&Path, &mut BridgeConfig)) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/multi-file"),
            &project,
        );
        let mut cfg = BridgeConfig::new(texlab, project);
        cfg.backoff = vec![
            Duration::from_millis(200),
            Duration::from_millis(400),
            Duration::from_millis(800),
        ];
        customize(tmp.path(), &mut cfg);
        let (tx, rx) = mpsc::unbounded_channel();
        let bridge = Bridge::start(cfg, tx).await.expect("bridge start");
        Harness {
            bridge,
            rx,
            tmp,
            next: 0,
        }
    }

    fn disk(&self, rel: &str) -> String {
        std::fs::read_to_string(self.tmp.path().join("project").join(rel)).unwrap()
    }

    fn uri(&self, rel: &str) -> String {
        Url::from_file_path(
            self.tmp
                .path()
                .join("project")
                .canonicalize()
                .unwrap()
                .join(rel),
        )
        .unwrap()
        .to_string()
    }

    fn notify(&self, method: &str, params: Value) {
        self.bridge
            .client_message(&json!({"jsonrpc":"2.0","method":method,"params":params}).to_string());
    }

    fn open(&self, rel: &str, text: &str) -> String {
        let uri = self.uri(rel);
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"languageId":"latex","version":1,"text":text}}),
        );
        uri
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.bridge.client_message(
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let msg = tokio::time::timeout_at(deadline, self.rx.recv())
                .await
                .expect("timeout")
                .expect("closed");
            let v: Value = serde_json::from_str(&msg).unwrap();
            if v.get("id") == Some(&json!(id)) {
                return v;
            }
        }
    }

    /// Completion labels, retried while TexLab indexes the workspace.
    async fn completes(&mut self, params: Value, label: &str) -> bool {
        for _ in 0..25 {
            let r = self
                .request("textDocument/completion", params.clone())
                .await;
            let items = r["result"].get("items").unwrap_or(&r["result"]).clone();
            if items
                .as_array()
                .is_some_and(|a| a.iter().any(|i| i["label"] == label))
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        false
    }
}

#[tokio::test]
async fn ready_completes_and_shuts_down() {
    let Some(bin) = texlab() else { return };
    let mut h = Harness::start(bin, |_, _| {}).await;
    assert_eq!(*h.bridge.state().borrow(), LspState::Ready);
    let caps = h.bridge.capabilities().unwrap();
    assert!(
        caps["capabilities"]["completionProvider"].is_object(),
        "{caps}"
    );
    let text = format!("{}\n\\my\n", h.disk("main.tex"));
    let uri = h.open("main.tex", &text);
    let at = json!({"textDocument":{"uri":uri},"position":after(&text, "\n\\my\n")});
    assert!(
        h.completes(at, "myvec").await,
        "user macro from the fixture"
    );
    h.bridge.shutdown().await;
    assert_eq!(*h.bridge.state().borrow(), LspState::Stopped);
}

#[tokio::test]
async fn a_killed_server_restarts_and_gets_the_unsaved_buffers_back() {
    let Some(bin) = texlab() else { return };
    let mut h = Harness::start(bin, |_, _| {}).await;
    h.open("main.tex", &h.disk("main.tex"));
    let text = format!(
        "{}\n\\newcommand{{\\unsavedmacro}}{{x}}\n\\unsa\n",
        h.disk("chapters/intro.tex")
    );
    let uri = h.open("chapters/intro.tex", &text);
    let at = json!({"textDocument":{"uri":uri},"position":after(&text, "\n\\unsa\n")});
    assert!(
        h.completes(at.clone(), "unsavedmacro").await,
        "precondition"
    );

    let generation = h.bridge.generation();
    h.bridge.kill_server().await;
    let mut st = h.bridge.state();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if *st.borrow() == LspState::Ready && h.bridge.generation() > generation {
                return;
            }
            st.changed().await.unwrap();
        }
    })
    .await
    .expect("server did not come back");
    assert!(
        h.completes(at, "unsavedmacro").await,
        "unsaved buffer replayed"
    );
    assert!(
        h.bridge
            .events()
            .iter()
            .any(|e| e.starts_with("replayed 2 open buffer(s)"))
    );
    h.bridge.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn no_build_lint_or_format_tool_runs_under_the_restricted_settings() {
    let Some(bin) = texlab() else { return };
    let mut h = Harness::start(bin, |tmp, cfg| {
        let fake = tmp.join("fakebin");
        std::fs::create_dir_all(&fake).unwrap();
        let log = tmp.join("spawned.log");
        for tool in [
            "kpsewhich",
            "latexmk",
            "chktex",
            "latexindent",
            "pdflatex",
            "xelatex",
            "lualatex",
            "bibtex",
            "biber",
            "perl",
            "initexmf",
            "tectonic",
        ] {
            let p = fake.join(tool);
            std::fs::write(
                &p,
                format!("#!/bin/sh\necho \"{tool} $*\" >> '{}'\n", log.display()),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // As with Trust: tools are reachable, and still must not run.
        cfg.path_env = Some(fake.into_os_string());
    })
    .await;
    h.open("main.tex", &h.disk("main.tex"));
    let text = h.disk("chapters/intro.tex");
    let uri = h.open("chapters/intro.tex", &text);
    h.notify(
        "textDocument/didChange",
        json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":format!("{text}\n\\usepackage{{tikz}}\n")}]}),
    );
    h.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    let _ = h
        .request(
            "textDocument/completion",
            json!({"textDocument":{"uri":uri},"position":{"line":0,"character":2}}),
        )
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let log = std::fs::read_to_string(h.tmp.path().join("spawned.log")).unwrap_or_default();
    // Distribution detection with fixed arguments is allowed (M0-02 finding 2); nothing else.
    for l in log.lines() {
        assert!(
            l == "tectonic --version" || l.starts_with("kpsewhich ") || l.starts_with("initexmf "),
            "unexpected spawn: {l}"
        );
    }
    h.bridge.shutdown().await;
}
