//! The TexLab bridge against a scripted fake server (`examples/fake_lsp.rs`):
//! handshake, policy, server requests, filters, crash/restart/replay, failures.
#![allow(clippy::unwrap_used)] // test helpers outside #[test] functions

use infrastructure::lsp::{Bridge, BridgeConfig, LspState};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;

/// Builds `examples/fake_lsp.rs` once and returns the executable cargo reports.
fn fake_server() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let out = std::process::Command::new(cargo)
                .args([
                    "build",
                    "-p",
                    "infrastructure",
                    "--example",
                    "fake_lsp",
                    "--message-format=json",
                ])
                .output()
                .expect("run cargo");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .find(|m| m["target"]["name"] == "fake_lsp" && m["executable"].is_string())
                .and_then(|m| m["executable"].as_str().map(PathBuf::from))
                .expect("cargo reported no fake_lsp executable")
        })
        .clone()
}

struct Harness {
    bridge: Bridge,
    rx: mpsc::UnboundedReceiver<String>,
    tmp: tempfile::TempDir,
    next: i64,
}

impl Harness {
    async fn try_start(
        mode: &str,
        timeout: Duration,
    ) -> (
        Result<Bridge, String>,
        mpsc::UnboundedReceiver<String>,
        tempfile::TempDir,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("main.tex"), "\\documentclass{article}\n").unwrap();
        let mut cfg = BridgeConfig::new(fake_server(), project);
        cfg.args = vec![mode.into(), tmp.path().join("crashed").into()];
        cfg.request_timeout = timeout;
        cfg.backoff = vec![
            Duration::from_millis(50),
            Duration::from_millis(100),
            Duration::from_millis(150),
        ];
        let (tx, rx) = mpsc::unbounded_channel();
        (Bridge::start(cfg, tx).await.map_err(|e| e.0), rx, tmp)
    }

    async fn start(mode: &str) -> Self {
        let (bridge, rx, tmp) = Self::try_start(mode, Duration::from_secs(5)).await;
        Harness {
            bridge: bridge.expect("bridge start"),
            rx,
            tmp,
            next: 0,
        }
    }

    fn project(&self) -> PathBuf {
        self.tmp.path().join("project").canonicalize().unwrap()
    }

    fn uri(&self, rel: &str) -> String {
        Url::from_file_path(self.project().join(rel))
            .unwrap()
            .to_string()
    }

    fn send(&self, v: Value) {
        self.bridge.client_message(&v.to_string());
    }

    fn open(&self, rel: &str, text: &str, version: i64) -> String {
        let uri = self.uri(rel);
        self.send(json!({"jsonrpc":"2.0","method":"textDocument/didOpen",
            "params":{"textDocument":{"uri":uri,"languageId":"latex","version":version,"text":text}}}));
        uri
    }

    fn request_id(&mut self, method: &str, params: Value) -> i64 {
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.next,"method":method,"params":params}));
        self.next
    }

    /// The next client-bound message matching `pick`.
    async fn recv(&mut self, pick: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let msg = tokio::time::timeout_at(deadline, self.rx.recv())
                .await
                .expect("no message")
                .expect("closed");
            let v: Value = serde_json::from_str(&msg).unwrap();
            if pick(&v) {
                return v;
            }
        }
    }

    async fn response(&mut self, id: i64) -> Value {
        self.recv(|v| v.get("id") == Some(&json!(id))).await
    }

    async fn event(&self, needle: &str) -> String {
        for _ in 0..100 {
            if let Some(e) = self
                .bridge
                .events()
                .into_iter()
                .find(|e| e.contains(needle))
            {
                return e;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "no event containing {needle:?}; events: {:#?}",
            self.bridge.events()
        );
    }

    async fn state(&self, want: LspState) {
        let mut st = self.bridge.state();
        tokio::time::timeout(Duration::from_secs(5), st.wait_for(|s| *s == want))
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "state never became {want:?} (now {:?})",
                    *self.bridge.state().borrow()
                )
            })
            .unwrap();
    }
}

#[tokio::test]
async fn handshake_outside_the_project_and_lifecycle_owned_by_the_bridge() {
    let mut h = Harness::start("normal").await;
    assert_eq!(*h.bridge.state().borrow(), LspState::Ready);
    assert_eq!(
        h.bridge.capabilities().unwrap()["capabilities"]["textDocumentSync"],
        2
    );
    // The server runs with a cwd outside the Project Folder (ADR-0011).
    let init = h.event("RECV initialize").await;
    assert!(!init.contains(&h.project().display().to_string()), "{init}");
    // The client's own handshake is answered from the bridge's, never forwarded.
    let id = h.request_id("initialize", json!({}));
    assert_eq!(
        h.response(id).await["result"]["capabilities"]["completionProvider"],
        json!({})
    );
    let id = h.request_id("shutdown", Value::Null);
    assert_eq!(h.response(id).await["result"], Value::Null);
    assert_eq!(
        h.bridge
            .events()
            .iter()
            .filter(|e| e.contains("RECV initialize"))
            .count(),
        1
    );
    assert!(
        !h.bridge
            .events()
            .iter()
            .any(|e| e.contains("RECV shutdown"))
    );

    h.bridge.shutdown().await;
    h.state(LspState::Stopped).await;
    h.event("RECV shutdown").await;
    h.event("RECV exit").await;
}

#[tokio::test]
async fn denies_methods_and_uris_outside_the_policy() {
    let mut h = Harness::start("normal").await;
    let id = h.request_id(
        "workspace/executeCommand",
        json!({"command":"texlab.build"}),
    );
    assert_eq!(h.response(id).await["error"]["code"], -32601);
    let id = h.request_id(
        "textDocument/formatting",
        json!({"textDocument":{"uri":h.uri("main.tex")}}),
    );
    assert_eq!(h.response(id).await["error"]["code"], -32601);
    let outside = Url::from_file_path(h.tmp.path().join("outside.tex"))
        .unwrap()
        .to_string();
    let id = h.request_id(
        "textDocument/completion",
        json!({"textDocument":{"uri":outside},"position":{"line":0,"character":0}}),
    );
    assert_eq!(h.response(id).await["error"]["code"], -32602);
    let escape = format!(
        "{}../outside.tex",
        Url::from_directory_path(h.project()).unwrap()
    );
    let id = h.request_id(
        "textDocument/hover",
        json!({"textDocument":{"uri":escape},"position":{"line":0,"character":0}}),
    );
    assert_eq!(h.response(id).await["error"]["code"], -32602);
    assert!(
        !h.bridge
            .events()
            .iter()
            .any(|e| e.contains("RECV workspace/executeCommand")
                || e.contains("RECV textDocument/formatting"))
    );
}

#[tokio::test]
async fn answers_server_requests_and_filters_results() {
    let mut h = Harness::start("normal").await;
    let text = "\\section{A}\nlast";
    let uri = h.open("main.tex", text, 1);
    // The server copy carries one extra trailing newline (TexLab EOF workaround).
    h.event(&format!("len={}", text.len() + 1)).await;
    // Diagnostics: the external file's are dropped, ranges are clamped to the client document.
    let diag = h
        .recv(|v| v["method"] == "textDocument/publishDiagnostics")
        .await;
    assert_eq!(diag["params"]["uri"], json!(uri));
    assert_eq!(
        diag["params"]["diagnostics"][0]["range"]["start"],
        json!({"line":1,"character":4})
    );
    h.event("filtered diagnostics for external file:///etc/outside.tex")
        .await;
    // Server → client requests are answered here, never forwarded.
    h.event("RECV response {").await; // configuration: the restricted settings
    h.event(r#"RECV response {"applied":false"#).await;
    h.event("denied server request workspace/executeCommand")
        .await;

    let id = h.request_id(
        "textDocument/completion",
        json!({"textDocument":{"uri":uri},"position":{"line":0,"character":1}}),
    );
    let completion = h.response(id).await;
    assert!(
        completion["result"]["items"][0].get("command").is_none(),
        "commands stripped"
    );
    let id = h.request_id(
        "textDocument/definition",
        json!({"textDocument":{"uri":uri},"position":{"line":0,"character":1}}),
    );
    let def = h.response(id).await;
    let locs = def["result"].as_array().unwrap();
    assert_eq!(locs.len(), 1, "external location dropped: {def}");
    assert_eq!(
        locs[0]["uri"],
        json!(uri),
        "LocationLink normalized to Location"
    );
}

#[tokio::test]
async fn a_crash_restarts_with_backoff_and_replays_unsaved_buffers() {
    let mut h = Harness::start("crash-once").await;
    let pending = h.request_id(
        "textDocument/hover",
        json!({"textDocument":{"uri":h.uri("main.tex")},"position":{"line":0,"character":0}}),
    );
    h.open("main.tex", "unsaved text", 7);
    // The in-flight request is answered (discarded), not left hanging.
    assert_eq!(h.response(pending).await["error"]["code"], -32801);
    h.state(LspState::Ready).await;
    for _ in 0..100 {
        if h.bridge.generation() >= 2 && *h.bridge.state().borrow() == LspState::Ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(h.bridge.generation(), 2);
    h.event("replayed 1 open buffer(s) into generation 2").await;
    // The new server got the buffer as edited (version and text), not the file on disk.
    let replay = h.event("stderr[2]: RECV textDocument/didOpen").await;
    assert!(
        replay.contains(" v7 ") && replay.contains(&format!("len={}", "unsaved text".len() + 1)),
        "{replay}"
    );
}

#[tokio::test]
async fn a_protocol_error_kills_and_restarts_the_server() {
    let h = Harness::start("garbage").await;
    h.event("framing error").await;
    h.event("restarted (attempt 1)").await;
}

#[tokio::test]
async fn a_server_that_keeps_dying_ends_failed() {
    let h = Harness::start("die").await;
    h.state(LspState::Failed).await;
    h.event("giving up").await;
    // A manual restart gets a fresh budget (and here fails again the same way).
    assert!(
        h.bridge.restart().await.is_ok(),
        "the handshake itself succeeds"
    );
    h.state(LspState::Failed).await;
}

#[tokio::test]
async fn an_unanswered_initialize_times_out_and_fails() {
    let (bridge, _rx, _tmp) = Harness::try_start("hang", Duration::from_millis(300)).await;
    let e = bridge.err().expect("start must fail");
    assert!(e.contains("initialize") && e.contains("timed out"), "{e}");
}

#[tokio::test]
async fn a_missing_binary_fails_cleanly() {
    let (tx, _rx) = mpsc::unbounded_channel();
    let tmp = tempfile::tempdir().unwrap();
    let cfg = BridgeConfig::new(Path::new("/nonexistent/texlab").into(), tmp.path().into());
    let e = Bridge::start(cfg, tx).await.err().expect("start must fail");
    assert!(e.0.contains("spawn"), "{e}");
}
