//! The bridge between the untrusted UI client and a TexLab child process
//! (TRD §4, ADR-0011; promoted from the M0-02 spike). It owns the server
//! lifecycle (handshake, restart with backoff, buffer replay), remaps request
//! ids, answers server→client requests itself and enforces the restricted policy.

use super::docs::Docs;
use super::framing;
use super::policy::Policy;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, watch};

/// Messages queued for the server before the client is told it is busy.
const SERVER_QUEUE: usize = 1024;
/// Audit trail entries kept in memory.
const EVENTS_KEPT: usize = 2000;
/// Unexpected exits counted against the restart budget (`backoff.len()` per window).
const CRASH_WINDOW: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspError(pub String);

impl std::fmt::Display for LspError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LspError {}

type Result<T> = std::result::Result<T, LspError>;

fn err(m: impl Into<String>) -> LspError {
    LspError(m.into())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct BridgeConfig {
    pub texlab: PathBuf,
    /// Extra arguments (tests run a fake server through this; TexLab takes none).
    pub args: Vec<OsString>,
    pub root: PathBuf,
    /// PATH handed to TexLab. `None` gives it an empty PATH: no tool reachable
    /// (a Project without Trust, ADR-0011).
    pub path_env: Option<OsString>,
    pub request_timeout: Duration,
    /// Delays before each restart attempt; its length is the attempt limit.
    pub backoff: Vec<Duration>,
}

impl BridgeConfig {
    pub fn new(texlab: PathBuf, root: PathBuf) -> Self {
        Self {
            texlab,
            args: Vec::new(),
            root,
            path_env: None,
            request_timeout: Duration::from_secs(10),
            backoff: vec![
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(4),
            ],
        }
    }
}

/// TRD §4 states. `Degraded`: the server died and is being restarted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LspState {
    Stopped,
    Starting,
    Ready,
    Degraded,
    Failed,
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
    tx: mpsc::Sender<Vec<u8>>,
    pending: Mutex<HashMap<i64, Pending>>,
    child: tokio::sync::Mutex<Child>,
}

impl Conn {
    fn send(&self, v: &Value) -> Result<()> {
        let body = serde_json::to_vec(v).map_err(|e| err(e.to_string()))?;
        self.tx.try_send(body).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => err("language server is busy"),
            mpsc::error::TrySendError::Closed(_) => err("server connection closed"),
        })
    }
}

struct Inner {
    cfg: BridgeConfig,
    policy: Policy,
    state: watch::Sender<LspState>,
    conn: Mutex<Option<Arc<Conn>>>,
    docs: Mutex<Docs>,
    next_id: AtomicI64,
    generation: AtomicU64,
    to_client: mpsc::UnboundedSender<String>,
    init_result: Mutex<Option<Value>>,
    shutting_down: AtomicBool,
    events: Mutex<Vec<String>>,
    /// When the server exited unexpectedly, within CRASH_WINDOW.
    crashes: Mutex<Vec<std::time::Instant>>,
}

#[derive(Clone)]
pub struct Bridge(Arc<Inner>);

impl Bridge {
    /// Spawns TexLab and completes the handshake. Messages for the UI client
    /// (responses and forwarded notifications, as JSON text) go to `to_client`.
    pub async fn start(
        cfg: BridgeConfig,
        to_client: mpsc::UnboundedSender<String>,
    ) -> Result<Self> {
        let policy = Policy::new(&cfg.root).map_err(|e| err(format!("Project Folder: {e}")))?;
        let (state, _) = watch::channel(LspState::Starting);
        let bridge = Bridge(Arc::new(Inner {
            cfg,
            policy,
            state,
            conn: Mutex::new(None),
            docs: Mutex::new(Docs::default()),
            next_id: AtomicI64::new(1),
            generation: AtomicU64::new(0),
            to_client,
            init_result: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            events: Mutex::new(Vec::new()),
            crashes: Mutex::new(Vec::new()),
        }));
        if let Err(e) = bridge.connect().await {
            bridge.0.shutting_down.store(true, Ordering::SeqCst);
            bridge.kill_server().await;
            bridge.0.state.send_replace(LspState::Failed);
            return Err(e);
        }
        Ok(bridge)
    }

    pub fn state(&self) -> watch::Receiver<LspState> {
        self.0.state.subscribe()
    }

    pub fn policy(&self) -> &Policy {
        &self.0.policy
    }

    /// The server's `initialize` result (capabilities), once connected.
    pub fn capabilities(&self) -> Option<Value> {
        lock(&self.0.init_result).clone()
    }

    /// Bridge-side audit trail: denials, filtered results, server stderr, restarts.
    pub fn events(&self) -> Vec<String> {
        lock(&self.0.events).clone()
    }

    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::SeqCst)
    }

    fn event(&self, e: impl Into<String>) {
        let mut ev = lock(&self.0.events);
        ev.push(e.into());
        if ev.len() > EVENTS_KEPT {
            ev.drain(..EVENTS_KEPT / 4);
        }
    }

    fn current(&self) -> Option<Arc<Conn>> {
        lock(&self.0.conn).clone()
    }

    fn to_client(&self, v: Value) {
        let _ = self.0.to_client.send(v.to_string());
    }

    fn reply_error(&self, id: Value, code: i64, message: impl Into<String>) {
        self.to_client(
            json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.into()}}),
        );
    }

    async fn connect(&self) -> Result<()> {
        let inner = &self.0;
        let generation = inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        inner.state.send_replace(LspState::Starting);

        let mut cmd = Command::new(&inner.cfg.texlab);
        // Never run inside the Project Folder: Windows searches the working
        // directory for executables (ADR-0011). The workspace comes from rootUri.
        cmd.args(&inner.cfg.args)
            .current_dir(std::env::temp_dir())
            .env_clear()
            .env("PATH", inner.cfg.path_env.clone().unwrap_or_default())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| err(format!("spawn {}: {e}", inner.cfg.texlab.display())))?;
        let (Some(mut stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(err("server pipes unavailable"));
        };

        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(SERVER_QUEUE);
        let conn = Arc::new(Conn {
            generation,
            tx,
            pending: Mutex::new(HashMap::new()),
            child: tokio::sync::Mutex::new(child),
        });
        *lock(&inner.conn) = Some(conn.clone());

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
            // A protocol error leaves the server unusable: make sure it is gone.
            let _ = reader_conn.child.lock().await.start_kill();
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
                    "clientInfo": { "name": "latex-editor" },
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
            .map_err(|e| err(format!("initialize: {e}")))?;
        let result = init
            .get("result")
            .cloned()
            .ok_or_else(|| err(format!("initialize failed: {init}")))?;
        *lock(&inner.init_result) = Some(result);
        conn.send(&json!({"jsonrpc":"2.0","method":"initialized","params":{}}))?;
        conn.send(
            &json!({"jsonrpc":"2.0","method":"workspace/didChangeConfiguration",
            "params":{"settings":{"texlab": texlab_settings()}}}),
        )?;
        let replay = lock(&inner.docs).replay_messages();
        if !replay.is_empty() {
            self.event(format!(
                "replayed {} open buffer(s) into generation {generation}",
                replay.len()
            ));
        }
        for m in replay {
            conn.send(&m)?;
        }
        inner.state.send_replace(LspState::Ready);
        Ok(())
    }

    async fn request_internal(
        &self,
        conn: &Arc<Conn>,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let id = self.0.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        lock(&conn.pending).insert(id, Pending::Internal(tx));
        conn.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        match tokio::time::timeout(self.0.cfg.request_timeout, rx).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => Err(err(format!("{method}: connection lost"))),
            Err(_) => {
                lock(&conn.pending).remove(&id);
                let _ = conn
                    .send(&json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":id}}));
                Err(err(format!("{method}: timed out")))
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
                let entry = id.as_i64().and_then(|n| lock(&conn.pending).remove(&n));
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
                let reply =
                    self.answer_server_request(&method, v.get("params").unwrap_or(&Value::Null));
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

    fn answer_server_request(
        &self,
        method: &str,
        params: &Value,
    ) -> std::result::Result<Value, (i64, String)> {
        match method {
            "workspace/configuration" => {
                let items = params
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let settings = texlab_settings();
                Ok(Value::Array(
                    items
                        .iter()
                        .map(|it| match it.get("section").and_then(Value::as_str) {
                            Some("texlab") => settings.clone(),
                            Some(s) if s.starts_with("texlab.") => s["texlab.".len()..]
                                .split('.')
                                .fold(settings.clone(), |acc, k| {
                                    acc.get(k).cloned().unwrap_or(Value::Null)
                                }),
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
                Ok(
                    json!({ "applied": false, "failureReason": "edits from the server are not allowed" }),
                )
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
        let Some((last_line, last_len)) = lock(&self.0.docs).open.get(uri).map(|d| {
            let last = d.text.split('\n').count().saturating_sub(1);
            let len = d
                .text
                .rsplit('\n')
                .next()
                .unwrap_or("")
                .trim_end_matches('\r')
                .encode_utf16()
                .count();
            (last as u64, len as u64)
        }) else {
            return;
        };
        let mut clamped = 0;
        for d in diags.as_array_mut().into_iter().flatten() {
            for key in ["start", "end"] {
                if let Some(p) = d.pointer_mut(&format!("/range/{key}"))
                    && p["line"].as_u64().unwrap_or(0) > last_line
                {
                    *p = json!({ "line": last_line, "character": last_len });
                    clamped += 1;
                }
            }
        }
        if clamped > 0 {
            self.event(format!(
                "clamped {clamped} diagnostic position(s) to the end of {uri}"
            ));
        }
    }

    /// Drops locations outside the Project Folder and commands in completion items.
    fn filter_result(&self, method: &str, result: &mut Value) {
        let inside = |loc: &Value| {
            let uri = loc
                .get("uri")
                .or_else(|| loc.get("targetUri"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            self.0.policy.is_inside(uri)
        };
        match method {
            "textDocument/definition"
            | "textDocument/references"
            | "textDocument/documentSymbol" => {
                // Clients such as @codemirror/lsp-client only read Location
                // (uri/range); normalize LocationLink (TRD §4).
                let normalize = |item: &mut Value| {
                    if let (Some(uri), Some(range)) = (
                        item.get("targetUri").cloned(),
                        item.get("targetSelectionRange").cloned(),
                    ) {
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
                    arr.retain(|item| {
                        item.get("location").map_or_else(|| inside(item), inside)
                            || (item.get("uri").is_none()
                                && item.get("targetUri").is_none()
                                && item.get("location").is_none())
                    });
                    if arr.len() != before {
                        self.event(format!(
                            "filtered {} external location(s) from {method}",
                            before - arr.len()
                        ));
                    }
                } else if result.is_object() && !inside(result) {
                    self.event(format!("filtered external location from {method}"));
                    *result = Value::Null;
                }
            }
            "textDocument/completion" | "completionItem/resolve" => {
                let mut stripped = 0;
                let mut strip = |item: &mut Value| {
                    if item
                        .as_object_mut()
                        .and_then(|o| o.remove("command"))
                        .is_some()
                    {
                        stripped += 1;
                    }
                };
                match result {
                    Value::Array(a) => a.iter_mut().for_each(&mut strip),
                    Value::Object(o) if o.contains_key("items") => {
                        if let Some(items) = o.get_mut("items").and_then(Value::as_array_mut) {
                            items.iter_mut().for_each(&mut strip);
                        }
                    }
                    Value::Object(_) => strip(result),
                    _ => {}
                }
                if stripped > 0 {
                    self.event(format!("stripped {stripped} completion command(s)"));
                }
            }
            _ => {}
        }
    }

    /// Entry point for the UI client (`@codemirror/lsp-client` through IPC, M3-02).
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
                let result = self
                    .capabilities()
                    .unwrap_or_else(|| json!({"capabilities":{}}));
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
        if let Some(uri) = v
            .pointer("/params/textDocument/uri")
            .and_then(Value::as_str)
            && let Err(denied) = self.0.policy.check_uri(uri)
        {
            self.event(format!("denied client {method}: {denied}"));
            if let Some(id) = id {
                self.reply_error(id, -32602, denied.to_string());
            }
            return;
        }
        {
            let params = v.get("params").cloned().unwrap_or(Value::Null);
            let mut docs = lock(&self.0.docs);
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
        } else if method == "textDocument/didChange"
            && let Some(Value::Array(changes)) = v.pointer_mut("/params/contentChanges")
        {
            for c in changes.iter_mut().filter(|c| c.get("range").is_none()) {
                if let Some(Value::String(s)) = c.get_mut("text") {
                    s.push('\n');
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
            let server_id = lock(&conn.pending).iter().find_map(|(sid, p)| match p {
                Pending::Client { client_id, .. } if *client_id == target => Some(*sid),
                _ => None,
            });
            match server_id {
                Some(sid) => v["params"]["id"] = json!(sid),
                None => return,
            }
        }
        let mut server_id = None;
        if let Some(client_id) = id.clone() {
            let sid = self.0.next_id.fetch_add(1, Ordering::SeqCst);
            lock(&conn.pending).insert(
                sid,
                Pending::Client {
                    client_id,
                    method: method.clone(),
                },
            );
            v["id"] = json!(sid);
            server_id = Some(sid);
        }
        if let Err(e) = conn.send(&v) {
            self.event(format!("dropped {method}: {e}"));
            if let (Some(sid), Some(id)) = (server_id, id) {
                lock(&conn.pending).remove(&sid);
                self.reply_error(id, -32803, e.to_string());
            }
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
            *lock(&inner.conn) = None;
            let stale: Vec<Value> = lock(&conn.pending)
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
                inner.state.send_replace(LspState::Stopped);
                return;
            }
            me.event(format!(
                "server generation {generation} exited unexpectedly"
            ));
            // A server that keeps dying right after starting doesn't restart forever.
            let recent = {
                let mut c = lock(&inner.crashes);
                c.retain(|t| t.elapsed() < CRASH_WINDOW);
                c.push(std::time::Instant::now());
                c.len()
            };
            if recent > inner.cfg.backoff.len() {
                me.event(format!("{recent} exits within {CRASH_WINDOW:?}: giving up"));
                inner.state.send_replace(LspState::Failed);
                return;
            }
            for (attempt, delay) in inner.cfg.backoff.iter().enumerate().skip(recent - 1) {
                inner.state.send_replace(LspState::Degraded);
                tokio::time::sleep(*delay).await;
                if inner.shutting_down.load(Ordering::SeqCst) {
                    inner.state.send_replace(LspState::Stopped);
                    return;
                }
                match me.connect().await {
                    Ok(()) => {
                        me.event(format!(
                            "restarted (attempt {}) as generation {}",
                            attempt + 1,
                            me.generation()
                        ));
                        return;
                    }
                    Err(e) => {
                        if let Some(c) = me.current() {
                            let _ = c.child.lock().await.start_kill();
                        }
                        *lock(&inner.conn) = None;
                        me.event(format!("restart attempt {} failed: {e}", attempt + 1));
                    }
                }
            }
            inner.state.send_replace(LspState::Failed);
        })
    }

    /// Manual restart ("Restart language server", or after `Failed`): a fresh
    /// server with the open buffers replayed and a clean restart budget.
    pub async fn restart(&self) -> Result<()> {
        self.0.shutting_down.store(false, Ordering::SeqCst);
        lock(&self.0.crashes).clear();
        // Detach the old connection first so its exit doesn't trigger an automatic restart.
        let old = lock(&self.0.conn).take();
        if let Some(conn) = old {
            let _ = conn.child.lock().await.start_kill();
        }
        match self.connect().await {
            Ok(()) => Ok(()),
            Err(e) => {
                let failed = lock(&self.0.conn).take();
                if let Some(c) = failed {
                    let _ = c.child.lock().await.start_kill();
                }
                self.0.state.send_replace(LspState::Failed);
                Err(e)
            }
        }
    }

    /// Simulates a crash (tests).
    pub async fn kill_server(&self) {
        if let Some(conn) = self.current() {
            let _ = conn.child.lock().await.start_kill();
        }
    }

    /// `shutdown` + `exit`, then kill if the server doesn't leave in time.
    pub async fn shutdown(&self) {
        self.0.shutting_down.store(true, Ordering::SeqCst);
        let Some(conn) = self.current() else {
            self.0.state.send_replace(LspState::Stopped);
            return;
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            self.request_internal(&conn, "shutdown", Value::Null),
        )
        .await;
        let _ = conn.send(&json!({"jsonrpc":"2.0","method":"exit"}));
        let mut child = conn.child.lock().await;
        if tokio::time::timeout(Duration::from_secs(2), child.wait())
            .await
            .is_err()
        {
            let _ = child.start_kill();
        }
        self.0.state.send_replace(LspState::Stopped);
    }
}
