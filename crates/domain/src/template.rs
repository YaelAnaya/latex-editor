//! The minimal Project template (TRD §3, APP_FLOW §2.3): `main.tex` with `babel`
//! for the UI language, optional bibliography and `.gitignore`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateLanguage {
    Spanish,
    English,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateOptions {
    pub language: TemplateLanguage,
    pub bibliography: bool,
    pub git: bool,
}

/// (relative path, contents) to write, in order. `title` is escaped for LaTeX.
pub fn files(title: &str, o: TemplateOptions) -> Vec<(&'static str, String)> {
    let babel = match o.language {
        TemplateLanguage::Spanish => "spanish",
        TemplateLanguage::English => "english",
    };
    let (section, body) = match o.language {
        TemplateLanguage::Spanish => ("Introducción", "Escribe aquí."),
        TemplateLanguage::English => ("Introduction", "Write here."),
    };
    let mut main = format!(
        "\\documentclass[11pt]{{article}}\n\\usepackage[T1]{{fontenc}}\n\\usepackage[{babel}]{{babel}}\n\\usepackage{{amsmath}}\n\\usepackage{{hyperref}}\n\n\\title{{{}}}\n\\author{{}}\n\\date{{\\today}}\n\n\\begin{{document}}\n\\maketitle\n\n\\section{{{section}}}\n{body}\n",
        escape(title)
    );
    if o.bibliography {
        main.push_str("\n\\bibliographystyle{plain}\n\\bibliography{references}\n");
    }
    main.push_str("\\end{document}\n");
    let mut out = vec![("main.tex", main)];
    if o.bibliography {
        out.push(("references.bib", "% Add entries here, e.g.\n% @book{knuth1984, author = {Donald E. Knuth}, title = {The TeXbook}, year = {1984}}\n".into()));
    }
    if o.git {
        out.push((".gitignore", "*.aux\n*.log\n*.out\n*.toc\n*.synctex.gz\n*.fdb_latexmk\n*.fls\n*.bbl\n*.blg\n_latex-editor-out/\n".into()));
    }
    out
}

/// Escapes the LaTeX special characters of a plain-text title.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' | '}' | '$' | '&' | '#' | '_' | '%' => {
                out.push('\\');
                out.push(c);
            }
            '~' => out.push_str("\\textasciitilde{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_files_and_escaping() {
        let f = files(
            "Tesis: 50% & más_{x}",
            TemplateOptions {
                language: TemplateLanguage::Spanish,
                bibliography: true,
                git: true,
            },
        );
        let names: Vec<_> = f.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["main.tex", "references.bib", ".gitignore"]);
        let main = &f[0].1;
        assert!(
            main.contains("\\usepackage[spanish]{babel}")
                && main.contains("\\bibliography{references}")
        );
        assert!(main.contains("\\title{Tesis: 50\\% \\& más\\_\\{x\\}}"));
        let f = files(
            "Paper",
            TemplateOptions {
                language: TemplateLanguage::English,
                bibliography: false,
                git: false,
            },
        );
        assert_eq!(f.len(), 1);
        assert!(f[0].1.contains("[english]{babel}") && !f[0].1.contains("bibliography"));
        assert!(crate::magic::is_main_candidate(&f[0].1));
    }
}
