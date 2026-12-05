//! TeX toolchain states (TRD §5, M0-03/M0-05). A tool is ready only if running
//! it with fixed arguments succeeds; present-but-broken (biber on macOS 27) is invalid.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolState {
    Ready { version: String },
    Missing,
    Invalid { reason: String },
}

/// (tool, fixed version argument). `synctex help` exits non-zero by design.
pub const TOOLS: &[(&str, &str)] = &[
    ("latexmk", "-v"),
    ("pdflatex", "--version"),
    ("xelatex", "--version"),
    ("lualatex", "--version"),
    ("bibtex", "--version"),
    ("biber", "--version"),
    ("synctex", "help"),
    ("kpsewhich", "--version"),
];

/// Interprets a finished probe. `identified` covers tools whose help exits non-zero.
pub fn interpret(tool: &str, exit_ok: bool, stdout: &str, stderr: &str) -> ToolState {
    let first = |s: &str| {
        s.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .chars()
            .take(120)
            .collect::<String>()
    };
    let identified = tool == "synctex" && stdout.contains("SyncTeX");
    if exit_ok || identified {
        ToolState::Ready {
            version: first(stdout),
        }
    } else {
        let msg = if stderr.trim().is_empty() {
            first(stdout)
        } else {
            first(stderr)
        };
        ToolState::Invalid { reason: msg }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interprets_probes() {
        assert_eq!(
            interpret("pdflatex", true, "\npdfTeX 3.14 (TeX Live 2026)\n", ""),
            ToolState::Ready {
                version: "pdfTeX 3.14 (TeX Live 2026)".into()
            }
        );
        assert_eq!(
            interpret("synctex", false, "This is SyncTeX command line utility", ""),
            ToolState::Ready {
                version: "This is SyncTeX command line utility".into()
            }
        );
        assert_eq!(
            interpret(
                "biber",
                false,
                "",
                "biber: extracting arm64 binary with lipo failed"
            ),
            ToolState::Invalid {
                reason: "biber: extracting arm64 binary with lipo failed".into()
            }
        );
    }
}
