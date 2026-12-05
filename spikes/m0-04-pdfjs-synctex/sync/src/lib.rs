//! M0-04 spike: the backend half of SyncTeX.
//!
//! - `view` / `edit` run the pinned `synctex` CLI with a fixed argv and parse
//!   its result blocks (TRD §6).
//! - `page_boxes` reads MediaBox/CropBox/Rotate, which PDF.js does not expose
//!   but the coordinate transform needs (SyncTeX's origin is the MediaBox
//!   top-left; PDF.js's viewport is built on the CropBox).
//! - `freshness` blocks a jump when the file differs from the Artifact
//!   manifest, on disk or in an unsaved buffer.
//! - `to_project_path` maps a snapshot path reported by SyncTeX back to a
//!   Project Folder path, refusing anything outside the manifest.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub mod boxes;
pub use boxes::{page_boxes, PageBoxes};

/// One `synctex view` result: a box on a page, in SyncTeX coordinates
/// (big points, origin at the top-left of the MediaBox, y down).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ViewHit {
    pub page: u32,
    /// Anchor point (on the baseline).
    pub x: f64,
    pub y: f64,
    /// Box: left edge `h`, bottom `v`, width `w`, height `height` (top = v - height).
    pub h: f64,
    pub v: f64,
    pub w: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EditHit {
    /// Path exactly as SyncTeX reports it (absolute snapshot path).
    pub input: String,
    pub line: u32,
    /// -1 when the engine does not record columns (pdfTeX never does).
    pub column: i32,
}

const TIMEOUT: Duration = Duration::from_secs(5);

fn run_synctex(bin: &Path, args: &[String], cwd: &Path) -> Result<String> {
    let mut child = Command::new(bin)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {}", bin.display()))?;
    let start = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("synctex timed out");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out)?;
    Ok(out)
}

/// Splits the output into `key:value` records; a new record starts at `first_key`.
fn records(out: &str, first_key: &str) -> Vec<BTreeMap<String, String>> {
    let mut recs: Vec<BTreeMap<String, String>> = Vec::new();
    let mut inside = false;
    for line in out.lines() {
        match line {
            "SyncTeX result begin" => inside = true,
            "SyncTeX result end" => inside = false,
            _ if inside => {
                if let Some((k, v)) = line.split_once(':') {
                    if k == first_key {
                        recs.push(BTreeMap::new());
                    }
                    if let Some(r) = recs.last_mut() {
                        r.insert(k.to_owned(), v.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    recs
}

pub fn parse_view(out: &str) -> Vec<ViewHit> {
    records(out, "Page")
        .into_iter()
        .filter_map(|r| {
            let f = |k: &str| r.get(k).and_then(|v| v.trim().parse::<f64>().ok());
            Some(ViewHit { page: r.get("Page")?.trim().parse().ok()?, x: f("x")?, y: f("y")?, h: f("h")?, v: f("v")?, w: f("W")?, height: f("H")? })
        })
        .collect()
}

pub fn parse_edit(out: &str) -> Option<EditHit> {
    let r = records(out, "Output").into_iter().next()?;
    Some(EditHit {
        input: r.get("Input")?.to_owned(),
        line: r.get("Line")?.trim().parse().ok()?,
        column: r.get("Column").and_then(|c| c.trim().parse().ok()).unwrap_or(-1),
    })
}

/// Forward search. `input` is the absolute snapshot path of the source file;
/// `line` is one-based; `column` is one-based or 0 when unknown.
pub fn view(bin: &Path, pdf: &Path, input: &Path, line: u32, column: u32) -> Result<Vec<ViewHit>> {
    let args = vec!["view".into(), "-i".into(), format!("{line}:{column}:{}", input.display()), "-o".into(), pdf.display().to_string()];
    Ok(parse_view(&run_synctex(bin, &args, pdf.parent().unwrap_or(Path::new("/")))?))
}

/// Inverse search at SyncTeX coordinates (bp, MediaBox top-left origin), one-based page.
pub fn edit(bin: &Path, pdf: &Path, page: u32, x: f64, y: f64) -> Result<Option<EditHit>> {
    let args = vec!["edit".into(), "-o".into(), format!("{page}:{x:.3}:{y:.3}:{}", pdf.display())];
    Ok(parse_edit(&run_synctex(bin, &args, pdf.parent().unwrap_or(Path::new("/")))?))
}

/// Removes `.` components and resolves `..` lexically (SyncTeX records
/// `<cwd>/./chapters/x.tex`).
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManifestEntry {
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub build_id: String,
    pub root_tex: String,
    pub entries: Vec<ManifestEntry>,
}

impl Manifest {
    pub fn load(artifact_dir: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&std::fs::read(artifact_dir.join("manifest.json"))?)?)
    }
    pub fn entry(&self, rel: &str) -> Option<&ManifestEntry> {
        self.entries.iter().find(|e| e.path == rel)
    }
}

/// Maps a SyncTeX `Input:` path (absolute, inside the snapshot) to a Project
/// Folder path. Files outside the snapshot (TeX distribution) or missing from
/// the manifest yield `None`: the editor never navigates there.
pub fn to_project_path(snapshot_root: &Path, input: &str, manifest: &Manifest) -> Option<String> {
    let rel = normalize(Path::new(input)).strip_prefix(normalize(snapshot_root)).ok()?.to_string_lossy().replace('\\', "/");
    manifest.entry(&rel).map(|e| e.path.clone())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Freshness {
    /// Disk and buffer match what the Artifact was built from.
    Fresh,
    /// The file on disk changed after the Build (Stale).
    DiskChanged,
    /// The open buffer has edits that are not in the Artifact.
    BufferModified,
    /// The file was not part of the Build.
    NotInBuild,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// `buffer` is the open editor text (None when the file is not open).
pub fn freshness(project: &Path, manifest: &Manifest, rel: &str, buffer: Option<&str>) -> Freshness {
    let Some(entry) = manifest.entry(rel) else { return Freshness::NotInBuild };
    let disk = std::fs::read(project.join(rel)).map(|b| sha256_hex(&b)).unwrap_or_default();
    if disk != entry.sha256 {
        return Freshness::DiskChanged;
    }
    match buffer {
        Some(text) if sha256_hex(text.as_bytes()) != entry.sha256 => Freshness::BufferModified,
        _ => Freshness::Fresh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiple_view_records_and_edit() {
        let out = "This is SyncTeX command line utility, version 1.5\nSyncTeX result begin\nOutput:/a/main.pdf\nPage:1\nx:141.2\ny:102.6\nh:70.8\nv:104.5\nW:453.5\nH:8.7\nbefore:\noffset:-1\nmiddle:\nafter:\nPage:2\nx:1\ny:2\nh:3\nv:4\nW:5\nH:6\nbefore:\nSyncTeX result end\n";
        let v = parse_view(out);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], ViewHit { page: 1, x: 141.2, y: 102.6, h: 70.8, v: 104.5, w: 453.5, height: 8.7 });
        assert_eq!(v[1].page, 2);
        let e = parse_edit("SyncTeX result begin\nOutput:/a/main.pdf\nInput:/s/src/./cap/x.tex\nLine:4\nColumn:-1\nOffset:0\nContext:\nSyncTeX result end\n").unwrap();
        assert_eq!((e.input.as_str(), e.line, e.column), ("/s/src/./cap/x.tex", 4, -1));
        assert!(parse_edit("SyncTeX result begin\nSyncTeX result end\n").is_none());
    }

    #[test]
    fn maps_snapshot_paths_and_refuses_outside() {
        let m = Manifest { build_id: "b".into(), root_tex: "main.tex".into(), entries: vec![ManifestEntry { path: "capítulos/sección.tex".into(), sha256: "x".into() }] };
        let root = Path::new("/cache/build/src");
        assert_eq!(to_project_path(root, "/cache/build/src/./capítulos/sección.tex", &m).as_deref(), Some("capítulos/sección.tex"));
        assert_eq!(to_project_path(root, "/usr/local/texlive/2026/texmf-dist/tex/latex/base/article.cls", &m), None);
        assert_eq!(to_project_path(root, "/cache/build/src/../src2/x.tex", &m), None);
        assert_eq!(to_project_path(root, "/cache/build/src/_latex-editor-out/main.aux", &m), None, "not in the manifest");
    }

    #[test]
    fn freshness_checks_disk_and_buffer() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.tex"), "hello\n").unwrap();
        let m = Manifest { build_id: "b".into(), root_tex: "a.tex".into(), entries: vec![ManifestEntry { path: "a.tex".into(), sha256: sha256_hex(b"hello\n") }] };
        assert_eq!(freshness(tmp.path(), &m, "a.tex", None), Freshness::Fresh);
        assert_eq!(freshness(tmp.path(), &m, "a.tex", Some("hello\n")), Freshness::Fresh);
        assert_eq!(freshness(tmp.path(), &m, "a.tex", Some("hello!\n")), Freshness::BufferModified);
        assert_eq!(freshness(tmp.path(), &m, "b.tex", None), Freshness::NotInBuild);
        std::fs::write(tmp.path().join("a.tex"), "changed\n").unwrap();
        assert_eq!(freshness(tmp.path(), &m, "a.tex", Some("hello\n")), Freshness::DiskChanged);
    }
}
