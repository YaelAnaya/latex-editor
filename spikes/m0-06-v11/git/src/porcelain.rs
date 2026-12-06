//! Parser for `git status --porcelain=v2 -z --branch`.
//!
//! Records are NUL-terminated; a rename/copy record (`2`) is followed by one extra
//! NUL-terminated field with the original path. Paths may contain spaces, newlines, tabs,
//! quotes and any UTF-8; with `-z` they are never quoted, so the path is everything after the
//! fixed number of space-separated fields.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Branch {
    /// `None` for `(initial)`: an unborn branch with no commits.
    pub oid: Option<String>,
    /// `None` when detached.
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead_behind: Option<(i64, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// `1 XY sub mH mI mW hH hI path`
    Changed { xy: [u8; 2], sub: String, path: String },
    /// `2 XY sub mH mI mW hH hI Xscore path\0origPath`
    Renamed { xy: [u8; 2], score: String, path: String, orig: String },
    /// `u XY sub m1 m2 m3 mW h1 h2 h3 path`
    Unmerged { xy: [u8; 2], path: String },
    Untracked { path: String },
    Ignored { path: String },
}

impl Entry {
    pub fn path(&self) -> &str {
        match self {
            Entry::Changed { path, .. }
            | Entry::Renamed { path, .. }
            | Entry::Unmerged { path, .. }
            | Entry::Untracked { path }
            | Entry::Ignored { path } => path,
        }
    }

    /// Staged side (index vs HEAD) has a change.
    pub fn is_staged(&self) -> bool {
        match self {
            Entry::Changed { xy, .. } | Entry::Renamed { xy, .. } => xy[0] != b'.',
            Entry::Unmerged { .. } => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: Branch,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

fn utf8(b: &[u8]) -> Result<String, ParseError> {
    String::from_utf8(b.to_vec()).map_err(|_| ParseError(format!("non-UTF-8 path: {:?}", String::from_utf8_lossy(b))))
}

fn xy(s: &str) -> Result<[u8; 2], ParseError> {
    let b = s.as_bytes();
    if b.len() != 2 {
        return Err(ParseError(format!("bad XY field {s:?}")));
    }
    Ok([b[0], b[1]])
}

/// Splits `rec` into `n` space-separated fields followed by the rest (the path).
fn fields(rec: &[u8], n: usize) -> Result<(Vec<String>, &[u8]), ParseError> {
    let mut out = Vec::with_capacity(n);
    let mut rest = rec;
    for _ in 0..n {
        let sp = rest.iter().position(|&c| c == b' ').ok_or_else(|| ParseError(format!("short record {:?}", String::from_utf8_lossy(rec))))?;
        out.push(utf8(&rest[..sp])?);
        rest = &rest[sp + 1..];
    }
    Ok((out, rest))
}

pub fn parse(out: &[u8]) -> Result<Status, ParseError> {
    let mut st = Status::default();
    let mut recs = out.split(|&c| c == 0).peekable();
    while let Some(rec) = recs.next() {
        if rec.is_empty() {
            continue;
        }
        match rec[0] {
            b'#' => {
                let line = utf8(rec)?;
                let mut it = line.splitn(3, ' ');
                let (_, key, val) = (it.next(), it.next().unwrap_or(""), it.next().unwrap_or(""));
                match key {
                    "branch.oid" => st.branch.oid = (val != "(initial)").then(|| val.to_string()),
                    "branch.head" => st.branch.head = (val != "(detached)").then(|| val.to_string()),
                    "branch.upstream" => st.branch.upstream = Some(val.to_string()),
                    "branch.ab" => {
                        let mut p = val.split(' ');
                        let a = p.next().and_then(|x| x.trim_start_matches('+').parse().ok());
                        let b = p.next().and_then(|x| x.trim_start_matches('-').parse().ok());
                        st.branch.ahead_behind = a.zip(b);
                    }
                    _ => {} // e.g. `# stash N`: ignored, forward compatible
                }
            }
            b'1' => {
                let (f, path) = fields(rec, 8)?;
                st.entries.push(Entry::Changed { xy: xy(&f[1])?, sub: f[2].clone(), path: utf8(path)? });
            }
            b'2' => {
                let (f, path) = fields(rec, 9)?;
                let orig = recs.next().filter(|o| !o.is_empty()).ok_or_else(|| ParseError("rename record without original path".into()))?;
                st.entries.push(Entry::Renamed { xy: xy(&f[1])?, score: f[8].clone(), path: utf8(path)?, orig: utf8(orig)? });
            }
            b'u' => {
                let (f, path) = fields(rec, 10)?;
                st.entries.push(Entry::Unmerged { xy: xy(&f[1])?, path: utf8(path)? });
            }
            b'?' => st.entries.push(Entry::Untracked { path: utf8(rec.get(2..).unwrap_or_default())? }),
            b'!' => st.entries.push(Entry::Ignored { path: utf8(rec.get(2..).unwrap_or_default())? }),
            other => return Err(ParseError(format!("unknown record type {:?}", other as char))),
        }
    }
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers_all_record_types_and_hostile_paths() {
        let raw = [
            "# branch.oid (initial)",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -3",
            "1 .M N... 100644 100644 100644 aaaa bbbb dir with space/a b.tex",
            "2 R. N... 100644 100644 100644 aaaa bbbb R100 new\nname.tex",
            "old name.tex",
            "u UU N... 100644 100644 100644 100644 h1 h2 h3 confl\u{e9}.tex",
            "? \u{65e5}\u{672c}.tex",
            "! build/out.aux",
            "",
        ]
        .join("\0");
        let st = parse(raw.as_bytes()).unwrap();
        assert_eq!(st.branch, Branch { oid: None, head: Some("main".into()), upstream: Some("origin/main".into()), ahead_behind: Some((2, 3)) });
        assert_eq!(st.entries.len(), 5);
        assert_eq!(st.entries[0].path(), "dir with space/a b.tex");
        assert_eq!(
            st.entries[1],
            Entry::Renamed { xy: *b"R.", score: "R100".into(), path: "new\nname.tex".into(), orig: "old name.tex".into() }
        );
        assert!(st.entries[2].is_staged());
        assert_eq!(st.entries[3], Entry::Untracked { path: "日本.tex".into() });
        assert_eq!(st.entries[4], Entry::Ignored { path: "build/out.aux".into() });
    }

    #[test]
    fn detached_head_and_errors() {
        let st = parse(b"# branch.oid abc\0# branch.head (detached)\0").unwrap();
        assert_eq!(st.branch.head, None);
        assert_eq!(st.branch.oid.as_deref(), Some("abc"));
        assert!(parse(b"2 R. N... 1 1 1 a b R100 x\0").is_err());
        assert!(parse(b"? \xff\xfe\0").is_err());
        assert!(parse(b"Z what\0").is_err());
    }
}
