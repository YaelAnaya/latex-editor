//! Artifact files and the candidate → Last Good Artifact lifecycle (M4-05,
//! ADR-0012, BACKEND_SCHEMA §2/§6):
//!
//! ```text
//! <appCache>/projects/<projectId>/artifacts/<buildId>/manifest.json      written while preparing (M4-02)
//! <appCache>/projects/<projectId>/artifacts/<buildId>/<job>.pdf          the candidate, immutable
//! <appCache>/projects/<projectId>/artifacts/<buildId>/<job>.synctex.gz   when the engine wrote one
//! <appCache>/projects/<projectId>/artifacts/.tmp-<pid>-<buildId>/        while publishing (temp, then rename)
//! ```
//!
//! Publishing validates the PDF the Build left in its output directory,
//! copies it with the SyncTeX file and the manifest into a temp directory
//! (hashing the bytes copied and validating the copy), then swaps that
//! directory in for `artifacts/<buildId>/` with a rename, so an Artifact
//! directory never holds a half-written pair. Everything is read and written
//! through handles opened in the Project's cache directory without following
//! symlinks; keys from the database are checked to name a file directly in
//! the Artifact's own directory.

use crate::cache::{CacheManager, SweepPolicy, SweepReport};
use crate::snapshot::OperationLocks;
use application::artifact::{
    self as uc, AckError, AckOutcome, ArtifactFiles, ArtifactRecord, ArtifactRepository,
    CandidatePublisher, FileCheck, ProjectScanner, PublishError, PublishedFiles, Verdict,
};
use application::error::AppErrorKind;
use application::ports::{BuildJob, BuildManifest, Cancel, Clock, IdGenerator, PreparedSnapshot};
use application::synctex::{LocatedArtifact, SyncTexFiles};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, File, OpenOptions};
use domain::ids::ProjectId;
use domain::pdf::{self, PdfDefect};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MANIFEST_FILE: &str = "manifest.json";
/// Prefix of a candidate being published; the sweep removes those whose
/// owner process is gone.
pub const TMP_PREFIX: &str = ".tmp-";
/// The largest range one `artifact_read_pdf` call returns (PDF.js asks for
/// 64 KiB chunks by default).
pub const MAX_RANGE: u64 = 16 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
/// How much older than the PDF (or `.xdv`) a SyncTeX file of the same run may
/// look: the engine writes it just before, and coarse-mtime volumes record
/// whole seconds.
const SYNCTEX_TICK: std::time::Duration = std::time::Duration::from_secs(2);

fn read_opts() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NONBLOCK);
    }
    o
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn io_kind(operation: &'static str) -> impl Fn(std::io::Error) -> AppErrorKind {
    move |e| AppErrorKind::Io {
        operation,
        message: e.kind().to_string(),
    }
}

fn publish_io(what: &'static str) -> impl Fn(std::io::Error) -> PublishError {
    move |e| PublishError::Io(format!("{what}: {}", e.kind()))
}

/// The file name a key gives inside `artifacts/<buildId>/`, if the key is
/// exactly `artifacts/<buildId>/<name>` for this Build.
fn key_name<'a>(key: &'a str, build_id: &str) -> Option<&'a str> {
    let mut it = key.split('/');
    match (it.next(), it.next(), it.next(), it.next()) {
        (Some("artifacts"), Some(b), Some(name), None)
            if b == build_id
                && !name.is_empty()
                && name != "."
                && name != ".."
                && !name.contains(['\\', '\0']) =>
        {
            Some(name)
        }
        _ => None,
    }
}

/// Structural check of an open PDF of `len` bytes ([`domain::pdf`]).
fn check_pdf(f: &mut File, len: u64) -> Result<(), PdfDefect> {
    let mut read_at = |at: u64, n: usize| -> Option<Vec<u8>> {
        let mut buf = vec![0u8; n];
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut got = 0;
        while got < n {
            match f.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(k) => got += k,
                Err(_) => return None,
            }
        }
        buf.truncate(got);
        Some(buf)
    };
    let head_len = usize::try_from(len.min(pdf::HEAD_BYTES as u64)).unwrap_or(0);
    let head = read_at(0, head_len).ok_or(PdfDefect::Empty)?;
    pdf::check_header(len, &head)?;
    let tail_len = len.min(pdf::TAIL_BYTES as u64);
    let tail =
        read_at(len - tail_len, usize::try_from(tail_len).unwrap_or(0)).ok_or(PdfDefect::NoEof)?;
    let xref = pdf::startxref(len, &tail)?;
    let at = read_at(xref, pdf::XREF_BYTES).ok_or(PdfDefect::NoXrefAtOffset)?;
    pdf::check_xref(&at)
}

/// Copies `from` into `dir/name` (a new file), fsyncs it and returns the
/// SHA-256 and length of the bytes written.
fn copy_hashed(from: &mut File, dir: &Dir, name: &str) -> std::io::Result<(String, u64)> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    let mut to = dir.open_with(name, &opts)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    from.seek(SeekFrom::Start(0))?;
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        to.write_all(&buf[..n])?;
        total += n as u64;
    }
    to.sync_all()?;
    Ok((hex(&h.finalize()), total))
}

fn sha256_of(f: &mut File) -> std::io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// The immutable files of Artifacts (application port [`ArtifactFiles`]).
pub struct ArtifactStore {
    cache: CacheManager,
}

impl ArtifactStore {
    pub fn new(cache_root: PathBuf) -> Self {
        Self {
            cache: CacheManager::new(cache_root),
        }
    }

    /// `<projectId>/artifacts` as a handle (created when `create`).
    fn artifacts(&self, project: &ProjectId, create: bool) -> std::io::Result<Dir> {
        let dir = self.cache.project_dir(project);
        if create {
            std::fs::create_dir_all(&dir)?;
        }
        let pdir = Dir::open_ambient_dir(&dir, cap_std::ambient_authority())?;
        if create {
            pdir.create_dir_all("artifacts")?;
        }
        pdir.open_dir_nofollow("artifacts")
    }

    /// A file of the Artifact's own directory, named by one of its keys.
    fn open_key(&self, a: &ArtifactRecord, key: &str) -> std::io::Result<File> {
        let not_found = || std::io::Error::from(std::io::ErrorKind::NotFound);
        let name = key_name(key, &a.build_id).ok_or_else(not_found)?;
        self.cache
            .artifact_dir(&a.project_id, &a.build_id)
            .map_err(|_| not_found())?;
        let dir = self
            .artifacts(&a.project_id, false)?
            .open_dir_nofollow(&a.build_id)?;
        let f = dir.open_with(name, &read_opts())?;
        if !f.metadata()?.is_file() {
            return Err(not_found());
        }
        Ok(f)
    }

    /// What is at a key now: a regular file reached without links, or why not.
    fn probe(&self, a: &ArtifactRecord, key: &str) -> Result<File, FileCheck> {
        use std::io::ErrorKind::NotFound;
        let gone_or = |e: std::io::Error, other: FileCheck| {
            if e.kind() == NotFound {
                FileCheck::Gone
            } else {
                other
            }
        };
        let name = key_name(key, &a.build_id).ok_or(FileCheck::Changed)?;
        self.cache
            .artifact_dir(&a.project_id, &a.build_id)
            .map_err(|_| FileCheck::Changed)?;
        let artifacts = self
            .artifacts(&a.project_id, false)
            .map_err(|e| gone_or(e, FileCheck::Unreadable))?;
        match artifacts.symlink_metadata(&a.build_id) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(FileCheck::Changed), // a link or a file in its place
            Err(e) => return Err(gone_or(e, FileCheck::Unreadable)),
        }
        let dir = artifacts
            .open_dir_nofollow(&a.build_id)
            .map_err(|e| gone_or(e, FileCheck::Unreadable))?;
        match dir.symlink_metadata(name) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Err(FileCheck::Changed),
            Err(e) => return Err(gone_or(e, FileCheck::Unreadable)),
        }
        dir.open_with(name, &read_opts())
            .map_err(|e| gone_or(e, FileCheck::Unreadable))
    }

    fn remove_entry(dir: &Dir, name: &str) {
        match dir.symlink_metadata(name) {
            Ok(m) if m.is_dir() => {
                let _ = dir.remove_dir_all(name);
            }
            Ok(_) => {
                let _ = dir.remove_file(name);
            }
            Err(_) => {}
        }
    }
}

impl ArtifactFiles for ArtifactStore {
    fn publish(
        &self,
        job: &BuildJob,
        snapshot: &PreparedSnapshot,
    ) -> Result<PublishedFiles, PublishError> {
        let project = &job.plan.project_id;
        let build_id = job.build_id.as_str();
        self.cache
            .artifact_dir(project, build_id)
            .map_err(|e| PublishError::Io(e.to_string()))?;
        let stem = Path::new(&snapshot.root_rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| PublishError::Invalid("noJobName".into()))?;
        let pdf_name = format!("{stem}.pdf");
        let out = Dir::open_ambient_dir(&snapshot.out_dir, cap_std::ambient_authority())
            .map_err(publish_io("open output directory"))?;
        let mut pdf = match out.open_with(&pdf_name, &read_opts()) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(PublishError::Invalid("noPdf".into()));
            }
            Err(e) => return Err(publish_io("open PDF")(e)),
        };
        if !pdf.metadata().is_ok_and(|m| m.is_file()) {
            return Err(PublishError::Invalid("noPdf".into()));
        }
        // The output directory persists between Builds and the runner keeps
        // the SyncTeX file (M4-03), so one left by an earlier run must not be
        // paired with this PDF: only a SyncTeX file written by the run that
        // made what it describes counts. That is the PDF, or for XeLaTeX the
        // `.xdv` that xdvipdfmx turned into it (a rerun of only xdvipdfmx
        // keeps a matching `.xdv` + SyncTeX pair). Otherwise `hasSyncTex: false`.
        let mtime = |n: &str| {
            out.symlink_metadata(n)
                .ok()
                .filter(|m| m.is_file())
                .and_then(|m| m.modified().ok())
                .map(cap_std::time::SystemTime::into_std)
        };
        let reference = (job.plan.engine == domain::magic::Engine::Xelatex)
            .then(|| mtime(&format!("{stem}.xdv")))
            .flatten()
            .or_else(|| {
                pdf.metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .map(cap_std::time::SystemTime::into_std)
            });
        let synctex = [format!("{stem}.synctex.gz"), format!("{stem}.synctex")]
            .into_iter()
            .find(|n| match (mtime(n), reference) {
                (Some(s), Some(r)) => s + SYNCTEX_TICK >= r,
                _ => false,
            });

        let artifacts = self
            .artifacts(project, true)
            .map_err(publish_io("open artifacts"))?;
        let tmp = format!("{TMP_PREFIX}{}-{build_id}", std::process::id());
        Self::remove_entry(&artifacts, &tmp);
        artifacts
            .create_dir(&tmp)
            .map_err(publish_io("create temp directory"))?;
        let mut fill = || -> Result<PublishedFiles, PublishError> {
            let t = artifacts
                .open_dir_nofollow(&tmp)
                .map_err(publish_io("open temp directory"))?;
            let (sha, len) =
                copy_hashed(&mut pdf, &t, &pdf_name).map_err(publish_io("copy PDF"))?;
            // The copy is what becomes the Artifact: validate it, not the source.
            let mut copy = t
                .open_with(&pdf_name, &read_opts())
                .map_err(publish_io("reopen PDF"))?;
            check_pdf(&mut copy, len).map_err(|d| PublishError::Invalid(d.as_str().into()))?;
            if let Some(name) = &synctex {
                let mut f = out
                    .open_with(name, &read_opts())
                    .map_err(publish_io("open SyncTeX"))?;
                copy_hashed(&mut f, &t, name).map_err(publish_io("copy SyncTeX"))?;
            }
            let manifest = artifacts
                .open_dir_nofollow(build_id)
                .and_then(|d| d.read(MANIFEST_FILE))
                .map_err(publish_io("read manifest"))?;
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true).follow(FollowSymlinks::No);
            t.open_with(MANIFEST_FILE, &opts)
                .and_then(|mut f| f.write_all(&manifest).and_then(|()| f.sync_all()))
                .map_err(publish_io("copy manifest"))?;
            Ok(PublishedFiles {
                pdf_key: format!("artifacts/{build_id}/{pdf_name}"),
                synctex_key: synctex
                    .as_ref()
                    .map(|n| format!("artifacts/{build_id}/{n}")),
                pdf_sha256: sha,
                byte_length: len,
            })
        };
        let swap = |published: PublishedFiles| -> Result<PublishedFiles, PublishError> {
            // `artifacts/<buildId>/` holds only the manifest written while
            // preparing, now copied: replace it with the complete directory.
            Self::remove_entry(&artifacts, build_id);
            artifacts
                .rename(&tmp, &artifacts, build_id)
                .map_err(publish_io("rename Artifact directory"))?;
            Ok(published)
        };
        let r = fill().and_then(swap);
        if r.is_err() {
            Self::remove_entry(&artifacts, &tmp);
        }
        r
    }

    fn check(&self, a: &ArtifactRecord) -> FileCheck {
        let mut f = match self.probe(a, &a.pdf_key) {
            Ok(f) => f,
            Err(c) => return c,
        };
        match f.metadata() {
            Ok(m) if m.len() != a.byte_length => return FileCheck::Changed,
            Ok(_) => {}
            Err(_) => return FileCheck::Unreadable,
        }
        match sha256_of(&mut f) {
            Ok(h) if h != a.pdf_sha256 => return FileCheck::Changed,
            Ok(_) => {}
            Err(_) => return FileCheck::Unreadable,
        }
        match a.synctex_key.as_deref().map(|k| self.probe(a, k)) {
            None | Some(Ok(_)) => FileCheck::Ok,
            Some(Err(FileCheck::Gone)) => FileCheck::SyncTexMissing,
            Some(Err(c)) => c,
        }
    }

    fn read_pdf(&self, a: &ArtifactRecord, begin: u64, end: u64) -> Result<Vec<u8>, AppErrorKind> {
        let end = end.min(a.byte_length);
        if begin >= end {
            return Err(AppErrorKind::InvalidArgument {
                field: "begin",
                reason: format!("the range must lie within 0..{}", a.byte_length),
            });
        }
        if end - begin > MAX_RANGE {
            return Err(AppErrorKind::InvalidArgument {
                field: "end",
                reason: format!("at most {MAX_RANGE} bytes per call"),
            });
        }
        let mut f = self
            .open_key(a, &a.pdf_key)
            .map_err(io_kind("open Artifact"))?;
        if f.metadata().map_err(io_kind("open Artifact"))?.len() != a.byte_length {
            return Err(AppErrorKind::Io {
                operation: "read Artifact",
                message: "the Artifact changed on disk".into(),
            });
        }
        let mut buf = vec![0u8; usize::try_from(end - begin).unwrap_or(0)];
        f.seek(SeekFrom::Start(begin))
            .and_then(|_| f.read_exact(&mut buf))
            .map_err(io_kind("read Artifact"))?;
        Ok(buf)
    }

    fn manifest(&self, a: &ArtifactRecord) -> Result<BuildManifest, AppErrorKind> {
        let key = format!("artifacts/{}/{MANIFEST_FILE}", a.build_id);
        let mut f = self.open_key(a, &key).map_err(io_kind("open manifest"))?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes)
            .map_err(io_kind("read manifest"))?;
        let m = crate::snapshot::parse_manifest(&bytes).map_err(|e| AppErrorKind::Io {
            operation: "read manifest",
            message: e.to_string(),
        })?;
        if m.build_id != a.build_id || m.project_id != a.project_id {
            return Err(AppErrorKind::Io {
                operation: "read manifest",
                message: "the manifest belongs to another Build".into(),
            });
        }
        Ok(m)
    }

    fn remove(&self, project: &ProjectId, build_id: &str) {
        if self.cache.artifact_dir(project, build_id).is_err() {
            return;
        }
        let Ok(artifacts) = self.artifacts(project, false) else {
            return;
        };
        Self::remove_entry(&artifacts, build_id);
        Self::remove_entry(
            &artifacts,
            &format!("{TMP_PREFIX}{}-{build_id}", std::process::id()),
        );
    }
}

/// The largest PDF whose page boxes are read (`artifact_page_boxes`); the
/// viewer opens at most 100 MiB (TRD §6).
pub const MAX_PAGE_BOX_PDF: u64 = 100 * 1024 * 1024;
/// Bounds on reading a SyncTeX file's `Input:` names: decompressed bytes
/// (past it the names are not used at all), bytes per line (a longer line is
/// skipped, never buffered), names.
pub const MAX_SYNCTEX_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_SYNCTEX_LINE: usize = 4096;
const MAX_INPUTS: usize = 100_000;

/// A missing file of an Artifact means the Artifact is gone.
fn gone_or(operation: &'static str) -> impl Fn(std::io::Error) -> AppErrorKind {
    move |e| match e.kind() {
        std::io::ErrorKind::NotFound => AppErrorKind::NotFound { what: "artifact" },
        _ => io_kind(operation)(e),
    }
}

impl ArtifactStore {
    /// The whole PDF of an Artifact (page boxes), through its recorded key,
    /// with the recorded length. Blocking.
    pub fn read_whole_pdf(&self, a: &ArtifactRecord) -> Result<Vec<u8>, AppErrorKind> {
        if a.byte_length > MAX_PAGE_BOX_PDF {
            return Err(AppErrorKind::InvalidArgument {
                field: "artifactId",
                reason: format!("the PDF is larger than {MAX_PAGE_BOX_PDF} bytes"),
            });
        }
        let changed = || AppErrorKind::Io {
            operation: "read Artifact",
            message: "the Artifact changed on disk".into(),
        };
        let f = self
            .open_key(a, &a.pdf_key)
            .map_err(gone_or("open Artifact"))?;
        if f.metadata().map_err(io_kind("open Artifact"))?.len() != a.byte_length {
            return Err(changed());
        }
        // Never more than the recorded length (plus one byte to see growth).
        let mut buf = Vec::with_capacity(usize::try_from(a.byte_length).unwrap_or(0));
        f.take(a.byte_length + 1)
            .read_to_end(&mut buf)
            .map_err(io_kind("read Artifact"))?;
        if buf.len() as u64 != a.byte_length {
            return Err(changed());
        }
        Ok(buf)
    }

    /// The absolute path of a file of the Artifact's own directory, named by
    /// one of its keys, once it is checked to be a regular file reached
    /// without links.
    fn located(&self, a: &ArtifactRecord, key: &str) -> Result<PathBuf, FileCheck> {
        self.probe(a, key)?;
        let name = key_name(key, &a.build_id).ok_or(FileCheck::Changed)?;
        let dir = self
            .cache
            .artifact_dir(&a.project_id, &a.build_id)
            .map_err(|_| FileCheck::Changed)?;
        Ok(dir.join(name))
    }
}

/// SyncTeX's view of an Artifact (M5-03): the files the CLI is given, the
/// snapshot root TeX's names start with, the names TeX recorded.
impl SyncTexFiles for ArtifactStore {
    fn locate(&self, a: &ArtifactRecord) -> Result<LocatedArtifact, AppErrorKind> {
        let fail = |what: &'static str| {
            move |c: FileCheck| match c {
                FileCheck::Gone if what == "synctex" => AppErrorKind::NotFound { what },
                // The PDF (or the Artifact's directory) is gone: so is the Artifact.
                FileCheck::Gone => AppErrorKind::NotFound { what: "artifact" },
                c => AppErrorKind::Io {
                    operation: "locate Artifact",
                    message: format!("{what}: {c:?}"),
                },
            }
        };
        let pdf = self.located(a, &a.pdf_key).map_err(fail("pdf"))?;
        let key = a
            .synctex_key
            .as_deref()
            .ok_or(AppErrorKind::NotFound { what: "synctex" })?;
        let synctex = self.located(a, key).map_err(fail("synctex"))?;
        // The CLI finds the SyncTeX file next to the PDF by its stem.
        let stem = pdf.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let name = synctex
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if stem.is_empty()
            || (name != format!("{stem}.synctex.gz") && name != format!("{stem}.synctex"))
        {
            return Err(AppErrorKind::Io {
                operation: "locate Artifact",
                message: "the SyncTeX file does not belong to the PDF".into(),
            });
        }
        let dir = pdf
            .parent()
            .filter(|d| d.is_absolute())
            .ok_or_else(|| AppErrorKind::Internal {
                message: "the cache directory is not absolute".into(),
            })?
            .to_path_buf();
        Ok(LocatedArtifact { dir, pdf })
    }

    fn snapshot_roots(&self, m: &BuildManifest) -> Result<Vec<PathBuf>, AppErrorKind> {
        let main = self.cache.main_dir(&m.project_id, &m.main_key)?;
        if m.snapshot_root_key != format!("main/{}/src", m.main_key) {
            return Err(AppErrorKind::Io {
                operation: "read manifest",
                message: "unexpected snapshotRootKey".into(),
            });
        }
        let mut roots = vec![main.join("src")];
        // TeX records its working directory as the system resolves it
        // (`/private/var/…` for `/var/…` on macOS).
        if let Ok(p) = self.cache.project_dir(&m.project_id).canonicalize() {
            roots.push(p.join("main").join(&m.main_key).join("src"));
        }
        roots.dedup();
        Ok(roots)
    }

    /// `Input:<tag>:<name>` lines anywhere in the file (TeX writes one when
    /// it opens a file, also after `Content:`), in order and once each. The
    /// decompressed size is capped ([`MAX_SYNCTEX_BYTES`]: past it this
    /// fails, and the caller falls back to snapshot paths) and a line longer
    /// than [`MAX_SYNCTEX_LINE`] is skipped without being buffered.
    fn inputs(&self, a: &ArtifactRecord) -> Result<Vec<String>, AppErrorKind> {
        use std::io::BufRead;
        let key = a
            .synctex_key
            .as_deref()
            .ok_or(AppErrorKind::NotFound { what: "synctex" })?;
        let f = self.open_key(a, key).map_err(gone_or("open SyncTeX"))?;
        let raw: Box<dyn Read> = if key.ends_with(".gz") {
            Box::new(flate2::read::MultiGzDecoder::new(f))
        } else {
            Box::new(f)
        };
        let mut r = std::io::BufReader::new(raw);
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut line: Vec<u8> = Vec::with_capacity(256);
        let mut too_long = false;
        let mut total = 0u64;
        let mut take = |line: &[u8], out: &mut Vec<String>| {
            let Some(rest) = line.strip_prefix(b"Input:") else {
                return;
            };
            let Some(colon) = rest.iter().position(|b| *b == b':') else {
                return;
            };
            let name = &rest[colon + 1..];
            let name = name.strip_suffix(b"\n").unwrap_or(name);
            let name = name.strip_suffix(b"\r").unwrap_or(name);
            if let Ok(s) = std::str::from_utf8(name)
                && !s.is_empty()
                && out.len() < MAX_INPUTS
                && seen.insert(s.to_owned())
            {
                out.push(s.to_owned());
            }
        };
        loop {
            let buf = r.fill_buf().map_err(io_kind("read SyncTeX"))?;
            if buf.is_empty() {
                if !too_long {
                    take(&line, &mut out);
                }
                break;
            }
            let (n, ends) = match buf.iter().position(|b| *b == b'\n') {
                Some(i) => (i + 1, true),
                None => (buf.len(), false),
            };
            total += n as u64;
            if total > MAX_SYNCTEX_BYTES {
                return Err(AppErrorKind::Io {
                    operation: "read SyncTeX",
                    message: format!("more than {MAX_SYNCTEX_BYTES} bytes decompressed"),
                });
            }
            if !too_long {
                if line.len() + n > MAX_SYNCTEX_LINE {
                    too_long = true;
                    line.clear();
                } else {
                    line.extend_from_slice(&buf[..n]);
                }
            }
            r.consume(n);
            if ends {
                if !too_long {
                    take(&line, &mut out);
                }
                line.clear();
                too_long = false;
            }
        }
        Ok(out)
    }
}

/// The Artifact lifecycle as the app wires it: files, rows, the Project
/// scanner (Stale) and the cache sweep.
pub struct Artifacts {
    files: Arc<ArtifactStore>,
    repo: Arc<dyn ArtifactRepository>,
    scanner: Arc<dyn ProjectScanner>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdGenerator>,
    cache: CacheManager,
    policy: SweepPolicy,
    /// The workspace operation lock (shared with the snapshot store): the
    /// sweep never runs while a Build prepares its snapshot and manifest.
    locks: Arc<OperationLocks>,
}

impl Artifacts {
    pub fn new(
        cache_root: PathBuf,
        repo: Arc<dyn ArtifactRepository>,
        scanner: Arc<dyn ProjectScanner>,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdGenerator>,
    ) -> Self {
        Self {
            files: Arc::new(ArtifactStore::new(cache_root.clone())),
            repo,
            scanner,
            clock,
            ids,
            cache: CacheManager::new(cache_root),
            policy: SweepPolicy::default(),
            locks: Arc::default(),
        }
    }

    /// Shares the snapshot store's per-Project operation lock.
    pub fn with_locks(mut self, locks: Arc<OperationLocks>) -> Self {
        self.locks = locks;
        self
    }

    pub fn with_policy(mut self, policy: SweepPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub fn files(&self) -> &ArtifactStore {
        &self.files
    }

    /// The Project scanner behind Stale (SyncTeX's per-file guard uses it too).
    pub fn scanner(&self) -> &dyn ProjectScanner {
        self.scanner.as_ref()
    }

    pub fn repo(&self) -> &dyn ArtifactRepository {
        self.repo.as_ref()
    }

    pub fn get(
        &self,
        project: &ProjectId,
        artifact_id: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind> {
        self.repo.get(project, artifact_id)
    }

    pub fn by_build(
        &self,
        project: &ProjectId,
        build_id: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind> {
        self.repo.by_build(project, build_id)
    }

    /// Discards the Project's un-acked candidates (its Workspace closed or
    /// another Project opened): never promoted. Returns their Build ids.
    pub fn discard_candidates(&self, project: &ProjectId) -> Result<Vec<String>, AppErrorKind> {
        uc::discard_candidates(
            self.repo.as_ref(),
            self.files.as_ref(),
            project,
            None,
            &self.clock.now_utc(),
        )
    }

    /// The Last Good Artifact and the un-acked candidate of a Main Document.
    pub fn current(
        &self,
        project: &ProjectId,
        root_tex: &str,
    ) -> Result<(Option<ArtifactRecord>, Option<ArtifactRecord>), AppErrorKind> {
        Ok((
            self.repo.last_good(project, root_tex)?,
            self.repo.candidate(project, root_tex)?,
        ))
    }

    /// `artifact_ack` (see [`application::artifact::ack`]). Blocking.
    pub fn ack(
        &self,
        project: &ProjectId,
        artifact_id: &str,
        verdict: Verdict,
    ) -> Result<AckOutcome, AckError> {
        uc::ack(
            self.repo.as_ref(),
            self.files.as_ref(),
            project,
            artifact_id,
            verdict,
            &self.clock.now_utc(),
        )
    }

    /// Whether the Project Folder no longer matches the Artifact's manifest. Blocking.
    pub fn stale(&self, a: &ArtifactRecord, root: &Path) -> bool {
        uc::stale(self.files.as_ref(), self.scanner.as_ref(), a, root)
    }

    pub fn read_pdf(
        &self,
        a: &ArtifactRecord,
        begin: u64,
        end: u64,
    ) -> Result<Vec<u8>, AppErrorKind> {
        self.files.read_pdf(a, begin, end)
    }

    /// Sweeps the Project's Artifacts (TRD §5): every Last Good Artifact,
    /// un-acked candidates, Builds in flight and `open` (Build ids of
    /// Artifacts a viewer holds) are kept; then the most recent up to the
    /// policy and the quota. Never deletes outside the cache. It runs under
    /// the Project's operation lock (no snapshot is prepared meanwhile) and
    /// asks the database again before each deletion, so a Workspace reopened
    /// meanwhile never loses a new Build's directory. A deletion that fails
    /// is logged and the sweep goes on.
    pub fn sweep(
        &self,
        project: &ProjectId,
        open: &HashSet<String>,
    ) -> Result<SweepReport, AppErrorKind> {
        let _guard = self.locks.acquire(project.as_str(), &Cancel::default());
        let mut protected: HashSet<String> =
            self.repo.protected_builds(project)?.into_iter().collect();
        protected.extend(open.iter().cloned());
        let now_protected = |name: &str| {
            // Unknown counts as protected: never delete on a failed lookup.
            self.repo
                .protected_builds(project)
                .map_or(true, |p| p.iter().any(|b| b == name))
        };
        let report = self
            .cache
            .sweep_with(project, self.policy, &protected, &now_protected)?;
        for e in &report.errors {
            eprintln!("artifact: could not delete a cache directory: {e}");
        }
        Ok(report)
    }

    /// The Workspace closed (its un-acked candidates were already discarded,
    /// [`Artifacts::discard_candidates`]): drops candidates whose Build was
    /// recorded canceled after they were published, then sweeps.
    pub fn close(
        &self,
        project: &ProjectId,
        open: &HashSet<String>,
    ) -> Result<SweepReport, AppErrorKind> {
        // A candidate whose Build was recorded canceled after it was published.
        for (p, b) in self.repo.drop_unvalidated(Some(project))? {
            self.files.remove(&p, &b);
        }
        self.sweep(project, open)
    }

    /// Startup, after `mark_interrupted` (BACKEND_SCHEMA §6): drops
    /// candidates that were never validated, re-validates every Last Good
    /// Artifact (a missing or changed PDF drops the pointer), then sweeps
    /// each Project. Never rebuilds anything.
    pub fn startup(&self, projects: &[ProjectId]) -> Result<uc::Recovery, AppErrorKind> {
        let r = uc::recover(self.repo.as_ref(), self.files.as_ref())?;
        for p in projects {
            if let Err(e) = self.sweep(p, &HashSet::new()) {
                eprintln!("startup: cache sweep failed for a project: {e}");
            }
        }
        Ok(r)
    }
}

impl CandidatePublisher for Artifacts {
    fn publish(&self, job: &BuildJob, snapshot: &PreparedSnapshot) -> Result<(), PublishError> {
        uc::publish_candidate(
            self.files.as_ref(),
            self.repo.as_ref(),
            self.ids.new_id(),
            &self.clock.now_utc(),
            job,
            snapshot,
        )
    }

    fn discard(&self, project: &ProjectId, build_id: &str) {
        if let Err(e) = uc::discard_candidates(
            self.repo.as_ref(),
            self.files.as_ref(),
            project,
            Some(build_id),
            &self.clock.now_utc(),
        ) {
            eprintln!("build: could not discard a candidate: {e}");
        }
    }
}

mod export;

#[cfg(test)]
mod tests;
