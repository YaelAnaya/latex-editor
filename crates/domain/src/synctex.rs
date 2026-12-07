//! SyncTeX (FR-08, TRD §6, M5-03; promoted from the M0-04 spike): the output
//! of the pinned `synctex` CLI parsed into records, SyncTeX `Input:` names
//! mapped to Project paths, the per-file freshness decision and the page
//! boxes PDF.js does not expose. Pure: the caller runs the CLI and reads files.
//!
//! Coordinates stay in SyncTeX space (owner decision D6): big points, origin
//! at the top-left of the page's MediaBox, y growing downwards. The frontend
//! does the single transform to the rendered page with the page boxes.

mod nfd;

use std::collections::{HashMap, HashSet};

/// The most results one forward or inverse search returns.
pub const MAX_RESULTS: usize = 16;

/// The column `synctex view` is given: no engine records columns
/// (`Column:-1`, M0-04 finding 4) and the CLI's documented value for "not
/// relevant" is 0, so a column from the editor is never passed on.
pub const COLUMN_FALLBACK: u32 = 0;

/// One record of `synctex view`, as the CLI prints it (SyncTeX space).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewRecord {
    /// One-based page.
    pub page: u32,
    /// The anchor point (on the baseline; not the word's position, M0-04 finding 4).
    pub x: f64,
    pub y: f64,
    /// The box's origin: left edge and baseline.
    pub h: f64,
    pub v: f64,
    /// `W`: width of the box.
    pub width: f64,
    /// `H`: height of the box above its baseline (SyncTeX has no depth).
    pub height: f64,
}

/// One record of `synctex edit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRecord {
    /// The file as TeX named it (an absolute snapshot path, M0-04 finding 6).
    pub input: String,
    /// One-based line.
    pub line: u32,
    /// One-based column; `None` when the engine recorded none (`Column:-1`).
    pub column: Option<u32>,
}

/// What was read from the CLI's output.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed<T> {
    pub records: Vec<T>,
    /// Records dropped because a required key was missing or not a valid number.
    pub malformed: usize,
}

/// A forward result: the line's box, top-left corner and size, in SyncTeX space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyncBox {
    /// One-based page.
    pub page: u32,
    /// Left edge (`h`).
    pub x: f64,
    /// Top edge (`v - H`).
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// An inverse result in the Project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncLocation {
    /// Project-relative path, spelled as in the Artifact's manifest.
    pub path: String,
    /// One-based line.
    pub line: u32,
    pub column: Option<u32>,
}

const BEGIN: &str = "SyncTeX result begin";
const END: &str = "SyncTeX result end";

/// Splits the result block(s) into records of `key → value`. A record starts
/// at `Output:` or when a key it already has comes again. Lines outside a
/// result block (the banner, warnings) and lines without `:` are ignored; a
/// block cut before its end (output over the cap) keeps what it holds, and
/// the caller drops a partial last line.
fn records(out: &str) -> Vec<HashMap<&str, &str>> {
    let mut recs: Vec<HashMap<&str, &str>> = Vec::new();
    let mut inside = false;
    for line in out.lines() {
        match line {
            BEGIN => inside = true,
            END => inside = false,
            _ if inside => {
                let Some((k, v)) = line.split_once(':') else {
                    continue;
                };
                let start = k == "Output" || recs.last().is_none_or(|r| r.contains_key(k));
                if start {
                    recs.push(HashMap::new());
                }
                if let Some(r) = recs.last_mut() {
                    r.insert(k, v);
                }
            }
            _ => {}
        }
    }
    recs
}

fn number(r: &HashMap<&str, &str>, k: &str) -> Option<f64> {
    r.get(k)
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

fn positive(r: &HashMap<&str, &str>, k: &str) -> Option<u32> {
    r.get(k)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| *n >= 1)
}

/// Parses `synctex view` output. Records lacking `Page`, `x`, `y`, `h`, `v`,
/// `W` or `H`, or with a value that is not a finite number (a page that is
/// not a positive integer), are counted as malformed; unknown keys are ignored.
pub fn parse_view(out: &str) -> Parsed<ViewRecord> {
    let mut parsed = Parsed {
        records: Vec::new(),
        malformed: 0,
    };
    for r in records(out) {
        let rec = (|| {
            Some(ViewRecord {
                page: positive(&r, "Page")?,
                x: number(&r, "x")?,
                y: number(&r, "y")?,
                h: number(&r, "h")?,
                v: number(&r, "v")?,
                width: number(&r, "W")?,
                height: number(&r, "H")?,
            })
        })();
        match rec {
            Some(v) => parsed.records.push(v),
            None => parsed.malformed += 1,
        }
    }
    parsed
}

/// Parses `synctex edit` output. `Input` must be non-empty and `Line` a
/// positive integer; `Column` is optional (`-1`, `0` or anything else that is
/// not a positive integer means none).
pub fn parse_edit(out: &str) -> Parsed<EditRecord> {
    let mut parsed = Parsed {
        records: Vec::new(),
        malformed: 0,
    };
    for r in records(out) {
        let rec = (|| {
            let input = r.get("Input").filter(|i| !i.is_empty())?;
            Some(EditRecord {
                input: (*input).to_owned(),
                line: positive(&r, "Line")?,
                column: positive(&r, "Column"),
            })
        })();
        match rec {
            Some(e) => parsed.records.push(e),
            None => parsed.malformed += 1,
        }
    }
    parsed
}

/// Output cut at the byte cap ends mid-line: only whole lines are parsed.
pub fn whole_lines(out: &str, truncated: bool) -> &str {
    if !truncated {
        return out;
    }
    out.rfind('\n').map_or("", |i| &out[..=i])
}

/// The line box of a view record (top-left corner, size). A negative width
/// (right-to-left material) is turned into a box with its left edge first.
pub fn line_box(r: &ViewRecord) -> SyncBox {
    let (x, width) = if r.width < 0.0 {
        (r.h + r.width, -r.width)
    } else {
        (r.h, r.width)
    };
    let height = r.height.max(0.0);
    SyncBox {
        page: r.page,
        x,
        y: r.v - height,
        width,
        height,
    }
}

/// Forward results: the line box of each record in the CLI's order (its
/// ranking), exact duplicates removed (pdfTeX repeats boxes), at most
/// [`MAX_RESULTS`].
pub fn forward_boxes<'a>(records: impl IntoIterator<Item = &'a ViewRecord>) -> Vec<SyncBox> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for r in records {
        let b = line_box(r);
        let key = (
            b.page,
            b.x.to_bits(),
            b.y.to_bits(),
            b.width.to_bits(),
            b.height.to_bits(),
        );
        if seen.insert(key) {
            out.push(b);
            if out.len() == MAX_RESULTS {
                break;
            }
        }
    }
    out
}

/// Inverse results: each record's `Input` mapped to a Project path (records
/// that map to nothing are dropped, never navigated), in the CLI's order,
/// duplicates of the same path and line removed, at most [`MAX_RESULTS`].
pub fn inverse_locations<'a>(
    records: impl IntoIterator<Item = &'a EditRecord>,
    paths: &ProjectPaths,
) -> Vec<SyncLocation> {
    inverse_candidates(records, paths)
        .into_iter()
        .map(|(l, _)| l)
        .collect()
}

/// [`inverse_locations`] with the name TeX recorded for each one (the
/// `Input:` of its first record), which the round-trip check gives back to
/// `synctex view` ([`holds_point`]).
pub fn inverse_candidates<'a>(
    records: impl IntoIterator<Item = &'a EditRecord>,
    paths: &ProjectPaths,
) -> Vec<(SyncLocation, String)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for r in records {
        let Some(path) = paths.project_path(&r.input) else {
            continue;
        };
        if seen.insert((path.clone(), r.line)) {
            out.push((
                SyncLocation {
                    path,
                    line: r.line,
                    column: r.column,
                },
                r.input.clone(),
            ));
            if out.len() == MAX_RESULTS {
                break;
            }
        }
    }
    out
}

/// How far (points) a clicked point may lie outside a line box and still
/// count as on it: left, right and above.
pub const ROUND_TRIP_TOLERANCE: f64 = 2.0;
/// Below the baseline the box has no depth (SyncTeX records only `H`), so a
/// point on a descender is allowed this much, or half the box's height when
/// that is more (large type).
pub const ROUND_TRIP_DEPTH: f64 = 4.0;

/// The inverse round-trip check (M5-04): `synctex edit` can name a source
/// line that the clicked point does not belong to. It combines the file of
/// the enclosing line box with the line of the nearest child node, so a
/// point on the first ~20 pt of some lines (`Equation~\eqref{…}` after a
/// display under hyperref, in the `multi-file` fixture) is answered with
/// `main.tex` line 9 (`\title{…}`). A location is kept only when `synctex
/// view` of that line gives a box on the same page holding the point
/// (within [`ROUND_TRIP_TOLERANCE`], [`ROUND_TRIP_DEPTH`] below the baseline).
pub fn holds_point(boxes: &[SyncBox], page: u32, x: f64, y: f64) -> bool {
    boxes.iter().any(|b| {
        let below = ROUND_TRIP_DEPTH.max(b.height / 2.0);
        b.page == page
            && x >= b.x - ROUND_TRIP_TOLERANCE
            && x <= b.x + b.width + ROUND_TRIP_TOLERANCE
            && y >= b.y - ROUND_TRIP_TOLERANCE
            && y <= b.y + b.height + below
    })
}

/// Resolves `.` and `..` in an absolute `/`-separated path without touching
/// the file system. `None` if it is not absolute or `..` climbs above `/`.
pub fn normalize_absolute(path: &str) -> Option<String> {
    if !path.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            c => parts.push(c),
        }
    }
    Some(format!("/{}", parts.join("/")))
}

/// The canonical decomposition (NFD) of the letters [`nfd::DECOMPOSED`]
/// covers; other characters are kept as they are.
pub fn decompose(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match nfd::DECOMPOSED.binary_search_by(|(k, _)| k.cmp(&c)) {
            Ok(i) => out.push_str(nfd::DECOMPOSED[i].1),
            Err(_) => out.push(c),
        }
    }
    out
}

/// Maps a file name as TeX recorded it in the SyncTeX file to a Project
/// path through one Artifact's manifest. Only a name inside the Build's
/// snapshot (after lexical normalization) that names a manifest entry maps:
/// TeX distribution files, the aux file, anything a Build wrote and anything
/// outside the snapshot map to nothing.
///
/// macOS file names: a document may `\input` an NFC spelling of a file
/// stored NFD (or the reverse); the file system opens it and TeX records the
/// spelling it was given, while the manifest holds the listed one. A name
/// that is not an entry maps to the entry whose canonical decomposition is
/// the same, if exactly one is; then, for a case-insensitive volume (where
/// `\input{Chapter}` opens `chapter.tex`), to the entry that is the same
/// ignoring letter case, if exactly one is; otherwise to nothing (never to a
/// guess).
#[derive(Debug, Clone)]
pub struct ProjectPaths {
    /// The snapshot root as absolute, normalized paths (several spellings,
    /// e.g. with and without `/private`), without a trailing `/`.
    roots: Vec<String>,
    entries: HashSet<String>,
    /// Decomposed entry → the entry, `None` when several decompose alike.
    decomposed: HashMap<String, Option<String>>,
    /// Decomposed and lowercased entry → the entry, `None` when several fold alike.
    folded: HashMap<String, Option<String>>,
}

/// Inserts `key → value` unless the key is already there, which makes it ambiguous.
fn unique(map: &mut HashMap<String, Option<String>>, key: String, value: &str) {
    map.entry(key)
        .and_modify(|v| *v = None)
        .or_insert_with(|| Some(value.to_owned()));
}

impl ProjectPaths {
    pub fn new<I: IntoIterator<Item = String>>(roots: Vec<String>, entries: I) -> Self {
        let entries: HashSet<String> = entries.into_iter().collect();
        let mut decomposed: HashMap<String, Option<String>> = HashMap::new();
        let mut folded: HashMap<String, Option<String>> = HashMap::new();
        for e in &entries {
            let d = decompose(e);
            unique(&mut folded, d.to_lowercase(), e);
            unique(&mut decomposed, d, e);
        }
        let mut roots: Vec<String> = roots
            .iter()
            .filter_map(|r| normalize_absolute(r))
            .filter(|r| r != "/")
            .collect();
        roots.sort();
        roots.dedup();
        Self {
            roots,
            entries,
            decomposed,
            folded,
        }
    }

    /// The manifest entry a relative path names: exactly, else by its unique
    /// canonical decomposition, else by its unique case-insensitive match.
    pub fn entry(&self, rel: &str) -> Option<String> {
        if self.entries.contains(rel) {
            return Some(rel.to_owned());
        }
        let d = decompose(rel);
        match self.decomposed.get(&d) {
            Some(hit) => hit.clone(),
            None => self.folded.get(&d.to_lowercase()).cloned().flatten(),
        }
    }

    /// The Project path of a SyncTeX `Input:` name, if it is one.
    pub fn project_path(&self, input: &str) -> Option<String> {
        let norm = normalize_absolute(input)?;
        let rel = self.roots.iter().find_map(|r| {
            norm.strip_prefix(r.as_str())
                .and_then(|rest| rest.strip_prefix('/'))
        })?;
        crate::paths::validate(rel).ok()?;
        self.entry(rel)
    }
}

/// The lines of a source file as an editor counts them: one more than its
/// line feeds (a file ending in a line feed has a last, empty line).
pub fn line_count(bytes: &[u8]) -> u32 {
    let feeds = bytes.iter().filter(|b| **b == b'\n').count();
    u32::try_from(feeds).unwrap_or(u32::MAX).saturating_add(1)
}

/// Forward search on a line past the end of the file: SyncTeX would answer
/// with the boxes of the document's last lines (its nearest record), so the
/// backend answers "nothing there" instead. Lines inside the file (blank
/// lines, comments, the preamble) keep SyncTeX's nearest-line answer.
pub fn past_end(line: u32, lines: u32) -> bool {
    line > lines
}

/// Whether a file on disk still is what an Artifact compiled (per file, not
/// per Artifact: a chapter that did not change stays navigable while the
/// Artifact is Stale).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// The disk holds the bytes the Build compiled.
    Fresh,
    /// The file changed on disk after the Build.
    DiskChanged,
    /// The file is gone from the Project Folder.
    Deleted,
    /// The file was not part of the Build (not in its manifest).
    NotInBuild,
}

impl Freshness {
    /// `details.reason` of a `STALE_VERSION` error.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::DiskChanged => "diskChanged",
            Self::Deleted => "deleted",
            Self::NotInBuild => "notInBuild",
        }
    }
}

/// `compiled`: the manifest's SHA-256 of the file (None: not in the Build);
/// `disk`: its SHA-256 on disk now (None: not a file of the Project now).
pub fn freshness(compiled: Option<&str>, disk: Option<&str>) -> Freshness {
    match (compiled, disk) {
        (None, _) => Freshness::NotInBuild,
        (Some(_), None) => Freshness::Deleted,
        (Some(c), Some(d)) if c == d => Freshness::Fresh,
        _ => Freshness::DiskChanged,
    }
}

/// A page's geometry as PDF.js needs it next to SyncTeX's: rectangles are
/// `[x0, y0, x1, y1]` in PDF user space with `x0 < x1`, `y0 < y1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageBoxes {
    /// SyncTeX's origin is the MediaBox's top-left (M0-04 finding 2).
    pub media: [f64; 4],
    /// The visible page (PDF.js `page.view`): the CropBox clipped to the MediaBox.
    pub crop: [f64; 4],
    /// `/Rotate` normalized to 0, 90, 180 or 270.
    pub rotate: u16,
}

/// US Letter: what PDF.js assumes for a page without a valid MediaBox.
pub const DEFAULT_MEDIA: [f64; 4] = [0.0, 0.0, 612.0, 792.0];

/// The largest absolute coordinate a page box may have (PDF's own
/// implementation limit is 32 767 units; `/UserUnit` aside).
pub const MAX_BOX_COORDINATE: f64 = 1_000_000.0;

/// A rectangle from four numbers in any corner order; `None` unless all are
/// finite, within [`MAX_BOX_COORDINATE`], and it has an area.
pub fn rect(v: [f64; 4]) -> Option<[f64; 4]> {
    if v.iter()
        .any(|n| !n.is_finite() || n.abs() > MAX_BOX_COORDINATE)
    {
        return None;
    }
    let r = [
        v[0].min(v[2]),
        v[1].min(v[3]),
        v[0].max(v[2]),
        v[1].max(v[3]),
    ];
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

/// The boxes of one page from its (inherited) entries, the way PDF.js reads
/// them: an invalid MediaBox is Letter, an invalid CropBox or one that does
/// not overlap the MediaBox is the MediaBox, and a `/Rotate` that is not a
/// multiple of 90 is 0.
pub fn page_boxes(
    media: Option<[f64; 4]>,
    crop: Option<[f64; 4]>,
    rotate: Option<i64>,
) -> PageBoxes {
    let media = media.and_then(rect).unwrap_or(DEFAULT_MEDIA);
    let crop = crop
        .and_then(rect)
        .map(|c| {
            [
                c[0].max(media[0]),
                c[1].max(media[1]),
                c[2].min(media[2]),
                c[3].min(media[3]),
            ]
        })
        .filter(|c| c[2] > c[0] && c[3] > c[1])
        .unwrap_or(media);
    let rotate = match rotate.unwrap_or(0) {
        r if r % 90 != 0 => 0,
        r => u16::try_from(r.rem_euclid(360)).unwrap_or(0),
    };
    PageBoxes {
        media,
        crop,
        rotate,
    }
}

#[cfg(test)]
mod tests;
