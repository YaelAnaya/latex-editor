//! SyncTeX adapters (M5-03, TRD §6): the `synctex` CLI runner through the
//! process supervisor, the lopdf page-box reader, and [`SyncService`], which
//! answers `sync_forward`, `sync_inverse` and `artifact_page_boxes` for one
//! Artifact (blocking work off the async runtime).
//!
//! The runner takes the closed invocation of [`application::synctex`]: no
//! environment, `stdin` closed, a timeout and an output cap. Past the cap
//! the process tree is stopped (not left to run with its output dropped)
//! and only the whole lines read so far count.

use crate::artifacts::Artifacts;
use application::artifact::ArtifactRecord;
use application::error::AppErrorKind;
use application::ports::{
    BoxFuture, Cancel, OutputChannel, OutputSink, ProcessRunner, ProcessSpec,
};
use application::synctex::{
    self as uc, PageBoxReader, SyncError, SyncTexFiles, SyncTexOutput, SyncTexRunner,
};
use domain::ids::ProjectId;
use domain::synctex::{Freshness, PageBoxes, SyncBox, SyncLocation};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uc::Mapping;

/// Keeps the bytes of one call up to the supervisor's caps and stops the
/// process the moment a cap is reached: stdout over its cap is a cut result,
/// stderr over its cap a failing tool.
struct Capped {
    stdout: Mutex<Vec<u8>>,
    over: AtomicBool,
    stderr_over: AtomicBool,
    cancel: Cancel,
}

impl OutputSink for Capped {
    fn chunk(&self, channel: OutputChannel, bytes: &[u8]) {
        if channel == OutputChannel::Stdout {
            self.stdout
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .extend_from_slice(bytes);
        }
    }

    fn truncated(&self, channel: OutputChannel) {
        match channel {
            OutputChannel::Stdout => self.over.store(true, Ordering::SeqCst),
            OutputChannel::Stderr => self.stderr_over.store(true, Ordering::SeqCst),
        }
        self.cancel.cancel();
    }
}

/// Runs `synctex` (application port [`SyncTexRunner`]).
pub struct SyncTexCli {
    process: Arc<dyn ProcessRunner>,
}

impl SyncTexCli {
    pub fn new(process: Arc<dyn ProcessRunner>) -> Self {
        Self { process }
    }
}

impl SyncTexRunner for SyncTexCli {
    fn run(&self, spec: ProcessSpec) -> BoxFuture<'_, Result<SyncTexOutput, SyncError>> {
        Box::pin(async move {
            // Detection judged it ready; it may have gone since.
            if !crate::latexmk::executable(&spec.program) {
                return Err(SyncError::ToolMissing);
            }
            let program = spec.program.clone();
            let cancel = Cancel::default();
            let sink = Arc::new(Capped {
                stdout: Mutex::default(),
                over: AtomicBool::new(false),
                stderr_over: AtomicBool::new(false),
                cancel: cancel.clone(),
            });
            let outcome = match self.process.run_streaming(spec, cancel, sink.clone()).await {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("synctex: could not start: {e}");
                    return Err(if crate::latexmk::executable(&program) {
                        SyncError::ToolFailed
                    } else {
                        SyncError::ToolMissing
                    });
                }
            };
            let stdout =
                std::mem::take(&mut *sink.stdout.lock().unwrap_or_else(|p| p.into_inner()));
            let stdout = String::from_utf8_lossy(&stdout).into_owned();
            if sink.stderr_over.load(Ordering::SeqCst) {
                eprintln!("synctex: error output over its cap, stopped");
                return Err(SyncError::ToolFailed);
            }
            if sink.over.load(Ordering::SeqCst) {
                eprintln!(
                    "synctex: output over {} bytes, stopped",
                    uc::MAX_OUTPUT_BYTES
                );
                return Ok(SyncTexOutput {
                    stdout,
                    truncated: true,
                });
            }
            if outcome.timed_out {
                return Err(SyncError::Timeout);
            }
            if !outcome.success() {
                eprintln!("synctex: exited with {:?}", outcome.exit_code);
                return Err(SyncError::ToolFailed);
            }
            Ok(SyncTexOutput {
                stdout,
                truncated: false,
            })
        })
    }
}

/// A number of a PDF object, read like PDF.js: integers and reals; a real is
/// taken at its shortest decimal spelling (lopdf stores reals as `f32`).
fn number(doc: &lopdf::Document, o: &lopdf::Object) -> Option<f64> {
    match doc.dereference(o).ok()?.1 {
        lopdf::Object::Integer(i) => Some(*i as f64),
        lopdf::Object::Real(r) => r.to_string().parse().ok(),
        _ => None,
    }
}

/// A page attribute, inherited through `/Parent` (bounded depth).
fn inherited<'a>(
    doc: &'a lopdf::Document,
    mut dict: &'a lopdf::Dictionary,
    key: &[u8],
) -> Option<&'a lopdf::Object> {
    for _ in 0..64 {
        if let Ok(v) = dict.get(key) {
            return doc.dereference(v).ok().map(|(_, o)| o);
        }
        let parent = dict.get(b"Parent").ok()?.as_reference().ok()?;
        dict = doc.get_object(parent).ok()?.as_dict().ok()?;
    }
    None
}

fn rect_of(doc: &lopdf::Document, o: &lopdf::Object) -> Option<[f64; 4]> {
    let a = o.as_array().ok()?;
    if a.len() != 4 {
        return None;
    }
    Some([
        number(doc, &a[0])?,
        number(doc, &a[1])?,
        number(doc, &a[2])?,
        number(doc, &a[3])?,
    ])
}

/// Reads MediaBox, CropBox and `/Rotate` of every page with lopdf
/// (application port [`PageBoxReader`]); the rules are PDF.js's
/// ([`domain::synctex::page_boxes`]).
#[derive(Debug, Default, Clone, Copy)]
pub struct LopdfPageBoxes;

/// The most one stream of the PDF may decompress to while loading (object
/// and cross-reference streams; content streams are not decoded).
pub const MAX_DECOMPRESSED: usize = 16 * 1024 * 1024;

impl PageBoxReader for LopdfPageBoxes {
    fn read(&self, pdf: &[u8]) -> Result<Vec<PageBoxes>, String> {
        let options = lopdf::LoadOptions {
            max_decompressed_size: Some(MAX_DECOMPRESSED),
            ..lopdf::LoadOptions::default()
        };
        let doc =
            lopdf::Document::load_mem_with_options(pdf, options).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        // lopdf bounds the page tree walk (depth 256, one step per object).
        for id in doc.page_iter() {
            // A kid that is not a page dictionary keeps its slot as a default
            // page, as PDF.js and MuPDF show it, instead of failing them all.
            let Ok(page) = doc.get_object(id).and_then(lopdf::Object::as_dict) else {
                out.push(domain::synctex::page_boxes(None, None, None));
                continue;
            };
            let media = inherited(&doc, page, b"MediaBox").and_then(|o| rect_of(&doc, o));
            let crop = inherited(&doc, page, b"CropBox").and_then(|o| rect_of(&doc, o));
            let rotate = inherited(&doc, page, b"Rotate").and_then(|o| o.as_i64().ok());
            out.push(domain::synctex::page_boxes(media, crop, rotate));
        }
        if out.is_empty() {
            return Err("no pages".into());
        }
        Ok(out)
    }
}

/// Artifacts whose page boxes and SyncTeX file names are kept in memory
/// (an Artifact is immutable, so they never go stale).
const CACHED: usize = 8;

/// A small most-recently-used cache keyed by Artifact.
struct Recent<T>(Mutex<VecDeque<(String, Arc<T>)>>);

impl<T> Default for Recent<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T> Recent<T> {
    fn get(&self, key: &str) -> Option<Arc<T>> {
        let mut q = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let i = q.iter().position(|(k, _)| k == key)?;
        let hit = q.remove(i)?;
        let v = hit.1.clone();
        q.push_front(hit);
        Some(v)
    }

    fn put(&self, key: String, v: Arc<T>) {
        let mut q = self.0.lock().unwrap_or_else(|p| p.into_inner());
        q.retain(|(k, _)| *k != key);
        q.push_front((key, v));
        q.truncate(CACHED);
    }
}

/// The key of an Artifact in the caches: its id and PDF hash.
fn cache_key(a: &ArtifactRecord) -> String {
    format!("{}/{}/{}", a.project_id.as_str(), a.id, a.pdf_sha256)
}

/// Runs blocking work (manifest, scanner, SyncTeX file, PDF) off the runtime.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, SyncError> + Send + 'static,
) -> Result<T, SyncError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        SyncError::Storage(AppErrorKind::Internal {
            message: e.to_string(),
        })
    })?
}

/// Where a SyncTeX request runs: the open Project, its Project Folder (the
/// stale guard reads it) and `synctex` as the toolchain detection judged it
/// (`None`: missing or invalid).
#[derive(Debug, Clone)]
pub struct SyncScope<'a> {
    pub project: &'a ProjectId,
    pub root: &'a Path,
    pub tool: Option<PathBuf>,
}

/// `sync_forward`, `sync_inverse` and `artifact_page_boxes` on the Artifacts
/// of one Project. The caller checks the Workspace and resolves the tool.
/// What an Artifact never changes (its manifest and name mapping, the names
/// TeX recorded, its page boxes) is read once and kept for the last few
/// Artifacts used.
pub struct SyncService {
    artifacts: Arc<Artifacts>,
    runner: Arc<dyn SyncTexRunner>,
    reader: Arc<dyn PageBoxReader>,
    boxes: Arc<Recent<Vec<PageBoxes>>>,
    /// `None`: the SyncTeX file's names could not be read (also kept, so a
    /// broken file is not decompressed again on every request).
    inputs: Arc<Recent<Option<Vec<String>>>>,
    mappings: Arc<Recent<Mapping>>,
    /// One first read of page boxes at a time: a concurrent request for the
    /// same Artifact waits and then finds them cached.
    reading_boxes: tokio::sync::Mutex<()>,
}

/// The largest source file whose lines are counted (the past-the-end check);
/// a larger one is left to SyncTeX.
const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

/// Whether `line` lies past the last line of a Project file (read through
/// the Project Folder's handle, no links). `false` when it can't be told.
fn beyond_last_line(root: &Path, rel: &str, line: u32) -> bool {
    let Ok(fs) = crate::project_fs::ProjectFs::open(root) else {
        return false;
    };
    match fs.read(rel, MAX_SOURCE_BYTES + 1) {
        Ok(bytes) if bytes.len() as u64 <= MAX_SOURCE_BYTES => {
            domain::synctex::past_end(line, domain::synctex::line_count(&bytes))
        }
        _ => false,
    }
}

impl SyncService {
    pub fn new(
        artifacts: Arc<Artifacts>,
        runner: Arc<dyn SyncTexRunner>,
        reader: Arc<dyn PageBoxReader>,
    ) -> Self {
        Self {
            artifacts,
            runner,
            reader,
            boxes: Arc::default(),
            inputs: Arc::default(),
            mappings: Arc::default(),
            reading_boxes: tokio::sync::Mutex::new(()),
        }
    }

    fn record(&self, project: &ProjectId, artifact_id: &str) -> Result<ArtifactRecord, SyncError> {
        self.artifacts
            .get(project, artifact_id)?
            .ok_or(SyncError::UnknownArtifact)
    }

    /// The Artifact checked for SyncTeX (its files there now) with its
    /// mapping (cached).
    async fn prepare(
        &self,
        project: &ProjectId,
        artifact_id: &str,
        tool: Option<PathBuf>,
    ) -> Result<(ArtifactRecord, uc::Target), SyncError> {
        let (artifacts, mappings) = (self.artifacts.clone(), self.mappings.clone());
        let a = self.record(project, artifact_id)?;
        blocking(move || {
            let files = artifacts.files();
            let key = cache_key(&a);
            let t = uc::target(files, &a, tool, || {
                if let Some(m) = mappings.get(&key) {
                    return Ok(m);
                }
                let m = Arc::new(uc::mapping(files, files, &a)?);
                mappings.put(key.clone(), m.clone());
                Ok(m)
            })?;
            Ok((a, t))
        })
        .await
    }

    async fn run(&self, spec: ProcessSpec) -> Result<SyncTexOutput, SyncError> {
        self.runner.run(spec).await
    }

    /// Source line → line boxes in the PDF (SyncTeX space), best first. The
    /// path must be in the Artifact's manifest and unchanged on disk. For a
    /// line inside the file SyncTeX answers its nearest typeset line (a blank
    /// line, a comment, the preamble); a line past the end of the file, or a
    /// file TeX never read, finds nothing.
    pub async fn forward(
        &self,
        scope: &SyncScope<'_>,
        artifact_id: &str,
        path: &str,
        line: u32,
    ) -> Result<Vec<SyncBox>, SyncError> {
        let line = uc::check_index("line", line)?;
        if domain::paths::validate(path).is_err() {
            return Err(SyncError::InvalidArgument {
                field: "path",
                reason: "not a Project path",
            });
        }
        let (a, t) = self
            .prepare(scope.project, artifact_id, scope.tool.clone())
            .await?;
        let (artifacts, inputs, mapping) = (
            self.artifacts.clone(),
            self.inputs.clone(),
            t.mapping.clone(),
        );
        let (root, rel) = (scope.root.to_path_buf(), path.to_owned());
        let names = blocking(move || {
            uc::check_fresh(artifacts.scanner(), &a, &root, &mapping.manifest, &rel)?;
            if beyond_last_line(&root, &rel, line) {
                return Ok(Vec::new());
            }
            // The names TeX recorded for this file (`..`, NFC/NFD and case
            // spellings), read once per Artifact.
            let key = cache_key(&a);
            let recorded = match inputs.get(&key) {
                Some(n) => n,
                None => {
                    let n = Arc::new(match artifacts.files().inputs(&a) {
                        Ok(n) => Some(n),
                        Err(e) => {
                            eprintln!("synctex: file names unreadable, using snapshot paths: {e}");
                            None
                        }
                    });
                    inputs.put(key, n.clone());
                    n
                }
            };
            Ok(match recorded.as_deref() {
                Some(i) => uc::spellings(i, &mapping.paths, &rel)
                    .into_iter()
                    .map(PathBuf::from)
                    .collect(),
                None => mapping.fallback_input(&rel).into_iter().collect(),
            })
        })
        .await?;
        let mut records = Vec::new();
        for input in names {
            let args = uc::view_args(line, &input, &t.files.pdf)?;
            let out = self.run(uc::spec(&t.tool, args, &t.files.dir)).await?;
            let text = domain::synctex::whole_lines(&out.stdout, out.truncated);
            records.extend(domain::synctex::parse_view(text).records);
        }
        Ok(domain::synctex::forward_boxes(&records))
    }

    /// PDF point (one-based page, SyncTeX space) → Project locations, best
    /// first, each confirmed by a forward round trip (its line's boxes hold
    /// the point, [`uc::confirm_inverse`]). Only manifest files of the Artifact's snapshot are returned;
    /// the best one must be unchanged on disk (`STALE_VERSION` otherwise)
    /// and alternatives in changed files are dropped.
    pub async fn inverse(
        &self,
        scope: &SyncScope<'_>,
        artifact_id: &str,
        page: u32,
        x: f64,
        y: f64,
    ) -> Result<Vec<SyncLocation>, SyncError> {
        let page = uc::check_index("page", page)?;
        let x = uc::check_coordinate("x", x)?;
        let y = uc::check_coordinate("y", y)?;
        let (a, t) = self
            .prepare(scope.project, artifact_id, scope.tool.clone())
            .await?;
        let args = uc::edit_args(page, x, y, &t.files.pdf)?;
        let out = self.run(uc::spec(&t.tool, args, &t.files.dir)).await?;
        let text = domain::synctex::whole_lines(&out.stdout, out.truncated);
        let candidates = domain::synctex::inverse_candidates(
            &domain::synctex::parse_edit(text).records,
            &t.mapping.paths,
        );
        // `synctex edit` can name a line the point does not belong to: keep
        // only those whose own boxes hold the point (M5-04 round trip).
        let found = uc::confirm_inverse(
            self.runner.as_ref(),
            &t.tool,
            &t.files,
            candidates,
            page,
            x,
            y,
        )
        .await?;
        if found.is_empty() {
            return Ok(found);
        }
        let (scanner, root, mapping) = (
            self.artifacts.clone(),
            scope.root.to_path_buf(),
            t.mapping.clone(),
        );
        blocking(move || {
            let paths: Vec<&str> = found.iter().map(|l| l.path.as_str()).collect();
            let verdicts =
                uc::freshness_of(scanner.scanner(), &a, &root, &mapping.manifest, &paths)?;
            if let Some(&reason) = verdicts.first().filter(|v| **v != Freshness::Fresh) {
                return Err(SyncError::Stale {
                    path: found[0].path.clone(),
                    reason,
                });
            }
            Ok(found
                .into_iter()
                .zip(verdicts)
                .filter(|(_, v)| *v == Freshness::Fresh)
                .map(|(l, _)| l)
                .collect())
        })
        .await
    }

    /// MediaBox, CropBox and `/Rotate` per page, read on first request (one
    /// read at a time) and kept in memory per Artifact.
    pub async fn page_boxes(
        &self,
        project: &ProjectId,
        artifact_id: &str,
    ) -> Result<Arc<Vec<PageBoxes>>, SyncError> {
        let a = self.record(project, artifact_id)?;
        let key = cache_key(&a);
        if let Some(b) = self.boxes.get(&key) {
            return Ok(b);
        }
        let _one = self.reading_boxes.lock().await;
        if let Some(b) = self.boxes.get(&key) {
            return Ok(b);
        }
        let (artifacts, reader, cache) = (
            self.artifacts.clone(),
            self.reader.clone(),
            self.boxes.clone(),
        );
        blocking(move || {
            let bytes = artifacts.files().read_whole_pdf(&a)?;
            let boxes = Arc::new(reader.read(&bytes).map_err(|e| {
                eprintln!("synctex: page boxes unreadable: {e}");
                SyncError::Storage(AppErrorKind::Io {
                    operation: "read page boxes",
                    message: "the PDF's page tree could not be read".into(),
                })
            })?);
            cache.put(key, boxes.clone());
            Ok(boxes)
        })
        .await
    }
}

#[cfg(test)]
mod tests;
