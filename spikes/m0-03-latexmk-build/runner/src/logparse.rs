//! Extracts diagnostics from a TeX log. Locations are reported only when the
//! log states them; nothing is guessed (TRD §5).

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diag {
    pub severity: Severity,
    /// Project-relative path, when the log names the file.
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
}

const SOURCE_EXT: &[&str] = &[".tex", ".sty", ".cls", ".bib", ".ltx", ".dtx", ".bbl"];

/// `snapshot_root` is stripped from absolute paths so locations map back to
/// the Project Folder (the snapshot mirrors it 1:1).
pub fn parse(log: &str, snapshot_root: &str) -> Vec<Diag> {
    let lines: Vec<&str> = log.lines().collect();
    let mut out: Vec<Diag> = Vec::new();
    let rel = |p: &str| -> String {
        let p = p.strip_prefix(snapshot_root).unwrap_or(p);
        p.trim_start_matches('/').trim_start_matches("./").to_owned()
    };
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        // -file-line-error:  ./chapters/intro.tex:12: Undefined control sequence.
        if let Some((file, line, msg)) = file_line_error(l) {
            out.push(Diag { severity: Severity::Error, file: Some(rel(file)), line: Some(line), message: msg.trim().to_owned() });
        } else if let Some(msg) = l.strip_prefix("! ") {
            // Classic error: "! Message" ... "l.<n> context"
            let line = lines[i + 1..].iter().take(12).find_map(|x| x.strip_prefix("l.").and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok()));
            out.push(Diag { severity: Severity::Error, file: None, line, message: msg.trim().to_owned() });
        } else if let Some(pos) = l.find("Warning: ") {
            let head = &l[..pos];
            if head.starts_with("LaTeX") || head.starts_with("Package") || head.starts_with("Class") || head.starts_with("pdfTeX") {
                // Warnings may wrap; join continuation lines that start with "(pkg)" or spaces.
                let mut msg = l[pos + 9..].trim().to_owned();
                let mut j = i + 1;
                while j < lines.len() && (lines[j].starts_with('(') || lines[j].starts_with("               ")) && !lines[j].trim().is_empty() {
                    msg.push(' ');
                    msg.push_str(lines[j].trim_start_matches(|c| c != ')').trim_start_matches(')').trim());
                    j += 1;
                }
                let line = msg.rfind("on input line ").and_then(|k| msg[k + 14..].trim_end_matches('.').trim().parse().ok());
                out.push(Diag { severity: Severity::Warning, file: None, line, message: msg });
                i = j;
                continue;
            }
        }
        i += 1;
    }
    // latexmk prints the same file:line: error twice (stdout + log); keep one.
    let mut seen = std::collections::HashSet::new();
    out.retain(|d| seen.insert((d.severity as u8, d.file.clone(), d.line, d.message.clone())));
    out
}

fn file_line_error(l: &str) -> Option<(&str, u32, &str)> {
    for ext in SOURCE_EXT {
        if let Some(k) = l.find(&format!("{ext}:")) {
            let file = &l[..k + ext.len()];
            let rest = &l[k + ext.len() + 1..];
            let (num, msg) = rest.split_once(": ").or_else(|| rest.split_once(':'))?;
            if let Ok(n) = num.trim().parse::<u32>() {
                if !file.contains(' ') || file.starts_with('/') || file.starts_with("./") {
                    return Some((file, n, msg));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_located_and_unlocated() {
        let log = "\
(./main.tex
./chapters/intro.tex:5: Undefined control sequence.
l.5 \\foo

/tmp/snap/src/chapters/method.tex:9: LaTeX Error: Environment itemze undefined.
! Emergency stop.
<*> main.tex
LaTeX Warning: Reference `sec:x' on page 1 undefined on input line 7.
Package hyperref Warning: Token not allowed in a PDF string (Unicode):
(hyperref)                removing `math shift' on input line 3.
LaTeX Warning: There were undefined references.
./chapters/intro.tex:5: Undefined control sequence.
";
        let d = parse(log, "/tmp/snap/src");
        assert_eq!(d[0], Diag { severity: Severity::Error, file: Some("chapters/intro.tex".into()), line: Some(5), message: "Undefined control sequence.".into() });
        assert_eq!(d[1].file.as_deref(), Some("chapters/method.tex"));
        assert_eq!(d[1].line, Some(9));
        assert_eq!((d[2].file.as_deref(), d[2].line), (None, None), "no invented location");
        assert_eq!((d[3].severity, d[3].line), (Severity::Warning, Some(7)));
        assert!(d[4].message.contains("removing `math shift' on input line 3"));
        assert_eq!(d[4].line, Some(3));
        assert_eq!(d[5].line, None);
        assert_eq!(d.len(), 6, "duplicate collapsed: {d:#?}");
    }
}
