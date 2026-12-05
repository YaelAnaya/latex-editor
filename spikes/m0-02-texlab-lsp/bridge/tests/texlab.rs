//! Integration tests against the real pinned TexLab binary
//! (fetch it first with `scripts/fetch-texlab.sh`). Lines starting with
//! `PROBE` are evidence for FINDINGS.md.

use lsp_bridge::{Bridge, BridgeConfig, LspState};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;

fn texlab_bin() -> PathBuf {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
    let os = if cfg!(target_os = "macos") { "macos" } else if cfg!(windows) { "windows" } else { "linux" };
    let exe = if cfg!(windows) { "texlab.exe" } else { "texlab" };
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../bin/{arch}-{os}/{exe}"));
    assert!(p.exists(), "missing {}; run scripts/fetch-texlab.sh", p.display());
    p
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to)
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

/// (line, UTF-16 character) of `needle` in `text`, plus `delta` characters.
fn pos_of(text: &str, needle: &str, delta: usize) -> Value {
    let idx = text.find(needle).unwrap_or_else(|| panic!("{needle:?} not found"));
    let before = &text[..idx];
    let line = before.matches('\n').count();
    let col = before.rsplit('\n').next().unwrap().encode_utf16().count() + delta;
    json!({ "line": line, "character": col })
}

struct Harness {
    bridge: Bridge,
    rx: mpsc::UnboundedReceiver<String>,
    next: i64,
    tmp: tempfile::TempDir,
    pub notifications: Vec<Value>,
}

impl Harness {
    async fn start(customize: impl FnOnce(&Path, &mut BridgeConfig)) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/multi-file"), &project);
        let mut cfg = BridgeConfig::new(texlab_bin(), project);
        cfg.backoff = vec![Duration::from_millis(200), Duration::from_millis(400), Duration::from_millis(800)];
        customize(tmp.path(), &mut cfg);
        let (tx, rx) = mpsc::unbounded_channel();
        let bridge = Bridge::start(cfg, tx).await.expect("bridge start");
        Harness { bridge, rx, next: 1000, tmp, notifications: Vec::new() }
    }

    fn project(&self) -> PathBuf {
        self.tmp.path().join("project").canonicalize().unwrap()
    }

    fn uri(&self, rel: &str) -> String {
        Url::from_file_path(self.project().join(rel)).unwrap().to_string()
    }

    fn notify(&self, method: &str, params: Value) {
        self.bridge.client_message(&json!({"jsonrpc":"2.0","method":method,"params":params}).to_string());
    }

    fn open(&self, rel: &str, text: &str) -> String {
        let uri = self.uri(rel);
        let lang = if rel.ends_with(".bib") { "bibtex" } else { "latex" };
        self.notify("textDocument/didOpen", json!({"textDocument":{"uri":uri,"languageId":lang,"version":1,"text":text}}));
        uri
    }

    fn disk(&self, rel: &str) -> String {
        std::fs::read_to_string(self.project().join(rel)).unwrap()
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.bridge.client_message(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let msg = tokio::time::timeout_at(deadline, self.rx.recv()).await.expect("response timeout").expect("channel closed");
            let v: Value = serde_json::from_str(&msg).unwrap();
            if v.get("id") == Some(&json!(id)) {
                return v;
            }
            self.notifications.push(v);
        }
    }

    /// Retries while TexLab is still indexing the workspace.
    async fn request_until(&mut self, method: &str, params: Value, ok: impl Fn(&Value) -> bool) -> Value {
        let mut last = Value::Null;
        for _ in 0..25 {
            last = self.request(method, params.clone()).await;
            if ok(&last) {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        last
    }

    async fn wait_ready_after(&self, generation: u64) {
        let mut st = self.bridge.state();
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if *st.borrow() == LspState::Ready && self.bridge.generation() > generation {
                    return;
                }
                st.changed().await.unwrap();
            }
        })
        .await
        .expect("server did not come back");
    }
}

fn labels(resp: &Value) -> Vec<String> {
    let r = &resp["result"];
    let items = r.get("items").unwrap_or(r);
    items.as_array().map(|a| a.iter().filter_map(|i| i["label"].as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn has(resp: &Value, label: &str) -> bool {
    labels(resp).iter().any(|l| l == label)
}

#[tokio::test]
async fn completion_offers_user_macro_citation_and_label() {
    let mut h = Harness::start(|_, _| {}).await;
    h.open("main.tex", &h.disk("main.tex"));
    let text = format!("{}\n\\my\n\\cite{{}}\n\\ref{{}}\n", h.disk("chapters/intro.tex"));
    let uri = h.open("chapters/intro.tex", &text);
    let at = |needle: &str, d: usize| json!({"textDocument":{"uri":uri},"position":pos_of(&text, needle, d)});

    let r = h.request_until("textDocument/completion", at("\\my\n", 3), |r| has(r, "myvec")).await;
    assert!(has(&r, "myvec"), "user macro missing: {:?}", labels(&r));
    let r = h.request_until("textDocument/completion", at("\\cite{}\n", 6), |r| has(r, "knuth1984")).await;
    assert!(has(&r, "knuth1984") && has(&r, "lamport1994"), "citation keys missing: {:?}", labels(&r));
    let r = h.request_until("textDocument/completion", at("\\ref{}\n", 5), |r| has(r, "sec:method")).await;
    assert!(has(&r, "sec:method") && has(&r, "eq:energy"), "labels missing: {:?}", labels(&r));
    println!("PROBE completion ok: macro, citation keys, labels across files");
    h.bridge.shutdown().await;
}

#[tokio::test]
async fn hover_definition_references_and_symbols() {
    let mut h = Harness::start(|_, _| {}).await;
    h.open("main.tex", &h.disk("main.tex"));
    let intro = h.disk("chapters/intro.tex");
    let intro_uri = h.open("chapters/intro.tex", &intro);
    let method_uri = h.open("chapters/method.tex", &h.disk("chapters/method.tex"));

    let hover = h
        .request_until("textDocument/hover", json!({"textDocument":{"uri":intro_uri},"position":pos_of(&intro, "knuth1984", 2)}), |r| !r["result"].is_null())
        .await;
    assert!(!hover["result"].is_null(), "no hover for citation: {hover}");

    let def = h
        .request_until("textDocument/definition", json!({"textDocument":{"uri":intro_uri},"position":pos_of(&intro, "sec:method", 2)}), |r| r["result"].as_array().is_some_and(|a| !a.is_empty()))
        .await;
    let target = &def["result"][0];
    let target_uri = target.get("targetUri").or(target.get("uri")).and_then(Value::as_str).unwrap_or_default();
    assert_eq!(target_uri, method_uri, "definition should land in method.tex: {def}");

    let refs = h
        .request_until(
            "textDocument/references",
            json!({"textDocument":{"uri":intro_uri},"position":pos_of(&intro, "sec:intro", 2),"context":{"includeDeclaration":true}}),
            |r| r["result"].as_array().is_some_and(|a| a.iter().any(|l| l["uri"] == method_uri)),
        )
        .await;
    assert!(refs["result"].as_array().unwrap().iter().any(|l| l["uri"] == method_uri), "references missing method.tex: {refs}");

    let syms = h.request("textDocument/documentSymbol", json!({"textDocument":{"uri":intro_uri}})).await;
    let s = syms["result"].to_string();
    assert!(s.contains("Introduction") && s.contains("Motivation"), "symbols: {s}");
    println!("PROBE hover/definition/references/documentSymbol ok");
    h.bridge.shutdown().await;
}

#[tokio::test]
async fn policy_denies_dangerous_methods_and_external_uris() {
    let mut h = Harness::start(|_, _| {}).await;
    let intro_uri = h.open("chapters/intro.tex", &h.disk("chapters/intro.tex"));
    for (method, params) in [
        ("workspace/executeCommand", json!({"command":"texlab.cleanAuxiliary","arguments":[]})),
        ("textDocument/build", json!({"textDocument":{"uri":intro_uri}})),
        ("textDocument/forwardSearch", json!({"textDocument":{"uri":intro_uri},"position":{"line":0,"character":0}})),
        ("textDocument/formatting", json!({"textDocument":{"uri":intro_uri},"options":{"tabSize":2,"insertSpaces":true}})),
    ] {
        let r = h.request(method, params).await;
        assert_eq!(r["error"]["code"], -32601, "{method} should be denied: {r}");
    }
    std::fs::create_dir_all(h.tmp.path().join("outside")).unwrap();
    let outside = Url::from_file_path(h.tmp.path().canonicalize().unwrap().join("outside/x.tex")).unwrap().to_string();
    h.notify("textDocument/didOpen", json!({"textDocument":{"uri":outside,"languageId":"latex","version":1,"text":"\\section{x}"}}));
    let r = h.request("textDocument/hover", json!({"textDocument":{"uri":outside},"position":{"line":0,"character":2}})).await;
    assert_eq!(r["error"]["code"], -32602, "external URI should be denied: {r}");
    let ev = h.bridge.events();
    assert!(ev.iter().any(|e| e.contains("denied client textDocument/didOpen")), "didOpen outside not denied: {ev:?}");
    println!("PROBE policy ok: executeCommand/build/forwardSearch/formatting denied; external didOpen/hover denied");
    h.bridge.shutdown().await;
}

#[tokio::test]
async fn restart_replays_unsaved_buffers() {
    let mut h = Harness::start(|_, _| {}).await;
    h.open("main.tex", &h.disk("main.tex"));
    let text = format!("{}\n\\newcommand{{\\unsavedmacro}}{{x}}\n\\unsa\n", h.disk("chapters/intro.tex"));
    let uri = h.open("chapters/intro.tex", &text);
    let params = json!({"textDocument":{"uri":uri},"position":pos_of(&text, "\\unsa\n", 5)});
    let before = h.request_until("textDocument/completion", params.clone(), |r| has(r, "unsavedmacro")).await;
    assert!(has(&before, "unsavedmacro"), "precondition: {:?}", labels(&before));

    let generation = h.bridge.generation();
    h.bridge.kill_server().await;
    h.wait_ready_after(generation).await;
    let after = h.request_until("textDocument/completion", params, |r| has(r, "unsavedmacro")).await;
    assert!(has(&after, "unsavedmacro"), "buffer not replayed: {:?}", labels(&after));
    let ev = h.bridge.events();
    assert!(ev.iter().any(|e| e.starts_with("replayed 2 open buffer(s)")), "{ev:?}");
    println!("PROBE restart ok: generation {} -> {}, unsaved buffer replayed", generation, h.bridge.generation());
    h.bridge.shutdown().await;
}

#[tokio::test]
async fn texlab_spawns_no_external_tools() {
    let mut h = Harness::start(|tmp, cfg| {
        let bin = tmp.join("fakebin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = tmp.join("spawned.log");
        for tool in ["kpsewhich", "latexmk", "chktex", "latexindent", "pdflatex", "xelatex", "lualatex", "bibtex", "biber", "perl", "initexmf", "tectonic"] {
            let p = bin.join(tool);
            std::fs::write(&p, format!("#!/bin/sh\necho \"{tool} $*\" >> '{}'\n", log.display())).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        cfg.path_env = Some(bin.into_os_string());
    })
    .await;
    h.open("main.tex", &h.disk("main.tex"));
    let text = h.disk("chapters/intro.tex");
    let uri = h.open("chapters/intro.tex", &text);
    h.notify("textDocument/didChange", json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":format!("{text}\n\\usepackage{{tikz}}\n")}]}));
    h.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    let _ = h.request("textDocument/completion", json!({"textDocument":{"uri":uri},"position":{"line":0,"character":2}})).await;
    let _ = h.request("textDocument/documentSymbol", json!({"textDocument":{"uri":uri}})).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let log = std::fs::read_to_string(h.tmp.path().join("spawned.log")).unwrap_or_default();
    println!("PROBE spawned tools under restricted settings: {:?}", log.lines().collect::<Vec<_>>());
    // Distribution detection (`tectonic --version`, `kpsewhich ...`) is recorded, not
    // forbidden: it uses fixed arguments and never sees project content. Build,
    // lint and format tools must never run.
    for tool in ["latexmk", "chktex", "latexindent", "pdflatex", "xelatex", "lualatex", "bibtex", "biber", "perl"] {
        assert!(!log.lines().any(|l| l.starts_with(tool)), "{tool} was executed: {log}");
    }
    for l in log.lines() {
        assert!(l == "tectonic --version" || l.starts_with("kpsewhich ") || l.starts_with("initexmf "), "unexpected spawn: {l}");
    }
    h.bridge.shutdown().await;
}

#[tokio::test]
async fn external_include_probe() {
    let mut h = Harness::start(|tmp, _| {
        let outside = tmp.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.tex"), "\\newcommand{\\outsidesecretmacro}{x}\n\\section{Outside}\\label{sec:outside-secret}\n").unwrap();
        std::fs::write(outside.join("relsecret.tex"), "\\section{Rel}\\label{sec:relative-secret}\n").unwrap();
        let main = tmp.join("project/main.tex");
        let abs = outside.canonicalize().unwrap().join("secret");
        let src = std::fs::read_to_string(&main).unwrap().replace(
            "\\end{document}",
            &format!("\\input{{{}}}\n\\input{{../outside/relsecret}}\n\\end{{document}}", abs.display()),
        );
        std::fs::write(main, src).unwrap();
    })
    .await;
    let main = h.disk("main.tex");
    let main_uri = h.open("main.tex", &main);
    let text = format!("{}\n\\ref{{}}\n\\outsides\n", h.disk("chapters/intro.tex"));
    let uri = h.open("chapters/intro.tex", &text);

    let refs = h.request_until("textDocument/completion", json!({"textDocument":{"uri":uri},"position":pos_of(&text, "\\ref{}\n", 5)}), |r| has(r, "sec:method")).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let refs = if has(&refs, "sec:outside-secret") { refs } else {
        h.request("textDocument/completion", json!({"textDocument":{"uri":uri},"position":pos_of(&text, "\\ref{}\n", 5)})).await
    };
    let mac = h.request("textDocument/completion", json!({"textDocument":{"uri":uri},"position":pos_of(&text, "\\outsides\n", 9)})).await;
    let def = h.request("textDocument/definition", json!({"textDocument":{"uri":main_uri},"position":pos_of(&main, "outside/secret", 3)})).await;
    let def_rel = h.request("textDocument/definition", json!({"textDocument":{"uri":main_uri},"position":pos_of(&main, "relsecret", 2)})).await;

    println!("PROBE external absolute label visible in completion: {}", has(&refs, "sec:outside-secret"));
    println!("PROBE external relative label visible in completion: {}", has(&refs, "sec:relative-secret"));
    println!("PROBE external macro visible in completion: {}", has(&mac, "outsidesecretmacro"));
    println!("PROBE definition results after bridge filter: abs={} rel={}", def["result"], def_rel["result"]);
    let filtered: Vec<_> = h.bridge.events().into_iter().filter(|e| e.contains("filtered")).collect();
    println!("PROBE bridge filter events: {filtered:?}");
    for d in [&def, &def_rel] {
        let s = d["result"].to_string();
        assert!(!s.contains("/outside/"), "external location leaked to client: {s}");
    }
    h.bridge.shutdown().await;
}

#[tokio::test]
async fn completion_with_only_a_chapter_open() {
    // @codemirror/lsp-client's default workspace only opens the active editor's
    // file. Does TexLab discover main.tex (macros, \bibliography) on its own?
    let mut h = Harness::start(|_, _| {}).await;
    let text = format!("{}\n\\my\n\\cite{{}}\n", h.disk("chapters/intro.tex"));
    let uri = h.open("chapters/intro.tex", &text);
    let mac = h.request_until("textDocument/completion", json!({"textDocument":{"uri":uri},"position":pos_of(&text, "\\my\n", 3)}), |r| has(r, "myvec")).await;
    let cite = h.request_until("textDocument/completion", json!({"textDocument":{"uri":uri},"position":pos_of(&text, "\\cite{}\n", 6)}), |r| has(r, "knuth1984")).await;
    println!("PROBE only-chapter-open: macro from main.tex={} citation from refs.bib={}", has(&mac, "myvec"), has(&cite, "knuth1984"));
    h.bridge.shutdown().await;
}

#[tokio::test]
async fn bridge_fixes_eof_completion_and_normalizes_links() {
    let mut h = Harness::start(|_, _| {}).await;
    let text = format!("{}\n\\my", h.disk("chapters/intro.tex"));
    let uri = h.open("chapters/intro.tex", &text);
    let line = text.lines().count() - 1;
    let r = h.request_until("textDocument/completion", json!({"textDocument":{"uri":uri},"position":{"line":line,"character":3}}), |r| has(r, "myvec")).await;
    assert!(has(&r, "myvec"), "EOF workaround failed: {:?}", labels(&r));
    let def = h.request_until("textDocument/definition", json!({"textDocument":{"uri":uri},"position":pos_of(&text, "sec:method", 2)}), |r| r["result"].as_array().is_some_and(|a| !a.is_empty())).await;
    let loc = &def["result"][0];
    assert!(loc.get("uri").is_some() && loc.get("range").is_some() && loc.get("targetUri").is_none(), "not normalized: {def}");
    println!("PROBE eof completion fixed by bridge; LocationLink normalized to Location");
    h.bridge.shutdown().await;
}

#[tokio::test]
async fn diagnostics_stay_inside_the_client_document() {
    let mut h = Harness::start(|_, _| {}).await;
    // An unclosed brace makes TexLab report an error at the end of *its* copy,
    // i.e. on the extra line the EOF workaround adds.
    let text = format!("{}\n\\ref{{sec:does-not-exist}}\n\\cite{{", h.disk("chapters/intro.tex"));
    let uri = h.open("chapters/intro.tex", &text);
    let last = text.split('\n').count() as u64 - 1;
    // TexLab publishes diagnostics after an edit (debounced), not on didOpen.
    h.notify("textDocument/didChange", json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":text}]}));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let diags = loop {
        let _ = h.request("textDocument/documentSymbol", json!({"textDocument":{"uri":uri}})).await;
        if let Some(n) = h.notifications.iter().rev().find(|n| n["method"] == "textDocument/publishDiagnostics" && n["params"]["uri"] == uri && n["params"]["diagnostics"].as_array().is_some_and(|a| !a.is_empty())) {
            break n["params"]["diagnostics"].clone();
        }
        if tokio::time::Instant::now() >= deadline {
            let seen: Vec<String> = h.notifications.iter().map(|n| format!("{} {} {}", n["method"], n["params"]["uri"], n["params"]["diagnostics"])).collect();
            panic!("no diagnostics published; saw {seen:?}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    for d in diags.as_array().unwrap() {
        for k in ["start", "end"] {
            assert!(d["range"][k]["line"].as_u64().unwrap() <= last, "diagnostic beyond client EOF: {d}");
        }
    }
    assert!(h.bridge.events().iter().any(|e| e.contains("clamped")), "expected the EOF diagnostic to be clamped");
    println!("PROBE diagnostics clamped to client document: {} diagnostic(s), events={:?}", diags.as_array().unwrap().len(), h.bridge.events().iter().filter(|e| e.contains("clamped")).collect::<Vec<_>>());
    h.bridge.shutdown().await;
}
