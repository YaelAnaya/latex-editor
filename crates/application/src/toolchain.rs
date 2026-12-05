//! Toolchain detection: run each tool with fixed arguments, an empty environment
//! (PATH = the TeX bin dir + system dirs) and a timeout.

use crate::error::AppErrorKind;
use crate::ports::{Cancel, ProcessRunner, ProcessSpec};
use domain::toolchain::{TOOLS, ToolState, interpret};
use std::path::Path;
use std::time::Duration;

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn probe(
    runner: &dyn ProcessRunner,
    dir: &Path,
    tool: &str,
    flag: &str,
    timeout: Duration,
) -> ToolState {
    let exe = dir.join(tool);
    let Ok(meta) = std::fs::metadata(&exe) else {
        return ToolState::Missing;
    };
    if !meta.is_file() {
        return ToolState::Invalid {
            reason: "not a file".into(),
        };
    }
    let path =
        std::env::join_paths([dir, Path::new("/usr/bin"), Path::new("/bin")]).unwrap_or_default();
    let spec = ProcessSpec {
        program: exe,
        args: vec![flag.into()],
        env: vec![("PATH".into(), path)],
        cwd: std::env::temp_dir(),
        timeout,
        max_output_bytes: 64 * 1024,
    };
    match runner.run(spec, Cancel::default()).await {
        Ok(o) if o.timed_out => ToolState::Invalid {
            reason: format!("no answer within {}s", timeout.as_secs()),
        },
        Ok(o) => interpret(tool, o.success(), &o.stdout, &o.stderr),
        Err(AppErrorKind::Io { message, .. }) => ToolState::Invalid {
            reason: format!("cannot run: {message}"),
        },
        Err(e) => ToolState::Invalid {
            reason: e.to_string(),
        },
    }
}

pub async fn detect(runner: &dyn ProcessRunner, dir: &Path) -> Vec<(&'static str, ToolState)> {
    let mut out = Vec::with_capacity(TOOLS.len());
    for (tool, flag) in TOOLS {
        out.push((*tool, probe(runner, dir, tool, flag, PROBE_TIMEOUT).await));
    }
    out
}

/// Default TeX bin directories per platform, first existing wins.
pub fn default_texbin_candidates() -> Vec<std::path::PathBuf> {
    if cfg!(target_os = "macos") {
        vec!["/Library/TeX/texbin".into()]
    } else if cfg!(target_os = "linux") {
        vec!["/usr/bin".into(), "/usr/local/bin".into()]
    } else {
        vec![]
    }
}

/// A user-chosen TeX bin directory must be absolute and an existing directory.
pub fn validate_texbin(path: &str) -> Result<std::path::PathBuf, AppErrorKind> {
    let p = Path::new(path);
    if path.len() > 4096 || !p.is_absolute() {
        return Err(AppErrorKind::InvalidArgument {
            field: "path",
            reason: "must be an absolute path".into(),
        });
    }
    if !p.is_dir() {
        return Err(AppErrorKind::NotFound { what: "directory" });
    }
    Ok(p.to_path_buf())
}
