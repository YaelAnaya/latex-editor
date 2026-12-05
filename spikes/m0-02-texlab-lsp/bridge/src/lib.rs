//! M0-02 spike: a bridge between an untrusted UI client and a TexLab child
//! process. The bridge owns the server lifecycle (initialize, restart with
//! backoff, buffer replay), remaps request ids, answers server→client requests
//! itself, and enforces the restricted policy of ADR-0011.

pub mod docs;
pub mod framing;
pub mod policy;

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::OsString;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, watch, Mutex};

use docs::Docs;
use policy::Policy;

pub struct BridgeConfig {
    pub texlab: PathBuf,
    pub root: PathBuf,
    /// PATH handed to TexLab. `None` gives it an empty PATH (no tools reachable).
    pub path_env: Option<OsString>,
    pub request_timeout: Duration,
    /// Delays before each restart attempt; its length is the attempt limit.
    pub backoff: Vec<Duration>,
}

impl BridgeConfig {
    pub fn new(texlab: PathBuf, root: PathBuf) -> Self {
        Self {
            texlab,
            root,
            path_env: None,
            request_timeout: Duration::from_secs(10),
            backoff: vec![Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LspState {
    Starting,
    Ready,
    Restarting,
    Failed,
    Stopped,
}

/// TexLab settings for restricted mode: nothing that spawns a tool runs.
pub fn texlab_settings() -> Value {
    json!({
        "build": { "onSave": false, "forwardSearchAfter": false, "executable": "", "args": [] },
        "forwardSearch": { "executable": null, "args": [] },
        "chktex": { "onOpenAndSave": false, "onEdit": false },
        "latexFormatter": "none",
        "bibtexFormatter": "none",
        "experimental": { "followPackageLinks": false }
    })
}

enum Pending {
    Internal(oneshot::Sender<Value>),
    Client { client_id: Value, method: String },
}

struct Conn {
    generation: u64,
    tx: mpsc::UnboundedSender<Vec<u8>>,
    pending: StdMutex<HashMap<i64, Pending>>,
    child: Mutex<Child>,
}

impl Conn {
    fn send(&self, v: &Value) -> Result<()> {
        self.tx.send(serde_json::to_vec(v)?).map_err(|_| anyhow!("server connection closed"))
    }
}

struct Inner {
    cfg: BridgeConfig,
    policy: Policy,
    state: watch::Sender<LspState>,
    conn: StdMutex<Option<Arc<Conn>>>,
    docs: StdMutex<Docs>,
    next_id: AtomicI64,
    generation: AtomicU64,
    to_client: mpsc::UnboundedSender<String>,
    init_result: StdMutex<Option<Value>>,
    shutting_down: AtomicBool,
    events: StdMutex<Vec<String>>,
}

#[derive(Clone)]
pub struct Bridge(Arc<Inner>);

impl Bridge {
    /// Spawns TexLab and completes the handshake. Messages for the UI client
    /// (responses and forwarded notifications, as JSON text) go to `to_client`.
    pub async fn start(cfg: BridgeConfig, to_client: mpsc::UnboundedSender<String>) -> Result<Self> {
        let policy = Policy::new(&cfg.root).context("Project Folder")?;
        let (state, _) = watch::channel(LspState::Starting);
        let bridge = Bridge(Arc::new(Inner {
            cfg,
            policy,
            state,
            conn: StdMutex::new(None),
            docs: StdMutex::new(Docs::default()),
            next_id: AtomicI64::new(1),
            generation: AtomicU64::new(0),
            to_client,
            init_result: StdMutex::new(None),
            shutting_down: AtomicBool::new(false),
            events: StdMutex::new(Vec::new()),
        }));
        bridge.connect().await?;
        Ok(bridge)
    }

    pub fn state(&self) -> watch::Receiver<LspState> {
        self.0.state.subscribe()
    }

    pub fn policy(&self) -> &Policy {
        &self.0.policy
    }

    /// Bridge-side audit trail: denials, filtered results, server stderr, restarts.
    pub fn events(&self) -> Vec<String> {
        self.0.events.lock().unwrap().clone()
    }

    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::SeqCst)
    }

    fn event(&self, e: impl Into<String>) {
        let mut ev = self.0.events.lock().unwrap();
        ev.push(e.into());
        if ev.len() > 2000 {
            ev.drain(..500);
        }
    }

    fn current(&self) -> Option<Arc<Conn>> {
        self.0.conn.lock().unwrap().clone()
    }

    fn to_client(&self, v: Value) {
        let _ = self.0.to_client.send(v.to_string());
    }

    fn reply_error(&self, id: Value, code: i64, message: impl Into<String>) {
        self.to_client(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.into()}}));
    }

    async fn connect(&self) -> Result<()> {
        let inner = &self.0;
        let generation = inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = inner.state.send(LspState::Starting);

        let mut cmd = Command::new(&inner.cfg.texlab);
        // Never run inside the Project Folder: Windows searches the working
        // directory for executables (ADR-0011). The workspace comes from rootUri.
        cmd.current_dir(std::env::temp_dir())
            .env_clear()
            .env("PATH", inner.cfg.path_env.clone().unwrap_or_default())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().with_context(|| format!("spawn {}", inner.cfg.texlab.display()))?;
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let conn = Arc::new(Conn { generation, tx, pending: StdMutex::new(HashMap::new()), child: Mutex::new(child) });
        *inner.conn.lock().unwrap() = Some(conn.clone());

        tokio::spawn(async move {
            while let Some(body) = rx.recv().await {
                if framing::write_message(&mut stdin, &body).await.is_err() {
                    break;
                }
            }
        });
        let me = self.clone();
        let reader_conn = conn.clone();
        tokio::spawn(async move {
            let mut r = BufReader::new(stdout);
            loop {
                match framing::read_message(&mut r).await {
                    Ok(Some(body)) => me.on_server_message(&reader_conn, &body),
                    Ok(None) => break,
                    Err(e) => {
                        me.event(format!("framing error: {e}"));
                        break;
                    }
                }
            }
            tokio::spawn(me.on_disconnect(generation));
        });
        let me = self.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                me.event(format!("stderr[{generation}]: {line}"));
            }
        });

        let root_uri = inner.policy.root_uri().to_string();
        let init = self
            .request_internal(
                &conn,
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "clientInfo": { "name": "latex-editor-m0-02-spike" },
                    "rootUri": root_uri,
                    "workspaceFolders": [{ "uri": root_uri, "name": "project" }],
                    "initializationOptions": texlab_settings(),
                    "capabilities": {
                        "general": { "positionEncodings": ["utf-16"] },
                        "workspace": { "configuration": true, "workspaceFolders": true,
                                       "didChangeConfiguration": { "dynamicRegistration": false } },
                        "textDocument": {
                            "synchronization": { "didSave": true, "dynamicRegistration": false },
                            "completion": { "completionItem": { "snippetSupport": true,
                                "documentationFormat": ["markdown", "plaintext"] } },
                            "hover": { "contentFormat": ["markdown", "plaintext"] },
                            "definition": { "linkSupport": true },
                            "references": {},
                            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                            "publishDiagnostics": { "versionSupport": true }
                        }
                    }
                }),
            )
            .await
            .context("initialize")?;
        let result = init.get("result").cloned().ok_or_else(|| anyhow!("initialize failed: {init}"))?;
        *inner.init_result.lock().unwrap() = Some(result);
        conn.send(&json!({"jsonrpc":"2.0","method":"initialized","params":{}}))?;
        conn.send(&json!({"jsonrpc":"2.0","method":"workspace/didChangeConfiguration",
            "params":{"settings":{"texlab": texlab_settings()}}}))?;
        let replay = inner.docs.lock().unwrap().replay_messages();
        if !replay.is_empty() {
            self.event(format!("replayed {} open buffer(s) into generation {generation}", replay.len()));
        }
        for m in replay {
            conn.send(&m)?;
        }
        let _ = inner.state.send(LspState::Ready);
        Ok(())
    }

    async fn request_internal(&self, conn: &Arc<Conn>, method: &str, params: Value) -> Result<Value> {
        let id = self.0.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        conn.pending.lock().unwrap().insert(id, Pending::Internal(tx));
        conn.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        match tokio::time::timeout(self.0.cfg.request_timeout, rx).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => Err(anyhow!("{method}: connection lost")),
            Err(_) => {
                conn.pending.lock().unwrap().remove(&id);
                let _ = conn.send(&json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":id}}));
                Err(anyhow!("{method}: timed out"))
            }
        }
    }

    fn on_server_message(&self, conn: &Arc<Conn>, body: &[u8]) {
        let Ok(mut v) = serde_json::from_slice::<Value>(body) else {
            self.event("server sent invalid JSON");
            return;
        };
        let method = v.get("method").and_then(Value::as_str).map(str::to_owned);
        match (method, v.get("id").cloned()) {
            (None, Some(id)) => {
                let entry = id.as_i64().and_then(|n| conn.pending.lock().unwrap().remove(&n));
                match entry {
                    Some(Pending::Internal(tx)) => {
                        let _ = tx.send(v);
                    }
                    Some(Pending::Client { client_id, method }) => {
                        if let Some(result) = v.get_mut("result") {
                            self.filter_result(&method, result);
                        }
                        v["id"] = client_id;
                        self.to_client(v);
                    }
                    None => self.event(format!("response for unknown id {id}")),
                }
            }
            (Some(method), Some(id)) => {
                let reply = self.answer_server_request(&method, v.get("params").unwrap_or(&Value::Null));
                let mut msg = json!({"jsonrpc":"2.0","id":id});
                match reply {
                    Ok(result) => msg["result"] = result,
                    Err((code, message)) => msg["error"] = json!({"code":code,"message":message}),
                }
                let _ = conn.send(&msg);
            }
            (Some(method), None) => self.forward_notification(&method, v),
            (None, None) => self.event("server sent a message with neither id nor method"),
        }
    }

    fn answer_server_request(&self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        match method {
            "workspace/configuration" => {
                let items = params.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                let settings = texlab_settings();
                Ok(Value::Array(
                    items
                        .iter()
                        .map(|it| match it.get("section").and_then(Value::as_str) {
                            Some("texlab") => settings.clone(),
                            Some(s) if s.starts_with("texlab.") => {
                                s["texlab.".len()..].split('.').fold(settings.clone(), |acc, k| acc.get(k).cloned().unwrap_or(Value::Null))
                            }
                            _ => Value::Null,
                        })
                        .collect(),
                ))
            }
            "workspace/workspaceFolders" => {
                Ok(json!([{ "uri": self.0.policy.root_uri().to_string(), "name": "project" }]))
            }
            "window/workDoneProgress/create" | "window/showMessageRequest" => Ok(Value::Null),
            "workspace/applyEdit" => {
                self.event("denied server request workspace/applyEdit");
                Ok(json!({ "applied": false, "failureReason": "edits from the server are not allowed" }))
            }
            other => {
                self.event(format!("denied server request {other}"));
                Err((-32601, format!("{other} is not supported by this client")))
            }
        }
    }

    fn forward_notification(&self, method: &str, v: Value) {
        match method {
            "textDocument/publishDiagnostics" => {
                let uri = v["params"]["uri"].as_str().unwrap_or_default().to_owned();
                if self.0.policy.is_inside(&uri) {
                    let mut v = v;
                    self.clamp_diagnostics(&uri, &mut v["params"]["diagnostics"]);
                    self.to_client(v);
                } else {
                    self.event(format!("filtered diagnostics for external {uri}"));
                }
            }
            "window/showMessage" => self.to_client(v),
            "window/logMessage" => self.event(format!("server log: {}", v["params"]["message"])),
            _ => {}
        }
    }

    /// Clamps diagnostic ranges to the client's document. The server copy has
    /// one extra trailing newline (EOF workaround) and clients such as
    /// @codemirror/lsp-client throw on out-of-range positions.
    fn clamp_diagnostics(&self, uri: &str, diags: &mut Value) {
        let Some((last_line, last_len)) = self.0.docs.lock().unwrap().open.get(uri).map(|d| {
            let last = d.text.split('\n').count().saturating_sub(1);
            let len = d.text.rsplit('\n').next().unwrap_or("").trim_end_matches('\r').encode_utf16().count();
            (last as u64, len as u64)
        }) else {
            return;
        };
        let mut clamped = 0;
        for d in diags.as_array_mut().into_iter().flatten() {
            for key in ["start", "end"] {
                if let Some(p) = d.pointer_mut(&format!("/range/{key}")) {
                    if p["line"].as_u64().unwrap_or(0) > last_line {
                        *p = json!({ "line": last_line, "character": last_len });
                        clamped += 1;
                    }
                }
            }
        }
        if clamped > 0 {
            self.event(format!("clamped {clamped} diagnostic position(s) to the end of {uri}"));
        }
    }

    /// Drops locations outside the Project Folder and commands in completion items.
    fn filter_result(&self, method: &str, result: &mut Value) {
        let inside = |loc: &Value| {
            let uri = loc.get("uri").or_else(|| loc.get("targetUri")).and_then(Value::as_str).unwrap_or_default();
            self.0.policy.is_inside(uri)
        };
        match method {
            "textDocument/definition" | "textDocument/references" | "textDocument/documentSymbol" => {
                // Clients such as @codemirror/lsp-client only read Location
                // (uri/range); normalize LocationLink (TRD §4).
                let normalize = |item: &mut Value| {
                    if let (Some(uri), Some(range)) = (item.get("targetUri").cloned(), item.get("targetSelectionRange").cloned()) {
                        *item = json!({ "uri": uri, "range": range });
                    }
                };
                match result {
                    Value::Array(a) => a.iter_mut().for_each(normalize),
                    Value::Object(_) => normalize(result),
                    _ => {}
                }
                if let Some(arr) = result.as_array_mut() {
                    let before = arr.len();
                    arr.retain(|item| item.get("location").map_or_else(|| inside(item), inside) || (item.get("uri").is_none() && item.get("targetUri").is_none() && item.get("location").is_none()));
                    if arr.len() != before {
                        self.event(format!("filtered {} external location(s) from {method}", before - arr.len()));
                    }
                } else if result.is_object() && !inside(result) {
                    self.event(format!("filtered external location from {method}"));
                    *result = Value::Null;
                }
            }
            "textDocument/completion" | "completionItem/resolve" => {
                let items = match result {
                    Value::Array(a) => Some(a),
                    Value::Object(o) => o.get_mut("items").and_then(Value::as_array_mut),
                    _ => None,
                };
                let mut stripped = 0;
                let strip = |item: &mut Value, n: &mut usize| {
                    if item.as_object_mut().and_then(|o| o.remove("command")).is_some() {
                        *n += 1;
                    }
                };
                if let Some(items) = items {
                    for item in items.iter_mut() {
                        strip(item, &mut stripped);
                    }
                } else if result.is_object() {
                    strip(result, &mut stripped);
                }
                if stripped > 0 {
                    self.event(format!("stripped {stripped} completion command(s)"));
                }
            }
            _ => {}
        }
    }

    /// Entry point for the UI client (e.g. `@codemirror/lsp-client` through IPC).
    pub fn client_message(&self, raw: &str) {
        let Ok(mut v) = serde_json::from_str::<Value>(raw) else {
            self.event("client sent invalid JSON");
            return;
        };
        let id = v.get("id").cloned();
        let Some(method) = v.get("method").and_then(Value::as_str).map(str::to_owned) else {
            return; // responses from the client: the bridge never forwards server requests
        };
        match method.as_str() {
            "initialize" => {
                let result = self.0.init_result.lock().unwrap().clone().unwrap_or(json!({"capabilities":{}}));
                if let Some(id) = id {
                    self.to_client(json!({"jsonrpc":"2.0","id":id,"result":result}));
                }
                return;
            }
            "initialized" | "exit" => return,
            "shutdown" => {
                if let Some(id) = id {
                    self.to_client(json!({"jsonrpc":"2.0","id":id,"result":null}));
                }
                return;
            }
            _ => {}
        }
        if let Err(denied) = self.0.policy.check_method(&method) {
            self.event(format!("denied client {denied}"));
            if let Some(id) = id {
                self.reply_error(id, -32601, denied.to_string());
            }
            return;
        }
        if let Some(uri) = v.pointer("/params/textDocument/uri").and_then(Value::as_str) {
            if let Err(denied) = self.0.policy.check_uri(uri) {
                self.event(format!("denied client {method}: {denied}"));
                if let Some(id) = id {
                    self.reply_error(id, -32602, denied.to_string());
                }
                return;
            }
        }
        {
            let params = v.get("params").cloned().unwrap_or(Value::Null);
            let mut docs = self.0.docs.lock().unwrap();
            match method.as_str() {
                "textDocument/didOpen" => drop(docs.did_open(&params)),
                "textDocument/didChange" => drop(docs.did_change(&params)),
                "textDocument/didClose" => drop(docs.did_close(&params)),
                _ => {}
            }
        }
        // TexLab 5.26 returns no command completions when the cursor sits at the
        // very end of a document without a trailing newline. The server copy of
        // every document therefore carries one extra "\n"; client positions stay
        // valid because they never exceed the client's end of document.
        if method == "textDocument/didOpen" {
            if let Some(Value::String(s)) = v.pointer_mut("/params/textDocument/text") {
                s.push('\n');
            }
        } else if method == "textDocument/didChange" {
            if let Some(Value::Array(changes)) = v.pointer_mut("/params/contentChanges") {
                for c in changes.iter_mut().filter(|c| c.get("range").is_none()) {
                    if let Some(Value::String(s)) = c.get_mut("text") {
                        s.push('\n');
                    }
                }
            }
        }
        let Some(conn) = self.current() else {
            if let Some(id) = id {
                self.reply_error(id, -32801, "language server is restarting");
            }
            return;
        };
        if method == "$/cancelRequest" {
            let target = v.pointer("/params/id").cloned().unwrap_or(Value::Null);
            let server_id = conn.pending.lock().unwrap().iter().find_map(|(sid, p)| match p {
                Pending::Client { client_id, .. } if *client_id == target => Some(*sid),
                _ => None,
            });
            match server_id {
                Some(sid) => v["params"]["id"] = json!(sid),
                None => return,
            }
        }
        if let Some(client_id) = id {
            let server_id = self.0.next_id.fetch_add(1, Ordering::SeqCst);
            conn.pending.lock().unwrap().insert(server_id, Pending::Client { client_id, method: method.clone() });
            v["id"] = json!(server_id);
        }
        if conn.send(&v).is_err() {
            self.event(format!("dropped {method}: connection closed"));
        }
    }

    fn on_disconnect(&self, generation: u64) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let me = self.clone();
        Box::pin(async move {
            let inner = &me.0;
            let Some(conn) = me.current() else { return };
            if conn.generation != generation {
                return;
            }
            *inner.conn.lock().unwrap() = None;
            let stale: Vec<Value> = conn
                .pending
                .lock()
                .unwrap()
                .drain()
                .filter_map(|(_, p)| match p {
                    Pending::Client { client_id, .. } => Some(client_id),
                    Pending::Internal(_) => None,
                })
                .collect();
            for id in stale {
                me.reply_error(id, -32801, "language server restarted; request discarded");
            }
            if inner.shutting_down.load(Ordering::SeqCst) {
                let _ = inner.state.send(LspState::Stopped);
                return;
            }
            me.event(format!("server generation {generation} exited unexpectedly"));
            for (attempt, delay) in inner.cfg.backoff.iter().enumerate() {
                let _ = inner.state.send(LspState::Restarting);
                tokio::time::sleep(*delay).await;
                match me.connect().await {
                    Ok(()) => {
                        me.event(format!("restarted (attempt {}) as generation {}", attempt + 1, me.generation()));
                        return;
                    }
                    Err(e) => me.event(format!("restart attempt {} failed: {e:#}", attempt + 1)),
                }
            }
            let _ = inner.state.send(LspState::Failed);
        })
    }

    /// Simulates a crash (test hook).
    pub async fn kill_server(&self) {
        if let Some(conn) = self.current() {
            let _ = conn.child.lock().await.start_kill();
        }
    }

    pub async fn shutdown(&self) {
        self.0.shutting_down.store(true, Ordering::SeqCst);
        let Some(conn) = self.current() else { return };
        let _ = tokio::time::timeout(Duration::from_secs(2), self.request_internal(&conn, "shutdown", Value::Null)).await;
        let _ = conn.send(&json!({"jsonrpc":"2.0","method":"exit"}));
        let mut child = conn.child.lock().await;
        if tokio::time::timeout(Duration::from_secs(2), child.wait()).await.is_err() {
            let _ = child.start_kill();
        }
        let _ = self.0.state.send(LspState::Stopped);
    }
}
