//! `% !TEX root = ...` and `% !TEX program = ...` magic comments.
//! Values are read, never executed; `program` only selects from the allowlist.

use serde::Serialize;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Pdflatex,
    Xelatex,
    Lualatex,
}

impl Engine {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pdflatex" => Some(Self::Pdflatex),
            "xelatex" => Some(Self::Xelatex),
            "lualatex" => Some(Self::Lualatex),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pdflatex => "pdflatex",
            Self::Xelatex => "xelatex",
            Self::Lualatex => "lualatex",
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Magic {
    pub root: Option<String>,
    pub program: Option<Engine>,
    /// A `program` value outside the allowlist (reported, ignored).
    pub rejected_program: Option<String>,
}

/// Scans the leading comment block (first 20 lines) like TeXShop/TeXstudio do.
pub fn parse(text: &str) -> Magic {
    let mut m = Magic::default();
    for line in text.lines().take(20) {
        let t = line.trim_start();
        if !t.starts_with('%') {
            if t.is_empty() {
                continue;
            }
            break;
        }
        let body = t.trim_start_matches('%').trim_start();
        let Some(rest) = body.get(..4).filter(|p| p.eq_ignore_ascii_case("!tex")).map(|_| &body[4..]) else {
            continue;
        };
        let Some((key, value)) = rest.split_once('=') else { continue };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "root" if m.root.is_none() => m.root = Some(value.to_owned()),
            "program" | "ts-program" if m.program.is_none() && m.rejected_program.is_none() => match Engine::parse(value) {
                Some(e) => m.program = Some(e),
                None => m.rejected_program = Some(value.to_owned()),
            },
            _ => {}
        }
    }
    m
}

/// Resolves the Main Document to build when the user builds from `active_rel`.
/// The magic `root` wins; it must stay inside the Project Folder.
pub fn resolve_main(project: &Path, active_rel: &str, active_text: &str, default_main: &str) -> Result<String, String> {
    let Some(root) = parse(active_text).root else {
        return Ok(default_main.to_owned());
    };
    let base = Path::new(active_rel).parent().unwrap_or(Path::new(""));
    let mut joined = PathBuf::new();
    for c in base.join(&root).components() {
        match c {
            Component::Normal(p) => joined.push(p),
            Component::CurDir => {}
            Component::ParentDir => {
                if !joined.pop() {
                    return Err(format!("% !TEX root escapes the Project Folder: {root}"));
                }
            }
            Component::RootDir | Component::Prefix(_) => return Err(format!("% !TEX root must be relative: {root}")),
        }
    }
    if joined.extension().is_none() {
        joined.set_extension("tex");
    }
    if !project.join(&joined).is_file() {
        return Err(format!("% !TEX root points to a missing file: {}", joined.display()));
    }
    Ok(joined.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_root_and_program() {
        let m = parse("% !TEX root = ../main.tex\n%!TeX program=XeLaTeX\n\\section{x}\n% !TEX root = other.tex\n");
        assert_eq!(m.root.as_deref(), Some("../main.tex"));
        assert_eq!(m.program, Some(Engine::Xelatex));
        let m = parse("% !TEX TS-program = sh -c 'rm -rf ~'\n");
        assert_eq!(m.program, None);
        assert_eq!(m.rejected_program.as_deref(), Some("sh -c 'rm -rf ~'"));
        assert_eq!(parse("\\documentclass{article}\n% !TEX root = x.tex").root, None, "only the leading comment block counts");
    }

    #[test]
    fn resolves_main_document() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("slides")).unwrap();
        std::fs::write(tmp.path().join("slides.tex"), "").unwrap();
        std::fs::write(tmp.path().join("thesis.tex"), "").unwrap();
        let p = tmp.path();
        assert_eq!(resolve_main(p, "slides/intro.tex", "% !TEX root = ../slides\n", "thesis.tex").unwrap(), "slides.tex");
        assert_eq!(resolve_main(p, "ch1.tex", "no magic", "thesis.tex").unwrap(), "thesis.tex");
        assert!(resolve_main(p, "ch1.tex", "% !TEX root = ../../etc/x.tex", "thesis.tex").is_err());
        assert!(resolve_main(p, "ch1.tex", "% !TEX root = /etc/x.tex", "thesis.tex").is_err());
        assert!(resolve_main(p, "ch1.tex", "% !TEX root = missing.tex", "thesis.tex").is_err());
    }
}
