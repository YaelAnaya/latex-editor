//! `% !TEX root = …` and `% !TEX program = …` magic comments (TRD §3). Values are
//! read, never executed; `program` only selects from the engine allowlist.

use crate::paths::{PathError, resolve_relative};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// A `program` value outside the allowlist: reported, ignored.
    pub rejected_program: Option<String>,
}

/// Scans the leading comment block (first 20 lines), like other LaTeX editors.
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
        let Some(rest) = body
            .get(..4)
            .filter(|p| p.eq_ignore_ascii_case("!tex"))
            .map(|_| &body[4..])
        else {
            continue;
        };
        let Some((key, value)) = rest.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "root" if m.root.is_none() => m.root = Some(value.to_owned()),
            "program" | "ts-program" if m.program.is_none() && m.rejected_program.is_none() => {
                match Engine::parse(value) {
                    Some(e) => m.program = Some(e),
                    None => m.rejected_program = Some(value.to_owned()),
                }
            }
            _ => {}
        }
    }
    m
}

/// The Main Document named by `% !TEX root` in `active_rel`, resolved against the
/// active file's directory; `None` when the file has no root comment.
pub fn root_of(active_rel: &str, text: &str) -> Option<Result<String, PathError>> {
    let root = parse(text).root?;
    let root = if root.to_ascii_lowercase().ends_with(".tex") {
        root
    } else {
        format!("{root}.tex")
    };
    Some(resolve_relative(active_rel, &root))
}

/// Files that may carry magic comments: TeX sources (`.tex`, `.ltx`…), not `.bib` or assets.
pub fn is_tex_source(rel: &str) -> bool {
    let ext = rel.rsplit_once('.').map_or("", |(_, e)| e);
    ["tex", "ltx", "sty", "cls", "dtx"]
        .iter()
        .any(|t| t.eq_ignore_ascii_case(ext))
}

/// Main Document candidates: files with `\documentclass` before `\begin{document}`, outside comments.
pub fn is_main_candidate(text: &str) -> bool {
    for line in text.lines().take(400) {
        let code = line.split('%').next().unwrap_or("");
        if code.contains("\\documentclass") {
            return true;
        }
        if code.contains("\\begin{document}") {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_leading_comment_block_only() {
        let m = parse(
            "% !TEX root = ../main.tex\n%!TeX program = XeLaTeX\n\\section{x}\n% !TEX root = other.tex",
        );
        assert_eq!(
            (m.root.as_deref(), m.program),
            (Some("../main.tex"), Some(Engine::Xelatex))
        );
        let m = parse("% !TEX program = sh -c 'rm -rf ~'\n");
        assert_eq!(
            (m.program, m.rejected_program.as_deref()),
            (None, Some("sh -c 'rm -rf ~'"))
        );
        assert_eq!(
            parse("\\documentclass{article}\n% !TEX root = x.tex").root,
            None,
            "after code: ignored"
        );
    }

    #[test]
    fn resolves_root_and_detects_candidates() {
        assert_eq!(
            root_of("chapters/intro.tex", "% !TEX root = ../main\n"),
            Some(Ok("main.tex".into()))
        );
        assert_eq!(
            root_of("intro.tex", "% !TEX root = ../../etc/passwd\n"),
            Some(Err(PathError::ParentDir))
        );
        assert_eq!(root_of("main.tex", "\\documentclass{article}"), None);
        assert!(is_main_candidate(
            "% comment\n\\documentclass[12pt]{article}\n\\begin{document}"
        ));
        assert!(!is_main_candidate("% \\documentclass{x}\n\\section{Intro}"));
        assert!(!is_main_candidate("\\begin{document}\n\\documentclass{x}"));
    }
}
