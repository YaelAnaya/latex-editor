//! Conservative, lossless BibTeX parser with byte spans (M0-06 spike, throwaway).
//!
//! Design rules (TRD §7):
//! - Every byte of the input belongs to exactly one [`Item`]; items tile the source, so
//!   concatenating their spans reproduces the file byte for byte. Nothing is reserialized.
//! - Unknown entry types and fields are ordinary entries/fields: the parser has no list of
//!   "valid" types.
//! - Edits are [`Edit`]s (byte range + replacement). Applying them leaves every byte outside
//!   the ranges untouched.
//! - Malformed input never aborts the parse: a broken entry becomes an [`ItemKind::Error`]
//!   item that keeps its raw bytes, and parsing resumes at the next `@` that starts a line.
//!
//! Syntax follows BibTeX: braces are counted literally (a backslash does not escape a brace),
//! quoted values may contain `"` inside braces, `#` concatenates, `@comment`/`@preamble`/
//! `@string` are case-insensitive, entries may use `{…}` or `(…)`. All syntax characters are
//! ASCII, so scanning bytes is safe on UTF-8 input.

use std::ops::Range;

pub type Span = Range<usize>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// Text outside any `@…` command (BibTeX ignores it). Includes a BOM, blank lines, notes.
    Junk,
    Comment,
    Preamble,
    StringDef,
    Entry,
    /// A command that could not be parsed. Its bytes are preserved verbatim.
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// `{…}` including the braces.
    Braced(Span),
    /// `"…"` including the quotes.
    Quoted(Span),
    Number(Span),
    /// A `@string` name or a predefined macro such as `jan`.
    Macro(Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    /// From the first part to the end of the last part (concatenation included).
    pub span: Span,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: Span,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    /// Whole item. Items are contiguous and cover the input.
    pub span: Span,
    /// Entry type as written after `@` (e.g. `Article`, `software`).
    pub ty: Option<Span>,
    /// Entry key, or the name of a `@string`.
    pub key: Option<Span>,
    /// Entry fields; a `@string` has exactly one field (its name and value).
    pub fields: Vec<Field>,
    /// `@preamble` value.
    pub value: Option<Value>,
    /// Offset of the closing `}` or `)`.
    pub close: Option<usize>,
    pub error: Option<String>,
}

impl Item {
    fn new(kind: ItemKind, span: Span) -> Self {
        Item { kind, span, ty: None, key: None, fields: Vec::new(), value: None, close: None, error: None }
    }
}

#[derive(Debug, Clone)]
pub struct Bib {
    pub items: Vec<Item>,
}

/// Bytes that end an identifier (BibTeX's "illegal" set plus whitespace).
fn is_ident_byte(b: u8) -> bool {
    !(b.is_ascii_whitespace() || matches!(b, b'"' | b'#' | b'%' | b'\'' | b'(' | b')' | b',' | b'=' | b'{' | b'}' | b'@'))
}

struct Parser<'a> {
    b: &'a [u8],
    pos: usize,
}

type PResult<T> = Result<T, String>;

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b) if b.is_ascii_whitespace()) {
            self.pos += 1;
        }
    }

    fn ident(&mut self) -> Span {
        let start = self.pos;
        while matches!(self.peek(), Some(b) if is_ident_byte(b)) {
            self.pos += 1;
        }
        start..self.pos
    }

    fn expect(&mut self, c: u8) -> PResult<()> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' at byte {}", c as char, self.pos))
        }
    }

    /// `{…}` with literal brace counting. `pos` is on the opening brace.
    fn braced(&mut self) -> PResult<Span> {
        let start = self.pos;
        let mut depth = 0usize;
        while let Some(b) = self.peek() {
            self.pos += 1;
            match b {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(start..self.pos);
                    }
                }
                _ => {}
            }
        }
        Err(format!("unbalanced braces from byte {start}"))
    }

    /// `"…"`; a quote inside braces does not end the value.
    fn quoted(&mut self) -> PResult<Span> {
        let start = self.pos;
        self.pos += 1;
        let mut depth = 0usize;
        while let Some(b) = self.peek() {
            self.pos += 1;
            match b {
                b'{' => depth += 1,
                b'}' => {
                    if depth == 0 {
                        return Err(format!("unbalanced '}}' in quoted value at byte {}", self.pos - 1));
                    }
                    depth -= 1;
                }
                b'"' if depth == 0 => return Ok(start..self.pos),
                _ => {}
            }
        }
        Err(format!("unterminated quoted value from byte {start}"))
    }

    fn value(&mut self) -> PResult<Value> {
        let mut parts = Vec::new();
        loop {
            self.skip_ws();
            let part = match self.peek() {
                Some(b'{') => Part::Braced(self.braced()?),
                Some(b'"') => Part::Quoted(self.quoted()?),
                Some(b) if b.is_ascii_digit() => {
                    let s = self.pos;
                    while matches!(self.peek(), Some(b) if b.is_ascii_digit()) {
                        self.pos += 1;
                    }
                    Part::Number(s..self.pos)
                }
                Some(b) if is_ident_byte(b) => Part::Macro(self.ident()),
                _ => return Err(format!("expected a value at byte {}", self.pos)),
            };
            parts.push(part);
            let save = self.pos;
            self.skip_ws();
            if self.peek() == Some(b'#') {
                self.pos += 1;
            } else {
                self.pos = save;
                break;
            }
        }
        let start = match &parts[0] {
            Part::Braced(s) | Part::Quoted(s) | Part::Number(s) | Part::Macro(s) => s.start,
        };
        Ok(Value { span: start..self.pos, parts })
    }

    /// `name = value`.
    fn field(&mut self) -> PResult<Field> {
        let name = self.ident();
        if name.is_empty() {
            return Err(format!("expected a field name at byte {}", self.pos));
        }
        self.skip_ws();
        self.expect(b'=')?;
        let value = self.value()?;
        Ok(Field { name, value })
    }

    /// Parses the command starting at `@` (`self.pos`). Returns `None` when the `@` does not
    /// start a command (no identifier or no opening delimiter): the caller keeps it as junk.
    fn command(&mut self, item: &mut Item) -> Option<PResult<()>> {
        let at = self.pos;
        self.pos += 1;
        self.skip_ws();
        let ty = self.ident();
        if ty.is_empty() {
            self.pos = at;
            return None;
        }
        let lower = String::from_utf8_lossy(&self.b[ty.clone()]).to_ascii_lowercase();
        item.ty = Some(ty);
        self.skip_ws();
        let close = match self.peek() {
            Some(b'{') => b'}',
            Some(b'(') => b')',
            _ if lower == "comment" => {
                // `@comment` without a delimiter: BibTeX ignores the word; the rest of the line is junk.
                item.kind = ItemKind::Comment;
                return Some(Ok(()));
            }
            _ => {
                self.pos = at;
                return None;
            }
        };
        let open = self.pos;
        Some((|| -> PResult<()> {
            match lower.as_str() {
                "comment" => {
                    item.kind = ItemKind::Comment;
                    if close == b'}' {
                        self.braced()?;
                    } else {
                        self.pos += 1;
                        let mut depth = 0usize;
                        loop {
                            match self.peek() {
                                None => return Err(format!("unterminated @comment from byte {open}")),
                                Some(b'{') => depth += 1,
                                Some(b'}') => depth = depth.saturating_sub(1),
                                Some(b')') if depth == 0 => break,
                                _ => {}
                            }
                            self.pos += 1;
                        }
                        self.pos += 1;
                    }
                    item.close = Some(self.pos - 1);
                }
                "preamble" => {
                    item.kind = ItemKind::Preamble;
                    self.pos += 1;
                    item.value = Some(self.value()?);
                    self.skip_ws();
                    item.close = Some(self.pos);
                    self.expect(close)?;
                }
                "string" => {
                    item.kind = ItemKind::StringDef;
                    self.pos += 1;
                    self.skip_ws();
                    let f = self.field()?;
                    item.key = Some(f.name.clone());
                    item.fields.push(f);
                    self.skip_ws();
                    item.close = Some(self.pos);
                    self.expect(close)?;
                }
                _ => {
                    item.kind = ItemKind::Entry;
                    self.pos += 1;
                    self.skip_ws();
                    let ks = self.pos;
                    while matches!(self.peek(), Some(b) if b != b',' && b != close && !b.is_ascii_whitespace() && b != b'{' && b != b'}') {
                        self.pos += 1;
                    }
                    item.key = Some(ks..self.pos);
                    self.skip_ws();
                    loop {
                        match self.peek() {
                            Some(c) if c == close => break,
                            Some(b',') => {
                                self.pos += 1;
                                self.skip_ws();
                                if self.peek() == Some(close) {
                                    break;
                                }
                                let f = self.field()?;
                                item.fields.push(f);
                                self.skip_ws();
                            }
                            _ => return Err(format!("expected ',' or '{}' at byte {}", close as char, self.pos)),
                        }
                    }
                    item.close = Some(self.pos);
                    self.pos += 1;
                }
            }
            Ok(())
        })())
    }
}

/// Next `@` at or after `from` that is the first non-blank character of its line.
fn next_line_start_at(b: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < b.len() {
        if b[i] == b'@' {
            let mut j = i;
            while j > 0 && matches!(b[j - 1], b' ' | b'\t') {
                j -= 1;
            }
            if j == 0 || matches!(b[j - 1], b'\n' | b'\r') {
                return i;
            }
        }
        i += 1;
    }
    b.len()
}

pub fn parse(src: &str) -> Bib {
    let b = src.as_bytes();
    let mut items = Vec::new();
    let mut p = Parser { b, pos: 0 };
    let mut junk_start = 0usize;
    while p.pos < b.len() {
        let Some(off) = b[p.pos..].iter().position(|&c| c == b'@') else {
            break;
        };
        let at = p.pos + off;
        p.pos = at;
        let mut item = Item::new(ItemKind::Entry, at..at);
        match p.command(&mut item) {
            None => {
                // Not a command: the `@` stays in the surrounding junk.
                p.pos = at + 1;
                continue;
            }
            Some(res) => {
                if junk_start < at {
                    items.push(Item::new(ItemKind::Junk, junk_start..at));
                }
                match res {
                    Ok(()) => item.span = at..p.pos,
                    Err(e) => {
                        let end = next_line_start_at(b, at + 1);
                        item = Item { error: Some(e), ..Item::new(ItemKind::Error, at..end) };
                        p.pos = end;
                    }
                }
                junk_start = item.span.end;
                items.push(item);
            }
        }
    }
    if junk_start < b.len() {
        items.push(Item::new(ItemKind::Junk, junk_start..b.len()));
    }
    Bib { items }
}

/// Predefined month macros of the standard styles.
const MONTHS: [(&str, &str); 12] = [
    ("jan", "January"),
    ("feb", "February"),
    ("mar", "March"),
    ("apr", "April"),
    ("may", "May"),
    ("jun", "June"),
    ("jul", "July"),
    ("aug", "August"),
    ("sep", "September"),
    ("oct", "October"),
    ("nov", "November"),
    ("dec", "December"),
];

impl Bib {
    pub fn entries(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.kind == ItemKind::Entry)
    }

    pub fn errors(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.kind == ItemKind::Error)
    }

    pub fn keys<'s>(&self, src: &'s str) -> Vec<&'s str> {
        self.entries().filter_map(|e| e.key.clone().map(|k| &src[k])).collect()
    }

    /// Entry by key. BibTeX treats keys case-insensitively for duplicates; lookups are exact first.
    pub fn entry<'b>(&'b self, src: &str, key: &str) -> Option<&'b Item> {
        let exact = self.entries().find(|e| e.key.as_ref().map(|k| &src[k.clone()]) == Some(key));
        exact.or_else(|| self.entries().find(|e| e.key.as_ref().is_some_and(|k| src[k.clone()].eq_ignore_ascii_case(key))))
    }

    /// Keys that appear more than once, compared case-insensitively (BibTeX "Repeated entry").
    pub fn duplicate_keys(&self, src: &str) -> Vec<String> {
        let mut seen = std::collections::BTreeMap::<String, usize>::new();
        for k in self.keys(src) {
            *seen.entry(k.to_lowercase()).or_default() += 1;
        }
        seen.into_iter().filter(|(_, n)| *n > 1).map(|(k, _)| k).collect()
    }

    /// Resolved text of a value: braces/quotes stripped (one level), `#` concatenated,
    /// `@string` and month macros expanded. Unknown macros resolve to `None`.
    pub fn resolve(&self, src: &str, v: &Value) -> Option<String> {
        let mut out = String::new();
        for p in &v.parts {
            match p {
                Part::Braced(s) | Part::Quoted(s) => out.push_str(&src[s.start + 1..s.end - 1]),
                Part::Number(s) => out.push_str(&src[s.clone()]),
                Part::Macro(s) => {
                    let name = &src[s.clone()];
                    let def = self
                        .items
                        .iter()
                        .rev()
                        .filter(|i| i.kind == ItemKind::StringDef && i.span.end <= s.start)
                        .find(|i| src[i.fields[0].name.clone()].eq_ignore_ascii_case(name));
                    match def {
                        Some(d) => out.push_str(&self.resolve(src, &d.fields[0].value)?),
                        None => out.push_str(MONTHS.iter().find(|(m, _)| m.eq_ignore_ascii_case(name))?.1),
                    }
                }
            }
        }
        Some(out)
    }
}

// ---------------------------------------------------------------------------------------------
// Span-based edits
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub range: Span,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    NoSuchEntry(String),
    NoSuchField(String),
    KeyCollision(String),
    InvalidKey(String),
    InvalidName(String),
    UnbalancedBraces,
    Overlap,
}

/// Applies non-overlapping edits. Bytes outside the edit ranges are copied unchanged.
pub fn apply(src: &str, edits: &[Edit]) -> Result<String, EditError> {
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort_by_key(|e| (e.range.start, e.range.end));
    let mut out = String::with_capacity(src.len() + 64);
    let mut cur = 0usize;
    for e in sorted {
        if e.range.start < cur || e.range.end > src.len() || e.range.start > e.range.end {
            return Err(EditError::Overlap);
        }
        out.push_str(&src[cur..e.range.start]);
        out.push_str(&e.text);
        cur = e.range.end;
    }
    out.push_str(&src[cur..]);
    Ok(out)
}

/// The file's line ending: CRLF if most line breaks are CRLF.
pub fn eol(src: &str) -> &'static str {
    let crlf = src.matches("\r\n").count();
    let lf = src.matches('\n').count();
    if crlf > 0 && crlf * 2 >= lf {
        "\r\n"
    } else {
        "\n"
    }
}

fn braces_balanced(s: &str) -> bool {
    let mut d: i64 = 0;
    for b in s.bytes() {
        match b {
            b'{' => d += 1,
            b'}' => {
                d -= 1;
                if d < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    d == 0
}

fn valid_key(k: &str) -> bool {
    !k.is_empty() && k.chars().all(|c| !c.is_whitespace() && !matches!(c, ',' | '{' | '}' | '(' | ')' | '"' | '#' | '%' | '\'' | '=' | '@'))
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.bytes().all(is_ident_byte) && !n.as_bytes()[0].is_ascii_digit()
}

/// A field value as written: braced, with balanced braces and the file's line ending.
fn braced_value(v: &str, nl: &str) -> Result<String, EditError> {
    if !braces_balanced(v) {
        return Err(EditError::UnbalancedBraces);
    }
    Ok(format!("{{{}}}", v.replace("\r\n", "\n").replace('\n', nl)))
}

fn entry_or_err<'b>(bib: &'b Bib, src: &str, key: &str) -> Result<&'b Item, EditError> {
    bib.entry(src, key).ok_or_else(|| EditError::NoSuchEntry(key.to_string()))
}

/// Whitespace from the start of the line up to `pos`, if the line holds only whitespace before it.
fn indent_before(src: &str, pos: usize) -> Option<&str> {
    let line_start = src[..pos].rfind('\n').map_or(0, |i| i + 1);
    let lead = &src[line_start..pos];
    lead.chars().all(|c| c == ' ' || c == '\t').then_some(lead)
}

/// Replaces the value of an existing field, or adds it if missing.
pub fn set_field(src: &str, bib: &Bib, key: &str, name: &str, value: &str) -> Result<Edit, EditError> {
    let entry = entry_or_err(bib, src, key)?;
    match entry.fields.iter().find(|f| src[f.name.clone()].eq_ignore_ascii_case(name)) {
        Some(f) => Ok(Edit { range: f.value.span.clone(), text: braced_value(value, eol(src))? }),
        None => add_field(src, bib, key, name, value),
    }
}

/// Inserts `name = {value}` after the last field, copying its indentation.
pub fn add_field(src: &str, bib: &Bib, key: &str, name: &str, value: &str) -> Result<Edit, EditError> {
    if !valid_name(name) {
        return Err(EditError::InvalidName(name.to_string()));
    }
    let entry = entry_or_err(bib, src, key)?;
    let nl = eol(src);
    let v = braced_value(value, nl)?;
    match entry.fields.last() {
        Some(last) => {
            let indent = indent_before(src, last.name.start).unwrap_or("  ");
            let pos = last.value.span.end;
            Ok(Edit { range: pos..pos, text: format!(",{nl}{indent}{name} = {v}") })
        }
        None => {
            let pos = entry.key.as_ref().map_or(entry.span.start, |k| k.end);
            Ok(Edit { range: pos..pos, text: format!(",{nl}  {name} = {v}") })
        }
    }
}

/// Removes a field together with one separating comma.
pub fn remove_field(src: &str, bib: &Bib, key: &str, name: &str) -> Result<Edit, EditError> {
    let entry = entry_or_err(bib, src, key)?;
    let idx = entry
        .fields
        .iter()
        .position(|f| src[f.name.clone()].eq_ignore_ascii_case(name))
        .ok_or_else(|| EditError::NoSuchField(name.to_string()))?;
    let f = &entry.fields[idx];
    let range = if idx > 0 {
        // ", name = value" — from the end of the previous value.
        entry.fields[idx - 1].value.span.end..f.value.span.end
    } else if let Some(next) = entry.fields.get(1) {
        // "name = value,<ws>" — up to the next field's name.
        f.name.start..next.name.start
    } else {
        // Only field: from the end of the key (its comma is the separator).
        entry.key.as_ref().map_or(f.name.start, |k| k.end)..f.value.span.end
    };
    Ok(Edit { range, text: String::new() })
}

pub fn rename_key(src: &str, bib: &Bib, key: &str, new_key: &str) -> Result<Edit, EditError> {
    if !valid_key(new_key) {
        return Err(EditError::InvalidKey(new_key.to_string()));
    }
    if bib.keys(src).iter().any(|k| k.eq_ignore_ascii_case(new_key) && !k.eq_ignore_ascii_case(key)) {
        return Err(EditError::KeyCollision(new_key.to_string()));
    }
    let entry = entry_or_err(bib, src, key)?;
    Ok(Edit { range: entry.key.clone().unwrap_or(entry.span.start..entry.span.start), text: new_key.to_string() })
}

/// Formats a new entry (`@type{key,\n  field = {value},\n}`) with the given line ending.
pub fn format_entry(ty: &str, key: &str, fields: &[(&str, &str)], nl: &str) -> Result<String, EditError> {
    if !valid_name(ty) {
        return Err(EditError::InvalidName(ty.to_string()));
    }
    if !valid_key(key) {
        return Err(EditError::InvalidKey(key.to_string()));
    }
    let mut s = format!("@{ty}{{{key},{nl}");
    for (n, v) in fields {
        if !valid_name(n) {
            return Err(EditError::InvalidName(n.to_string()));
        }
        s.push_str(&format!("  {n} = {},{nl}", braced_value(v, nl)?));
    }
    s.push_str(&format!("}}{nl}"));
    Ok(s)
}

/// Appends an entry at the end of the file, separated by one blank line, after checking for
/// a key collision (case-insensitive) in this file. The product also checks the whole
/// Bibliography Set.
pub fn append_entry(src: &str, bib: &Bib, ty: &str, key: &str, fields: &[(&str, &str)]) -> Result<Edit, EditError> {
    if bib.keys(src).iter().any(|k| k.eq_ignore_ascii_case(key)) {
        return Err(EditError::KeyCollision(key.to_string()));
    }
    let nl = eol(src);
    let body = format_entry(ty, key, fields, nl)?;
    let sep = if src.is_empty() || src.ends_with(&format!("{nl}{nl}")) {
        String::new()
    } else if src.ends_with(nl) || src.ends_with('\n') {
        nl.to_string()
    } else {
        format!("{nl}{nl}")
    };
    Ok(Edit { range: src.len()..src.len(), text: format!("{sep}{body}") })
}
