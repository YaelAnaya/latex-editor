//! A scripted language server for the bridge tests (`cargo test` builds it).
//! Usage: fake_lsp <mode> [state-file]. Everything it receives is echoed to
//! stderr as `RECV <method> <detail>`, which the bridge keeps in its events.
//!
//! Modes:
//! - `normal`: answers initialize/shutdown, completion, definition; publishes
//!   diagnostics on didOpen; asks the client for configuration and an edit.
//! - `hang`: never answers initialize.
//! - `crash-once`: exits on the first didOpen if `state-file` doesn't exist
//!   (creating it), so the restarted server behaves normally.
//! - `garbage`: sends a broken frame after initialize.
//! - `die`: exits right after initialize, every time.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};

fn read(r: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; len?];
    r.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn send(v: &Value) {
    let body = v.to_string();
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{body}", body.len());
    let _ = out.flush();
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "normal".into());
    let state = args.next();
    if mode == "crash-once" {
        // The restarted server must not crash again on the replayed buffer.
        eprintln!(
            "START crash-armed={}",
            state
                .as_ref()
                .is_some_and(|s| !std::path::Path::new(s).exists())
        );
    }
    let mut r = BufReader::new(std::io::stdin().lock());
    let mut next_id = 9000;
    while let Some(msg) = read(&mut r) {
        let method = msg["method"].as_str().unwrap_or("").to_owned();
        let id = msg.get("id").cloned();
        if method.is_empty() {
            // A response to one of our requests.
            eprintln!("RECV response {}", msg["result"]);
            continue;
        }
        let detail = match method.as_str() {
            "textDocument/didOpen" => format!(
                "{} v{} len={}",
                msg["params"]["textDocument"]["uri"].as_str().unwrap_or(""),
                msg["params"]["textDocument"]["version"],
                msg["params"]["textDocument"]["text"]
                    .as_str()
                    .map_or(0, str::len)
            ),
            "initialize" => format!(
                "cwd={}",
                std::env::current_dir()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default()
            ),
            _ => String::new(),
        };
        eprintln!("RECV {method} {detail}");
        match (method.as_str(), id) {
            ("initialize", Some(id)) => {
                if mode == "hang" {
                    continue;
                }
                send(&json!({"jsonrpc":"2.0","id":id,"result":{"capabilities":{
                    "textDocumentSync": 2, "completionProvider": {}, "definitionProvider": true}}}));
                if mode == "garbage" {
                    let mut out = std::io::stdout().lock();
                    let _ = out.write_all(b"Content-Length: nope\r\n\r\n{}");
                    let _ = out.flush();
                }
                if mode == "die" {
                    std::process::exit(3);
                }
            }
            ("shutdown", Some(id)) => send(&json!({"jsonrpc":"2.0","id":id,"result":null})),
            ("exit", _) => std::process::exit(0),
            ("textDocument/didOpen", _) => {
                if mode == "crash-once"
                    && let Some(s) = &state
                    && !std::path::Path::new(s).exists()
                {
                    let _ = std::fs::write(s, "crashed");
                    std::process::exit(1);
                }
                let uri = msg["params"]["textDocument"]["uri"].clone();
                let far =
                    json!({"start":{"line":500,"character":0},"end":{"line":501,"character":3}});
                send(
                    &json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics",
                    "params":{"uri":uri,"diagnostics":[{"range":far,"message":"past the end"}]}}),
                );
                send(
                    &json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics",
                    "params":{"uri":"file:///etc/outside.tex","diagnostics":[{"range":far,"message":"external"}]}}),
                );
                next_id += 1;
                send(
                    &json!({"jsonrpc":"2.0","id":next_id,"method":"workspace/configuration",
                    "params":{"items":[{"section":"texlab.build"}]}}),
                );
                next_id += 1;
                send(
                    &json!({"jsonrpc":"2.0","id":next_id,"method":"workspace/applyEdit",
                    "params":{"edit":{"changes":{}}}}),
                );
                next_id += 1;
                send(
                    &json!({"jsonrpc":"2.0","id":next_id,"method":"workspace/executeCommand",
                    "params":{"command":"rm"}}),
                );
            }
            ("textDocument/completion", Some(id)) => {
                send(&json!({"jsonrpc":"2.0","id":id,"result":{
                "isIncomplete": false,
                "items":[{"label":"\\section","command":{"title":"x","command":"texlab.cleanAuxiliary"}}]}}))
            }
            ("textDocument/definition", Some(id)) => {
                let uri = msg["params"]["textDocument"]["uri"].clone();
                let range =
                    json!({"start":{"line":0,"character":0},"end":{"line":0,"character":1}});
                send(&json!({"jsonrpc":"2.0","id":id,"result":[
                    {"targetUri":uri,"targetRange":range,"targetSelectionRange":range},
                    {"uri":"file:///etc/passwd","range":range}]}));
            }
            ("textDocument/hover", Some(_)) => {} // never answered: the client's request stays pending
            (_, Some(id)) => send(&json!({"jsonrpc":"2.0","id":id,"result":null})),
            _ => {}
        }
    }
}
