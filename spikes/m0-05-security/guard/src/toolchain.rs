//! Toolchain detection by *running* each tool with fixed arguments (M0-03:
//! a present-but-broken biber must be reported as invalid, not ready).

use serde::Serialize;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ToolState {
    Ready { version: String },
    Missing,
    Invalid { reason: String },
}

/// (tool, version flag)
pub const TOOLS: &[(&str, &str)] = &[("latexmk", "-v"), ("pdflatex", "--version"), ("xelatex", "--version"), ("lualatex", "--version"), ("bibtex", "--version"), ("biber", "--version"), ("synctex", "help"), ("kpsewhich", "--version")];

pub fn probe(dir: &Path, tool: &str, flag: &str, timeout: Duration) -> ToolState {
    let exe = dir.join(tool);
    let Ok(meta) = std::fs::metadata(&exe) else { return ToolState::Missing };
    if !meta.is_file() {
        return ToolState::Invalid { reason: "not a file".into() };
    }
    let path = std::env::join_paths([dir, Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let child = Command::new(&exe).arg(flag).env_clear().env("PATH", path).current_dir(std::env::temp_dir())
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return ToolState::Invalid { reason: format!("cannot run: {e}") },
    };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return ToolState::Invalid { reason: format!("no answer within {timeout:?}") };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return ToolState::Invalid { reason: e.to_string() },
        }
    };
    let mut out = String::new();
    let mut err = String::new();
    let _ = child.stdout.take().unwrap().read_to_string(&mut out);
    let _ = child.stderr.take().unwrap().read_to_string(&mut err);
    let first = |s: &str| s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(120).collect::<String>();
    // `synctex help` exits non-zero by design; accept it when it identifies itself.
    let identified = out.contains("SyncTeX") && tool == "synctex";
    if status.success() || identified {
        ToolState::Ready { version: first(&out) }
    } else {
        let msg = if err.trim().is_empty() { first(&out) } else { first(&err) };
        ToolState::Invalid { reason: format!("exit {:?}: {msg}", status.code()) }
    }
}

pub fn detect(dir: &Path) -> Vec<(&'static str, ToolState)> {
    TOOLS.iter().map(|(t, f)| (*t, probe(dir, t, f, Duration::from_secs(10)))).collect()
}
