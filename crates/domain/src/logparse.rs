//! Build diagnostics from a TeX log (M4-04, TRD §5; promoted from the M0-03
//! spike). Pure: the caller reads the engine's `.log` (or the captured output
//! when there is none) and says how printed paths map to Project paths
//! ([`PathResolver`], backed by the Build's manifest).
//!
//! Nothing is guessed. An error is located only by the `file:line:` TeX prints
//! with `-file-line-error`, through the manifest; an error reported with `!`
//! names no file, so it stays unlocated (its `l.N` context is kept as text). A
//! warning's `on input line N` is placed in the file on top of TeX's
//! open-file stack, labeled approximate, and only while that stack is
//! reliable (never after a `)` that closes nothing). Errors that share a line
//! (the `Emergency stop` / `Fatal error occurred` that follow the real error,
//! M0-03 finding 7) are merged into the first one.

use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// How much the location can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accuracy {
    /// File and line as the engine printed them for this message (`file:line:`).
    /// The column is never known: the location is the whole line.
    Exact,
    /// The line the message states (`on input line N`) in the file TeX was
    /// reading according to its file stack: usually right, can point at the
    /// file that used a macro instead of the one that defined it.
    Approximate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Project-relative path, present in the Build's manifest.
    pub path: String,
    /// 1-based, as TeX counts.
    pub line: u32,
    pub accuracy: Accuracy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// The message as TeX printed it, continuation lines joined.
    pub message: String,
    /// The source context TeX printed with an error (`l.3 \foo`), if any.
    pub context: Option<String>,
    pub location: Option<Location>,
    /// The line the log gave for this message, with or without a file.
    pub line: Option<u32>,
}

/// Maps a path as TeX printed it (relative to the compile directory, or
/// absolute) to a Project path. `None`: outside the Project or not compiled.
pub trait PathResolver {
    fn resolve(&self, printed: &str) -> Option<String>;
}

/// Diagnostics kept per Build (the rest are dropped): bounds what crosses IPC.
pub const MAX_DIAGNOSTICS: usize = 1000;
/// Longest message kept, in characters.
pub const MAX_MESSAGE_CHARS: usize = 2000;
/// Longest source context (`l.N …`) kept, in characters.
pub const MAX_CONTEXT_CHARS: usize = 500;
/// Lines longer than this are not followed for the file stack (it stops being trusted).
const MAX_SCAN_LINE: usize = 64 * 1024;
/// Bytes after a `(` searched for a file name.
const MAX_NAME_BYTES: usize = 1024;
/// Prefixes of a file name with spaces tried against the manifest, longest first.
const MAX_CANDIDATES: usize = 8;
/// Path resolutions per log; past it the file stack is no longer followed.
const MAX_LOOKUPS: usize = 100_000;
/// Lines after an error searched for its `l.N` context.
const CONTEXT_WINDOW: usize = 12;
/// Messages that only repeat that the run stopped because of the error before them.
const CONSEQUENCES: &[&str] = &[
    "Emergency stop.",
    "==> Fatal error occurred, no output PDF file produced!",
];

/// Joins the lines TeX wrapped at `max_print_line` and decodes the result.
/// pdfTeX wraps by bytes and XeTeX/LuaTeX by characters, so a line of exactly
/// that many bytes or characters continues on the next one; joining the bytes
/// first keeps a multi-byte character split by the wrap intact. Invalid UTF-8
/// (a console encoding) is replaced, never fatal.
pub fn unwrap_log(bytes: &[u8], max_print_line: usize) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut lines = bytes.split(|b| *b == b'\n').peekable();
    while let Some(raw) = lines.next() {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        out.extend_from_slice(line);
        let chars = line.iter().filter(|b| (**b & 0xC0) != 0x80).count();
        let wrapped = max_print_line > 0
            && (line.len() == max_print_line || chars == max_print_line)
            && lines.peek().is_some();
        if !wrapped && lines.peek().is_some() {
            out.push(b'\n');
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What an open parenthesis on TeX's file stack stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Frame {
    /// A file TeX opened; `None` when it is not a Project file (a package, the
    /// output directory) or its path couldn't be resolved.
    File(Option<String>),
    /// A parenthesis in text.
    Other,
}

struct Stack {
    frames: Vec<Frame>,
    /// False once a `)` closed nothing (or the log is too hostile to follow):
    /// the stack can't be trusted anymore.
    reliable: bool,
    /// Path resolutions so far (bounded by [`MAX_LOOKUPS`]).
    lookups: usize,
}

impl Stack {
    fn current_file(&self) -> Option<&str> {
        if !self.reliable {
            return None;
        }
        match self.frames.last() {
            Some(Frame::File(Some(p))) => Some(p),
            _ => None,
        }
    }
}

/// Extracts the diagnostics of a TeX log (already unwrapped, see [`unwrap_log`]).
pub fn parse(log: &str, paths: &dyn PathResolver) -> Vec<Diagnostic> {
    let lines: Vec<&str> = log.lines().collect();
    let mut stack = Stack {
        frames: Vec::new(),
        reliable: true,
        lookups: 0,
    };
    let mut out = Collector::default();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if let Some((file, line, msg)) = file_line_error(l) {
            let (message, next) = continued(&lines, i, msg);
            let context = error_context(&lines, next);
            out.push_error(Diagnostic {
                severity: Severity::Error,
                message,
                context,
                location: paths.resolve(file).map(|path| Location {
                    path,
                    line,
                    accuracy: Accuracy::Exact,
                }),
                line: Some(line),
            });
            i = block_end(&lines, next);
        } else if let Some(msg) = l.strip_prefix("! ") {
            let (message, next) = continued(&lines, i, msg);
            let context = error_context(&lines, next);
            let line = context.as_deref().and_then(context_line);
            out.push_error(Diagnostic {
                severity: Severity::Error,
                message,
                context,
                location: None,
                line,
            });
            i = block_end(&lines, next);
        } else if is_warning(l) {
            let (message, next) = continued(&lines, i, l);
            let line = input_line(&message);
            let location = line.and_then(|n| {
                stack.current_file().map(|p| Location {
                    path: p.to_owned(),
                    line: n,
                    accuracy: Accuracy::Approximate,
                })
            });
            out.push(Diagnostic {
                severity: Severity::Warning,
                message,
                context: None,
                location,
                line,
            });
            i = next;
        } else if skips_text(l) {
            // Lines that quote document text (badboxes, missing characters)
            // or that never open files, with their continuation lines: their
            // parentheses aren't the file stack.
            i = if l.starts_with("Overfull") || l.starts_with("Underfull") {
                block_end(&lines, i + 1)
            } else {
                continued(&lines, i, "").1
            };
        } else {
            scan_parens(l, &mut stack, paths);
            i += 1;
        }
    }
    out.finish()
}

fn cap(s: String, max: usize) -> String {
    if s.chars().count() > max {
        s.chars().take(max).collect::<String>() + "…"
    } else {
        s
    }
}

/// Severity (error?), message and place: two diagnostics with the same key are one.
type DedupeKey = (bool, String, Option<(String, u32)>);

/// Collects diagnostics with bounded memory: duplicates are dropped as they
/// come, at most [`MAX_DIAGNOSTICS`] errors and as many warnings are kept, and
/// errors win the final slots (a flood of warnings never hides an error).
#[derive(Default)]
struct Collector {
    items: Vec<Diagnostic>,
    seen: HashSet<DedupeKey>,
    errors: usize,
    warnings: usize,
}

impl Collector {
    fn push(&mut self, mut d: Diagnostic) {
        d.message = cap(d.message, MAX_MESSAGE_CHARS);
        d.context = d.context.map(|c| cap(c, MAX_CONTEXT_CHARS));
        let error = d.severity == Severity::Error;
        let count = if error { self.errors } else { self.warnings };
        if count >= MAX_DIAGNOSTICS {
            return;
        }
        let key = (
            error,
            d.message.clone(),
            d.location.as_ref().map(|l| (l.path.clone(), l.line)),
        );
        if !self.seen.insert(key) {
            return;
        }
        if error {
            self.errors += 1;
        } else {
            self.warnings += 1;
        }
        self.items.push(d);
    }

    /// Adds an error, merging it into the previous error when it only repeats
    /// it: a message that just says the run stopped (M0-03 finding 7), or the
    /// same message on the same line (and file, if both have one). Different
    /// errors on one line stay apart. The first error keeps its message and
    /// its location as the log stated it; a context it lacked is taken from the other.
    fn push_error(&mut self, d: Diagnostic) {
        let consequence = CONSEQUENCES.contains(&d.message.trim());
        if let Some(k) = self
            .items
            .iter()
            .rposition(|p| p.severity == Severity::Error)
        {
            let prev = &self.items[k];
            let repeated = prev.line.is_some()
                && prev.line == d.line
                && prev.message == cap(d.message.clone(), MAX_MESSAGE_CHARS)
                && match (&prev.location, &d.location) {
                    (Some(a), Some(b)) => a.path == b.path,
                    _ => true,
                };
            if consequence || repeated {
                let prev = &mut self.items[k];
                if prev.context.is_none() {
                    prev.context = d.context.map(|c| cap(c, MAX_CONTEXT_CHARS));
                }
                if prev.line.is_none() {
                    prev.line = d.line;
                }
                return;
            }
        }
        self.push(d);
    }

    /// At most [`MAX_DIAGNOSTICS`] in log order: every error kept (up to the
    /// cap), the rest of the slots filled with the earliest warnings.
    fn finish(self) -> Vec<Diagnostic> {
        let mut warnings_left = MAX_DIAGNOSTICS.saturating_sub(self.errors);
        self.items
            .into_iter()
            .filter(|d| {
                if d.severity == Severity::Error {
                    return true;
                }
                let keep = warnings_left > 0;
                warnings_left = warnings_left.saturating_sub(1);
                keep
            })
            .collect()
    }
}

/// `./chapters/intro.tex:12: Undefined control sequence.` (`-file-line-error`).
/// The file is everything before the first `:<digits>:`, and must look like a path.
fn file_line_error(l: &str) -> Option<(&str, u32, &str)> {
    let bytes = l.as_bytes();
    let mut from = 0;
    while let Some(k) = l[from..].find(':').map(|k| k + from) {
        let digits = bytes[k + 1..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits > 0 && bytes.get(k + 1 + digits) == Some(&b':') {
            let file = &l[..k];
            let looks_like_path = !file.is_empty()
                && !file.starts_with(char::is_whitespace)
                && (file.starts_with("./")
                    || file.starts_with("../")
                    || file.starts_with('/')
                    || has_extension(file));
            if !looks_like_path {
                return None;
            }
            let line: u32 = l[k + 1..k + 1 + digits].parse().ok()?;
            let msg = l[k + 2 + digits..].trim();
            return Some((file, line, msg));
        }
        from = k + 1;
    }
    None
}

/// `name.ext` with a short alphabetic extension.
fn has_extension(s: &str) -> bool {
    let name = s.rsplit('/').next().unwrap_or(s);
    match name.rsplit_once('.') {
        Some((stem, ext)) => {
            !stem.is_empty()
                && (1..=8).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

/// `LaTeX Warning:`, `LaTeX Font Warning:`, `Package x Warning:`,
/// `Class x Warning:`, `Module x Warning:`, `pdfTeX warning (…):`, at the
/// start of the line.
fn is_warning(l: &str) -> bool {
    if l.starts_with("pdfTeX warning") {
        return true;
    }
    let Some(pos) = l.find(" Warning: ") else {
        return false;
    };
    let head = &l[..pos];
    (head == "LaTeX"
        || head.starts_with("LaTeX ")
        || head.starts_with("Package ")
        || head.starts_with("Class ")
        || head.starts_with("Module "))
        && !head.contains(':')
}

/// Lines whose parentheses must not move the file stack.
fn skips_text(l: &str) -> bool {
    l.starts_with("Overfull")
        || l.starts_with("Underfull")
        || l.starts_with("Missing character:")
        || l.starts_with("l.")
        || l.contains(" Info: ")
        || l.starts_with("File: ")
        || l.starts_with("Package: ")
        || l.starts_with("Document Class: ")
}

/// Joins the continuation lines of a message: `(pkg)   more text` (LaTeX's
/// `\MessageBreak`) or indented lines, up to a blank line.
fn continued(lines: &[&str], i: usize, first: &str) -> (String, usize) {
    let mut msg = first.trim().to_owned();
    let mut j = i + 1;
    while let Some(l) = lines.get(j) {
        let rest = if let Some(r) = continuation(l) {
            r
        } else {
            break;
        };
        msg.push(' ');
        msg.push_str(rest.trim());
        j += 1;
    }
    (msg, j)
}

/// The text of a continuation line, if `l` is one.
fn continuation(l: &str) -> Option<&str> {
    if l.trim().is_empty() {
        return None;
    }
    if let Some(r) = l.strip_prefix('(') {
        let close = r.find(')')?;
        let name = &r[..close];
        let after = &r[close + 1..];
        let named = !name.is_empty()
            && !name.contains(char::is_whitespace)
            && after.starts_with(char::is_whitespace);
        return named.then_some(after);
    }
    // LaTeX indents the lines after `\MessageBreak` of its own warnings.
    l.starts_with("        ").then_some(l)
}

/// The `l.N …` line after an error, before the next message starts.
fn error_context(lines: &[&str], from: usize) -> Option<String> {
    for l in lines.iter().skip(from).take(CONTEXT_WINDOW) {
        if l.starts_with("! ") || file_line_error(l).is_some() || is_warning(l) {
            return None;
        }
        if context_line(l).is_some() {
            return Some(l.trim_end().to_owned());
        }
    }
    None
}

/// `l.12 …` → 12.
fn context_line(l: &str) -> Option<u32> {
    let rest = l.strip_prefix("l.")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[digits.len()..];
    if digits.is_empty() || !(after.is_empty() || after.starts_with(' ')) {
        return None;
    }
    digits.parse().ok()
}

/// `… on input line 12.` → 12.
fn input_line(msg: &str) -> Option<u32> {
    let k = msg.rfind("on input line ")?;
    let digits: String = msg[k + 14..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// An error's help text runs to the first empty line; it quotes document
/// text, so it is skipped (bounded, so a missing blank line costs little).
fn block_end(lines: &[&str], from: usize) -> usize {
    let mut j = from;
    while j < lines.len() && j < from + 40 {
        if lines[j].is_empty() || lines[j].starts_with("! ") || file_line_error(lines[j]).is_some()
        {
            return j;
        }
        j += 1;
    }
    j
}

/// Follows TeX's file stack: `(` + a file name opens a file, `)` closes the
/// innermost parenthesis. File names may contain spaces (XeTeX doesn't quote
/// them), so the longest prefix that resolves to a Project file wins.
fn scan_parens(l: &str, stack: &mut Stack, paths: &dyn PathResolver) {
    if !stack.reliable {
        return; // nothing will be located from it anymore
    }
    if l.len() > MAX_SCAN_LINE {
        // Too long to follow cheaply (no TeX file line is): stop trusting the stack.
        stack.reliable = false;
        return;
    }
    let mut i = 0;
    while i < l.len() {
        let c = l.as_bytes()[i];
        if c == b')' {
            if stack.frames.pop().is_none() {
                stack.reliable = false;
                return;
            }
            i += 1;
        } else if c == b'(' {
            if stack.lookups >= MAX_LOOKUPS {
                stack.reliable = false;
                return;
            }
            let rest = &l[i + 1..];
            let (frame, used) = open_frame(rest, paths, &mut stack.lookups);
            stack.frames.push(frame);
            i += 1 + used;
        } else {
            i += 1;
        }
    }
}

/// The longest prefix of `s` of at most `max` bytes, on a character boundary.
fn prefix(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// What follows a `(`, and how many bytes of it were consumed. Bounded: a
/// file name is looked for in the first [`MAX_NAME_BYTES`] bytes only, and at
/// most [`MAX_CANDIDATES`] prefixes of it are resolved (counted in `lookups`).
fn open_frame(rest: &str, paths: &dyn PathResolver, lookups: &mut usize) -> (Frame, usize) {
    let near = prefix(rest, MAX_NAME_BYTES);
    if let Some(q) = near.strip_prefix('"') {
        return match q.find('"') {
            Some(end) => {
                *lookups += 1;
                (Frame::File(paths.resolve(&q[..end])), end + 2)
            }
            None => (Frame::Other, 0),
        };
    }
    let segment_end = near.find(['(', ')']).unwrap_or(near.len());
    let segment = &near[..segment_end];
    let first_end = segment.find(char::is_whitespace).unwrap_or(segment.len());
    let token = &segment[..first_end];
    let is_file = token.starts_with("./")
        || token.starts_with("../")
        || token.starts_with('/')
        || has_extension(token);
    if token.is_empty() || !is_file {
        return (Frame::Other, 0);
    }
    // Longest candidate first: the whole segment, then shorter at each space.
    let mut ends: Vec<usize> = segment
        .char_indices()
        .filter(|(_, c)| c.is_whitespace())
        .map(|(k, _)| k)
        .filter(|k| *k >= first_end)
        .collect();
    ends.push(segment.trim_end().len());
    ends.sort_unstable();
    ends.dedup();
    for end in ends.into_iter().rev().take(MAX_CANDIDATES) {
        let candidate = segment[..end].trim_end();
        *lookups += 1;
        if let Some(p) = paths.resolve(candidate) {
            return (Frame::File(Some(p)), end);
        }
    }
    if first_end > 0 && first_end < segment.len() {
        // The first word alone, when the longer candidates were cut off.
        *lookups += 1;
        if let Some(p) = paths.resolve(token) {
            return (Frame::File(Some(p)), first_end);
        }
    }
    (Frame::File(None), first_end)
}

/// The Build's snapshot as TeX sees it, and the manifest's paths: a
/// [`PathResolver`] for one Build.
#[derive(Debug, Clone)]
pub struct SnapshotPaths {
    /// The snapshot root as an absolute path (several spellings allowed, e.g.
    /// with and without a `/private` prefix), without a trailing `/`.
    roots: Vec<String>,
    /// The Main Document's directory in the Project ("" at the root): TeX's
    /// working directory, which relative names are relative to.
    main_dir: String,
    entries: HashSet<String>,
    /// Lowercased entry → the entry, when only one entry folds to it.
    folded: HashMap<String, Option<String>>,
}

impl SnapshotPaths {
    pub fn new<I: IntoIterator<Item = String>>(
        roots: Vec<String>,
        main_document: &str,
        entries: I,
    ) -> Self {
        let entries: HashSet<String> = entries.into_iter().collect();
        let mut folded: HashMap<String, Option<String>> = HashMap::new();
        for e in &entries {
            folded
                .entry(e.to_lowercase())
                .and_modify(|v| *v = None)
                .or_insert_with(|| Some(e.clone()));
        }
        let main_dir = main_document
            .rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default();
        Self {
            roots: roots
                .into_iter()
                .map(|r| r.trim_end_matches('/').to_owned())
                .filter(|r| !r.is_empty())
                .collect(),
            main_dir,
            entries,
            folded,
        }
    }

    fn lookup(&self, rel: &str) -> Option<String> {
        if self.entries.contains(rel) {
            return Some(rel.to_owned());
        }
        let tex = format!("{rel}.tex");
        if self.entries.contains(&tex) {
            return Some(tex);
        }
        // A case-insensitive volume lets `\input{Intro}` open `intro.tex`.
        self.folded
            .get(&rel.to_lowercase())
            .or_else(|| self.folded.get(&tex.to_lowercase()))
            .cloned()
            .flatten()
    }
}

impl PathResolver for SnapshotPaths {
    fn resolve(&self, printed: &str) -> Option<String> {
        let printed = printed.trim().trim_matches('"');
        if printed.is_empty() {
            return None;
        }
        let rel = if printed.starts_with('/') {
            self.roots.iter().find_map(|r| {
                printed
                    .strip_prefix(r.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
                    .map(str::to_owned)
            })?
        } else if self.main_dir.is_empty() {
            printed.to_owned()
        } else {
            format!("{}/{printed}", self.main_dir)
        };
        let mut parts: Vec<&str> = Vec::new();
        for c in rel.split('/') {
            match c {
                "" | "." => {}
                ".." => {
                    parts.pop()?;
                }
                c => parts.push(c),
            }
        }
        if parts.is_empty() {
            return None;
        }
        self.lookup(&parts.join("/"))
    }
}

#[cfg(test)]
mod tests;
