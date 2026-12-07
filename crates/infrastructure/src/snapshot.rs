//! Persistent incremental snapshot per Main Document (FR-06, ADR-0012, TRD §5),
//! ported from the M0-03 spike onto capability handles.
//!
//! ```text
//! <appCache>/projects/<projectId>/main/<mainKey>/snapshot.json              sync state (internal)
//! <appCache>/projects/<projectId>/main/<mainKey>/output-mode.json           engine + shell-escape of the outputs
//! <appCache>/projects/<projectId>/main/<mainKey>/src/                       the frozen copy
//! <appCache>/projects/<projectId>/main/<mainKey>/src/<main dir>/_latex-editor-out/   auxiliaries
//! <appCache>/projects/<projectId>/artifacts/<buildId>/manifest.json         what the Build compiled
//! ```
//!
//! The Project Folder is read through `ProjectFs`'s root handle without
//! following symlinks; the snapshot is written only through handles opened in
//! the Project's cache directory, so nothing outside the cache is written. A
//! sync hashes every source file, removes from `src` whatever the Project no
//! longer has (and anything a Build left outside the output directory), copies
//! only files whose content changed (verifying the hash of the bytes copied),
//! then hashes the Project again: if it changed meanwhile the sync runs once
//! more, and a second change is `SourceChanged`. The output directory is never
//! copied into or deleted from, except by "Clean and rebuild".

use crate::cache::CacheManager;
use crate::project_fs::{FsError, ProjectFs};
use crate::watcher::is_temp_name;
use application::artifact::ProjectScanner;
use application::error::AppErrorKind;
use application::ports::{
    BuildJob, BuildManifest, Cancel, MANIFEST_SCHEMA_VERSION, ManifestEntry, PreparedSnapshot,
    SnapshotError, SnapshotLimit, Snapshotter, SyncStats, ToolVersions,
};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, File, OpenOptions};
use domain::ids::ProjectId;
use domain::magic::Engine;
use domain::trust::ShellEscape;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// The persistent output directory, next to the Main Document in the snapshot.
pub const OUT_DIR: &str = "_latex-editor-out";
const STATE_FILE: &str = "snapshot.json";
/// The engine and shell-escape mode the output directory was last built with
/// (outside `src`, so TeX can't write it under `openout_any=p`).
const OUTPUT_MODE_FILE: &str = "output-mode.json";
const MANIFEST_FILE: &str = "manifest.json";

/// Directories never copied, at any depth: VCS internals, our output
/// directory and package caches (ADR-0012).
pub const EXCLUDED_DIRS: &[&str] = &[".git", ".hg", ".svn", OUT_DIR, "node_modules"];
/// OS metadata files never copied. Our own atomic-save temp files are skipped too.
pub const EXCLUDED_FILES: &[&str] = &[".DS_Store", "Thumbs.db", "desktop.ini"];

/// Prefix of the snapshot's own temp copies: fixed length, so a long file
/// name never pushes the temp name past the file system's name limit.
const SNAP_TMP_PREFIX: &str = ".le-snap-";
/// mtime granularity assumed when trusting size + mtime in the verify pass:
/// files modified this recently before the pass started are hashed again
/// (coarse-mtime volumes such as FAT, SMB or HFS+ record whole seconds).
const COARSE_MTIME_NS: u64 = 2_000_000_000;

const CHUNK: usize = 64 * 1024;
/// Cancellation is checked between files and every this many chunks (1 MiB).
const CHUNKS_PER_CHECK: usize = 16;

static TMP: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_files: u64,
    pub max_bytes: u64,
}

impl Default for Limits {
    /// TRD §5: 10,000 files / 512 MiB.
    fn default() -> Self {
        Self {
            max_files: 10_000,
            max_bytes: 512 * 1024 * 1024,
        }
    }
}

/// The stable cache key of a Main Document: a readable stem plus a hash of its
/// Project-relative path, one path component (`[A-Za-z0-9_-]`).
pub fn main_key(main_document: &str) -> String {
    let file = main_document.rsplit('/').next().unwrap_or(main_document);
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let readable: String = stem
        .chars()
        .take(32)
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let hash = hex(&Sha256::digest(main_document.as_bytes()));
    format!("{readable}-{}", &hash[..24])
}

/// The output directory relative to the snapshot root.
pub fn out_rel(main_document: &str) -> String {
    match main_document.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{OUT_DIR}"),
        None => OUT_DIR.to_owned(),
    }
}

/// A name that is (any letter case of) the output directory: never copied,
/// whatever its type, because it would land in the real output directory on a
/// case-insensitive cache volume.
fn is_out_dir_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(OUT_DIR)
}

fn is_excluded_dir(name: &str) -> bool {
    EXCLUDED_DIRS.iter().any(|d| d.eq_ignore_ascii_case(name))
}

fn is_excluded_file(name: &str) -> bool {
    EXCLUDED_FILES.iter().any(|f| f.eq_ignore_ascii_case(name))
        || is_temp_name(name)
        || name.starts_with(SNAP_TMP_PREFIX)
}

fn now_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
}

/// Two scanned paths (or directories on them) that a case-insensitive cache
/// volume would store as one: the first pair found.
fn find_collision<'a>(paths: impl IntoIterator<Item = &'a str>) -> Option<(String, String)> {
    let mut seen: HashMap<String, &'a str> = HashMap::new();
    for p in paths {
        let ends = p
            .char_indices()
            .filter(|(_, c)| *c == '/')
            .map(|(i, _)| i)
            .chain([p.len()]);
        for end in ends {
            let prefix = &p[..end];
            match seen.entry(prefix.to_lowercase()) {
                std::collections::hash_map::Entry::Occupied(o) if *o.get() != prefix => {
                    return Some(((*o.get()).to_owned(), prefix.to_owned()));
                }
                std::collections::hash_map::Entry::Occupied(_) => {}
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(prefix);
                }
            }
        }
    }
    None
}

/// The Main Document as it is spelled in the directory listings. A lookup by
/// another spelling (NFC for a file stored NFD, another letter case on a
/// case-insensitive volume) finds the same file; the scan reports listed
/// names, so the listed spelling is what the snapshot, its key and the
/// manifest use. `None` if it is not a regular file reached without links.
fn listed_spelling(root: &Dir, rel: &str) -> Option<String> {
    let comps: Vec<&str> = rel.split('/').collect();
    let mut dir = root.try_clone().ok()?;
    let mut out = Vec::with_capacity(comps.len());
    for (i, c) in comps.iter().enumerate() {
        let last = i + 1 == comps.len();
        let m = dir.symlink_metadata(c).ok()?;
        if m.file_type().is_symlink() || (last && !m.is_file()) || (!last && !m.is_dir()) {
            return None;
        }
        let name = listed_name(&dir, c, &m)?;
        if !last {
            dir = dir.open_dir_nofollow(&name).ok()?;
        }
        out.push(name);
    }
    Some(out.join("/"))
}

#[cfg(unix)]
fn listed_name(dir: &Dir, c: &str, m: &cap_std::fs::Metadata) -> Option<String> {
    use cap_std::fs::MetadataExt;
    let want = (m.dev(), m.ino());
    let mut found = None;
    for e in dir.entries().ok()?.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name == c {
            return Some(name);
        }
        if found.is_none() && e.metadata().is_ok_and(|em| (em.dev(), em.ino()) == want) {
            found = Some(name);
        }
    }
    found
}

#[cfg(not(unix))]
fn listed_name(_: &Dir, c: &str, _: &cap_std::fs::Metadata) -> Option<String> {
    Some(c.to_owned())
}

/// Scanned paths (and their directories) that the snapshot stores as one
/// entry: the cache volume folded them (normalization, or a case folding the
/// pre-check did not foresee).
#[cfg(unix)]
fn folded_in_snapshot(src: &Dir, scanned: &[Scanned]) -> Option<(String, String)> {
    use cap_std::fs::MetadataExt;
    let mut paths: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for e in scanned {
        let mut rest = e.path.as_str();
        paths.insert(rest);
        while let Some((parent, _)) = rest.rsplit_once('/') {
            paths.insert(parent);
            rest = parent;
        }
    }
    let mut seen: HashMap<(u64, u64), &str> = HashMap::new();
    for p in paths {
        let Ok(m) = src.symlink_metadata(p) else {
            continue;
        };
        if let Some(other) = seen.insert((m.dev(), m.ino()), p) {
            return Some((other.to_owned(), p.to_owned()));
        }
    }
    None
}

#[cfg(not(unix))]
fn folded_in_snapshot(_: &Dir, _: &[Scanned]) -> Option<(String, String)> {
    None
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The workspace operation lock (TRD §2): serializes snapshot preparation and
/// "Clean and rebuild" per Project. It is held only while preparing, never
/// while compiling.
#[derive(Default)]
pub struct OperationLocks {
    held: Mutex<HashSet<String>>,
    freed: Condvar,
}

/// Releases the lock when dropped.
pub struct OperationGuard<'a> {
    locks: &'a OperationLocks,
    key: String,
}

impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        let mut held = self.locks.held.lock().unwrap_or_else(|p| p.into_inner());
        held.remove(&self.key);
        self.locks.freed.notify_all();
    }
}

impl OperationLocks {
    /// Waits for the Project's lock; `None` if canceled while waiting.
    pub fn acquire(&self, key: &str, cancel: &Cancel) -> Option<OperationGuard<'_>> {
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if cancel.is_cancelled() {
                return None;
            }
            if held.insert(key.to_owned()) {
                return Some(OperationGuard {
                    locks: self,
                    key: key.to_owned(),
                });
            }
            held = self
                .freed
                .wait_timeout(held, Duration::from_millis(20))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    pub fn is_held(&self, key: &str) -> bool {
        self.held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(key)
    }
}

/// A source file as hashed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Scanned {
    path: String,
    size: u64,
    mtime_ns: Option<u64>,
    sha256: String,
}

/// What the snapshot holds for one path (`snapshot.json`): the content hash
/// and the snapshot file's own size and mtime, so a file a Build rewrote is copied again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Held {
    sha256: String,
    size: u64,
    mtime_ns: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    schema_version: u32,
    main_document: String,
    files: BTreeMap<String, Held>,
}

/// Why one sync pass stopped.
enum Stop {
    /// The Project changed during the pass: run it again (once).
    Changed(String),
    Fail(SnapshotError),
}

impl From<SnapshotError> for Stop {
    fn from(e: SnapshotError) -> Self {
        Self::Fail(e)
    }
}

fn io(operation: &'static str) -> impl Fn(std::io::Error) -> SnapshotError {
    move |e| SnapshotError::Io {
        operation,
        message: e.kind().to_string(),
    }
}

fn cache_err(e: AppErrorKind) -> SnapshotError {
    SnapshotError::Io {
        operation: "cache directory",
        message: e.to_string(),
    }
}

fn mtime_ns(m: &cap_std::fs::Metadata) -> Option<u64> {
    let t = m.modified().ok()?.into_std();
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(d.as_nanos()).ok()
}

fn read_opts() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.read(true).follow(FollowSymlinks::No);
    // A file swapped for a FIFO between listing and opening must not block the open.
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NONBLOCK);
    }
    o
}

fn split(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

fn open_parent(root: &Dir, parent: &str) -> std::io::Result<Dir> {
    if parent.is_empty() {
        root.try_clone()
    } else {
        root.open_dir_nofollow(parent)
    }
}

/// Hashes what can be read from `f`; `None` when canceled.
fn hash_file(f: &mut File, cancel: &Cancel) -> std::io::Result<Option<(String, u64)>> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    let mut chunks = 0usize;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
        chunks += 1;
        if chunks.is_multiple_of(CHUNKS_PER_CHECK) && cancel.is_cancelled() {
            return Ok(None);
        }
    }
    Ok(Some((hex(&h.finalize()), total)))
}

#[cfg(test)]
pub(crate) type Hook = Arc<dyn Fn(&str) + Send + Sync>;

/// The snapshot store (application port [`Snapshotter`]).
pub struct SnapshotStore {
    cache: CacheManager,
    cache_root: PathBuf,
    locks: Arc<OperationLocks>,
    limits: Limits,
    /// The last Stale scan per Project (M4-05): size + mtime vouch for a hash.
    /// Each entry keeps the time its scan started: a hash is reused only for a
    /// file whose mtime is older than that by more than a coarse mtime tick.
    scans: Mutex<HashMap<String, (Vec<Scanned>, u64)>>,
    /// Called right before each file is copied (tests: mutate or cancel mid-copy).
    #[cfg(test)]
    pub(crate) before_copy: Mutex<Option<Hook>>,
}

impl SnapshotStore {
    pub fn new(cache_root: PathBuf, locks: Arc<OperationLocks>) -> Self {
        Self {
            cache: CacheManager::new(cache_root.clone()),
            cache_root,
            locks,
            limits: Limits::default(),
            scans: Mutex::default(),
            #[cfg(test)]
            before_copy: Mutex::new(None),
        }
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    pub fn locks(&self) -> &Arc<OperationLocks> {
        &self.locks
    }

    /// `…/main/<mainKey>` of a Main Document.
    pub fn main_dir(
        &self,
        project: &ProjectId,
        main_document: &str,
    ) -> Result<PathBuf, SnapshotError> {
        self.cache
            .main_dir(project, &main_key(main_document))
            .map_err(cache_err)
    }

    /// The Project's cache directory as a handle; everything is written through it.
    fn project_cache(&self, project: &ProjectId) -> Result<Dir, SnapshotError> {
        let dir = self.cache.project_dir(project);
        std::fs::create_dir_all(&dir).map_err(io("create cache directory"))?;
        Dir::open_ambient_dir(&dir, cap_std::ambient_authority())
            .map_err(io("open cache directory"))
    }

    /// "Clean and rebuild" outside a Build: empties only the output directory
    /// of the Main Document's snapshot, under the operation lock. False when
    /// there is no snapshot yet.
    pub fn clean(
        &self,
        project: &ProjectId,
        project_root: &Path,
        main_document: &str,
        cancel: &Cancel,
    ) -> Result<bool, SnapshotError> {
        domain::paths::validate(main_document).map_err(|_| SnapshotError::MainDocumentMissing)?;
        let _guard = self
            .locks
            .acquire(project.as_str(), cancel)
            .ok_or(SnapshotError::Canceled)?;
        let listed = ProjectFs::open(project_root)
            .ok()
            .and_then(|fs| listed_spelling(fs.root_dir(), main_document));
        let main_document = listed.as_deref().unwrap_or(main_document);
        let src = format!("main/{}/src", main_key(main_document));
        let pdir = self.project_cache(project)?;
        let src = match pdir.open_dir_nofollow(&src) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(io("open snapshot")(e)),
        };
        empty_out_dir(&src, &out_rel(main_document))?;
        Ok(true)
    }

    fn discard_manifest(&self, project: &ProjectId, build_id: &str) -> Result<(), SnapshotError> {
        self.cache
            .artifact_dir(project, build_id)
            .map_err(cache_err)?;
        let pdir = self.project_cache(project)?;
        let rel = format!("artifacts/{build_id}");
        let dir = match pdir.open_dir_nofollow(&rel) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io("open artifact directory")(e)),
        };
        // An Artifact lives here (PDF, SyncTeX): its manifest is part of it.
        let others = dir
            .entries()
            .map_err(io("list artifact directory"))?
            .flatten()
            .any(|e| e.file_name() != MANIFEST_FILE);
        if others {
            return Ok(());
        }
        match dir.remove_file(MANIFEST_FILE) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io("remove manifest")(e)),
        }
        // Only an empty directory goes: anything else (an Artifact) stays.
        let _ = pdir.remove_dir(&rel);
        Ok(())
    }

    /// Reads back the manifest a Build wrote (validated; never one from the UI).
    pub fn read_manifest(
        &self,
        project: &ProjectId,
        build_id: &str,
    ) -> Result<BuildManifest, SnapshotError> {
        let dir = self
            .cache
            .artifact_dir(project, build_id)
            .map_err(cache_err)?;
        let bytes = std::fs::read(dir.join(MANIFEST_FILE)).map_err(io("read manifest"))?;
        parse_manifest(&bytes)
    }

    /// The cache directory inside the Project Folder, if the user opened a
    /// folder that contains it: never copied (it would copy the snapshot into itself).
    fn cache_inside(&self, project_root: &Path) -> Result<Option<String>, SnapshotError> {
        let Ok(cache) = self.cache_root.canonicalize() else {
            return Ok(None);
        };
        let Ok(rel) = cache.strip_prefix(project_root) else {
            return Ok(None);
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() {
            return Err(SnapshotError::Io {
                operation: "snapshot",
                message: "the Project Folder is the app cache".into(),
            });
        }
        Ok(Some(rel))
    }

    /// Scans the Project: regular files only, hashed. With `previous`, a file
    /// whose size and mtime did not change keeps its hash (the verify pass).
    fn scan(
        &self,
        project: &Dir,
        exclude: Option<&str>,
        cancel: &Cancel,
        previous: Option<(&HashMap<&str, &Scanned>, u64)>,
        skipped: &mut usize,
    ) -> Result<Vec<Scanned>, Stop> {
        let max_entries = self.limits.max_files.saturating_mul(4).saturating_add(64);
        let (mut files, mut bytes, mut visited) = (0u64, 0u64, 0u64);
        let mut out = Vec::new();
        let mut stack = vec![(
            project.try_clone().map_err(io("open project"))?,
            String::new(),
        )];
        while let Some((dir, prefix)) = stack.pop() {
            for e in dir.entries().map_err(io("list project"))? {
                if cancel.is_cancelled() {
                    return Err(SnapshotError::Canceled.into());
                }
                visited += 1;
                if visited > max_entries {
                    return Err(SnapshotError::LimitExceeded(SnapshotLimit::Files(
                        self.limits.max_files,
                    ))
                    .into());
                }
                let e = e.map_err(io("list project"))?;
                let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                    *skipped += 1; // not UTF-8: no Project path can name it
                    continue;
                };
                let rel = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                if is_out_dir_name(&name) {
                    continue; // a file or folder of that name, in any letter case
                }
                let ft = e.file_type().map_err(io("list project"))?;
                if ft.is_dir() {
                    if is_excluded_dir(&name) || exclude == Some(rel.as_str()) {
                        continue;
                    }
                    if domain::paths::validate(&rel).is_err() {
                        *skipped += 1;
                        continue;
                    }
                    match dir.open_dir_nofollow(&name) {
                        Ok(d) => stack.push((d, rel)),
                        Err(_) => *skipped += 1, // replaced by a link or gone meanwhile
                    }
                    continue;
                }
                if !ft.is_file() {
                    *skipped += 1; // symlinks, sockets, FIFOs, devices
                    continue;
                }
                if is_excluded_file(&name) {
                    continue;
                }
                if domain::paths::validate(&rel).is_err() {
                    *skipped += 1;
                    continue;
                }
                let mut f = match dir.open_with(&name, &read_opts()) {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        *skipped += 1; // a link swapped in, or unreadable
                        continue;
                    }
                };
                let meta = f.metadata().map_err(io("read project file"))?;
                if !meta.is_file() {
                    *skipped += 1;
                    continue;
                }
                files += 1;
                bytes = bytes.saturating_add(meta.len());
                if files > self.limits.max_files {
                    return Err(SnapshotError::LimitExceeded(SnapshotLimit::Files(
                        self.limits.max_files,
                    ))
                    .into());
                }
                if bytes > self.limits.max_bytes {
                    return Err(SnapshotError::LimitExceeded(SnapshotLimit::Bytes(
                        self.limits.max_bytes,
                    ))
                    .into());
                }
                let mtime = mtime_ns(&meta);
                // Size + mtime vouch for the hash only when the mtime is older than
                // the pass by more than a coarse mtime tick.
                let known = previous.and_then(|(p, started)| {
                    p.get(rel.as_str()).filter(|p| {
                        mtime.is_some_and(|m| m.saturating_add(COARSE_MTIME_NS) < started)
                            && p.mtime_ns == mtime
                            && p.size == meta.len()
                    })
                });
                let (sha256, size) = match known {
                    Some(p) => (p.sha256.clone(), p.size),
                    None => match hash_file(&mut f, cancel) {
                        Ok(Some(h)) => h,
                        Ok(None) => return Err(SnapshotError::Canceled.into()),
                        Err(_) => {
                            *skipped += 1;
                            continue;
                        }
                    },
                };
                out.push(Scanned {
                    path: rel,
                    size,
                    mtime_ns: mtime,
                    sha256,
                });
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// One pass: scan, prune, copy, save the state, verify.
    #[allow(clippy::too_many_arguments)]
    fn sync_once(
        &self,
        project: &Dir,
        main: &Dir,
        src: &Dir,
        main_document: &str,
        exclude: Option<&str>,
        cancel: &Cancel,
        stats: &mut SyncStats,
    ) -> Result<Vec<Scanned>, Stop> {
        let mut skipped = 0;
        let started = now_ns();
        let scanned = self.scan(project, exclude, cancel, None, &mut skipped)?;
        stats.skipped = skipped;
        if !scanned.iter().any(|e| e.path == main_document) {
            return Err(SnapshotError::MainDocumentMissing.into());
        }
        if let Some((first, second)) = find_collision(scanned.iter().map(|e| e.path.as_str())) {
            return Err(SnapshotError::NameCollision { first, second }.into());
        }
        let out_rel = out_rel(main_document);
        let held = load_state(main, main_document);
        prune(src, &scanned, &out_rel, cancel, &mut stats.deleted)?;

        let mut next: BTreeMap<String, Held> = BTreeMap::new();
        let mut stopped: Option<Stop> = None;
        stats.unchanged = 0;
        for e in &scanned {
            if cancel.is_cancelled() {
                stopped = Some(SnapshotError::Canceled.into());
                break;
            }
            if let Some(h) = held.get(&e.path)
                && h.sha256 == e.sha256
                && holds(src, &e.path, h)
            {
                next.insert(e.path.clone(), h.clone());
                stats.unchanged += 1;
                continue;
            }
            #[cfg(test)]
            if let Some(hook) = self
                .before_copy
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
            {
                hook(&e.path);
            }
            match copy_file(project, src, e, cancel) {
                Ok(h) => {
                    next.insert(e.path.clone(), h);
                    stats.copied += 1;
                }
                Err(s) => {
                    stopped = Some(s);
                    break;
                }
            }
        }
        // Files not reached keep their record while the snapshot still holds
        // those bytes: the state always describes what is in `src`.
        for e in &scanned {
            if !next.contains_key(&e.path)
                && let Some(h) = held.get(&e.path)
                && holds(src, &e.path, h)
            {
                next.insert(e.path.clone(), h.clone());
            }
        }
        if stopped.is_none()
            && let Some((first, second)) = folded_in_snapshot(src, &scanned)
        {
            // One snapshot file stands for both: neither record can be trusted.
            next.retain(|p, _| {
                !(p == &first
                    || p == &second
                    || p.starts_with(&format!("{first}/"))
                    || p.starts_with(&format!("{second}/")))
            });
            stopped = Some(SnapshotError::NameCollision { first, second }.into());
        }
        src.create_dir_all(&out_rel)
            .map_err(io("create output directory"))?;
        save_state(main, main_document, next)?;
        if let Some(s) = stopped {
            return Err(s);
        }

        // Hash the Project again: a change during the pass means the snapshot
        // may mix two versions of the Project.
        let index: HashMap<&str, &Scanned> = scanned.iter().map(|e| (e.path.as_str(), e)).collect();
        let mut ignored = 0;
        let after = self.scan(
            project,
            exclude,
            cancel,
            Some((&index, started)),
            &mut ignored,
        )?;
        if let Some(path) = first_difference(&scanned, &after) {
            return Err(Stop::Changed(path));
        }
        Ok(scanned)
    }
}

/// The first path whose presence or content differs between two scans.
fn first_difference(before: &[Scanned], after: &[Scanned]) -> Option<String> {
    let a: BTreeMap<&str, &str> = before
        .iter()
        .map(|e| (e.path.as_str(), e.sha256.as_str()))
        .collect();
    let b: BTreeMap<&str, &str> = after
        .iter()
        .map(|e| (e.path.as_str(), e.sha256.as_str()))
        .collect();
    a.iter()
        .find(|(p, h)| b.get(*p) != Some(h))
        .map(|(p, _)| (*p).to_owned())
        .or_else(|| {
            b.keys()
                .find(|p| !a.contains_key(*p))
                .map(|p| (*p).to_owned())
        })
}

/// The snapshot still holds the bytes recorded for `rel`.
fn holds(src: &Dir, rel: &str, h: &Held) -> bool {
    src.symlink_metadata(rel)
        .is_ok_and(|m| m.is_file() && m.len() == h.size && mtime_ns(&m) == h.mtime_ns)
}

/// Removes from `src` everything the Project does not have: deleted files,
/// files a Build wrote outside the output directory, links, special files.
/// The output directory itself is never entered.
fn prune(
    src: &Dir,
    scanned: &[Scanned],
    out_rel: &str,
    cancel: &Cancel,
    deleted: &mut usize,
) -> Result<(), Stop> {
    let out_parent = split(out_rel).0;
    let files: HashSet<&str> = scanned.iter().map(|e| e.path.as_str()).collect();
    let mut dirs: HashSet<&str> = HashSet::new();
    for p in scanned.iter().map(|e| e.path.as_str()).chain([out_rel]) {
        let mut rest = p;
        while let Some((parent, _)) = rest.rsplit_once('/') {
            dirs.insert(parent);
            rest = parent;
        }
    }
    let mut stack = vec![(src.try_clone().map_err(io("open snapshot"))?, String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        for e in dir.entries().map_err(io("list snapshot"))? {
            if cancel.is_cancelled() {
                return Err(SnapshotError::Canceled.into());
            }
            let e = e.map_err(io("list snapshot"))?;
            let name = e.file_name();
            let name_str = name.to_string_lossy();
            let rel = if prefix.is_empty() {
                name_str.to_string()
            } else {
                format!("{prefix}/{name_str}")
            };
            let ft = e.file_type().map_err(io("list snapshot"))?;
            if prefix == out_parent && is_out_dir_name(&name_str) {
                if ft.is_dir() {
                    continue; // the output directory: never entered
                }
                // A stale file or link where the output directory must be.
                dir.remove_file(&name).map_err(io("prune snapshot"))?;
                *deleted += 1;
                continue;
            }
            let utf8 = name.to_str().is_some();
            if ft.is_dir() {
                if utf8 && dirs.contains(rel.as_str()) {
                    stack.push((
                        dir.open_dir_nofollow(&name).map_err(io("open snapshot"))?,
                        rel,
                    ));
                } else {
                    dir.remove_dir_all(&name).map_err(io("prune snapshot"))?;
                    *deleted += 1;
                }
            } else if !(utf8 && ft.is_file() && files.contains(rel.as_str())) {
                dir.remove_file(&name).map_err(io("prune snapshot"))?;
                *deleted += 1;
            }
        }
    }
    Ok(())
}

/// Copies one file into the snapshot through a temp file, hashing the bytes as
/// they are copied: a mismatch with the scan means the source changed.
fn copy_file(project: &Dir, src: &Dir, e: &Scanned, cancel: &Cancel) -> Result<Held, Stop> {
    let mut input = match project.open_with(&e.path, &read_opts()) {
        Ok(f) => f,
        Err(_) => return Err(Stop::Changed(e.path.clone())),
    };
    if !input.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Stop::Changed(e.path.clone()));
    }
    let (parent_rel, name) = split(&e.path);
    if !parent_rel.is_empty() {
        src.create_dir_all(parent_rel)
            .map_err(io("create snapshot directory"))?;
    }
    let parent = open_parent(src, parent_rel).map_err(io("open snapshot directory"))?;
    let tmp = format!(
        "{SNAP_TMP_PREFIX}{}-{}",
        std::process::id(),
        TMP.fetch_add(1, Ordering::Relaxed)
    );
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    let mut out = parent
        .open_with(&tmp, &opts)
        .map_err(io("write snapshot"))?;
    let discard = |s: Stop| {
        let _ = parent.remove_file(&tmp);
        Err(s)
    };
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut chunks = 0usize;
    loop {
        let n = match input.read(&mut buf) {
            Ok(n) => n,
            Err(_) => return discard(Stop::Changed(e.path.clone())),
        };
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        if let Err(err) = out.write_all(&buf[..n]) {
            return discard(io("write snapshot")(err).into());
        }
        chunks += 1;
        if chunks.is_multiple_of(CHUNKS_PER_CHECK) && cancel.is_cancelled() {
            return discard(SnapshotError::Canceled.into());
        }
    }
    drop(out);
    let sha256 = hex(&h.finalize());
    if sha256 != e.sha256 {
        return discard(Stop::Changed(e.path.clone()));
    }
    if let Err(err) = parent.rename(&tmp, &parent, name) {
        return discard(io("write snapshot")(err).into());
    }
    let m = parent
        .symlink_metadata(name)
        .map_err(io("write snapshot"))?;
    Ok(Held {
        sha256,
        size: m.len(),
        mtime_ns: mtime_ns(&m),
    })
}

/// The output directory has nothing in it (or doesn't exist yet).
fn dir_is_empty(src: &Dir, out_rel: &str) -> Result<bool, SnapshotError> {
    match src.read_dir(out_rel) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        // Not a directory (a file in its place): emptying it recreates it.
        Err(_) => Ok(false),
    }
}

/// Empties the output directory (recreating it): only auxiliaries live there.
fn empty_out_dir(src: &Dir, out_rel: &str) -> Result<(), SnapshotError> {
    match src.symlink_metadata(out_rel) {
        Ok(m) if m.is_dir() => src.remove_dir_all(out_rel).map_err(io("clean output"))?,
        Ok(_) => src.remove_file(out_rel).map_err(io("clean output"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io("clean output")(e)),
    }
    src.create_dir_all(out_rel).map_err(io("clean output"))
}

fn load_state(main: &Dir, main_document: &str) -> BTreeMap<String, Held> {
    main.read(STATE_FILE)
        .ok()
        .and_then(|b| serde_json::from_slice::<State>(&b).ok())
        .filter(|s| s.schema_version == 1 && s.main_document == main_document)
        .map(|s| s.files)
        .unwrap_or_default()
}

/// Writes a file of the cache atomically (temp file, rename).
fn write_atomic(dir: &Dir, name: &str, bytes: &[u8]) -> Result<(), SnapshotError> {
    let tmp = format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        TMP.fetch_add(1, Ordering::Relaxed)
    );
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    let r = dir
        .open_with(&tmp, &opts)
        .and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all()))
        .and_then(|_| dir.rename(&tmp, dir, name));
    if let Err(e) = r {
        let _ = dir.remove_file(&tmp);
        return Err(io("write cache file")(e));
    }
    Ok(())
}

fn save_state(
    main: &Dir,
    main_document: &str,
    files: BTreeMap<String, Held>,
) -> Result<(), SnapshotError> {
    let state = State {
        schema_version: 1,
        main_document: main_document.to_owned(),
        files,
    };
    let bytes = serde_json::to_vec(&state).map_err(|e| SnapshotError::Io {
        operation: "write snapshot state",
        message: e.to_string(),
    })?;
    write_atomic(main, STATE_FILE, &bytes)
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OutputMode {
    engine: String,
    shell_escape: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManifestJson {
    schema_version: u32,
    build_id: String,
    project_id: String,
    root_tex: String,
    engine: String,
    shell_escape: String,
    entries: Vec<EntryJson>,
    main_key: String,
    snapshot_root_key: String,
    output_root_key: String,
    tools: ToolsJson,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryJson {
    path: String,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolsJson {
    latexmk: Option<String>,
    engine: Option<String>,
}

fn shell_escape_str(s: ShellEscape) -> &'static str {
    match s {
        ShellEscape::Off => "off",
        ShellEscape::Restricted => "restricted",
    }
}

/// The manifest as JSON (BACKEND_SCHEMA §6).
pub fn manifest_json(m: &BuildManifest) -> Vec<u8> {
    let j = ManifestJson {
        schema_version: MANIFEST_SCHEMA_VERSION,
        build_id: m.build_id.clone(),
        project_id: m.project_id.as_str().to_owned(),
        root_tex: m.root_tex.clone(),
        engine: m.engine.as_str().to_owned(),
        shell_escape: shell_escape_str(m.shell_escape).to_owned(),
        entries: m
            .entries
            .iter()
            .map(|e| EntryJson {
                path: e.path.clone(),
                sha256: e.sha256.clone(),
            })
            .collect(),
        main_key: m.main_key.clone(),
        snapshot_root_key: m.snapshot_root_key.clone(),
        output_root_key: m.output_root_key.clone(),
        tools: ToolsJson {
            latexmk: m.tools.latexmk.clone(),
            engine: m.tools.engine.clone(),
        },
    };
    serde_json::to_vec_pretty(&j).unwrap_or_default()
}

/// Parses and validates a manifest written by [`manifest_json`].
pub fn parse_manifest(bytes: &[u8]) -> Result<BuildManifest, SnapshotError> {
    let bad = |what: &str| SnapshotError::Io {
        operation: "read manifest",
        message: format!("invalid {what}"),
    };
    let j: ManifestJson = serde_json::from_slice(bytes).map_err(|_| bad("JSON"))?;
    if j.schema_version != MANIFEST_SCHEMA_VERSION {
        return Err(bad("schemaVersion"));
    }
    let engine = match j.engine.as_str() {
        "pdflatex" => Engine::Pdflatex,
        "xelatex" => Engine::Xelatex,
        "lualatex" => Engine::Lualatex,
        _ => return Err(bad("engine")),
    };
    let shell_escape = match j.shell_escape.as_str() {
        "off" => ShellEscape::Off,
        "restricted" => ShellEscape::Restricted,
        _ => return Err(bad("shellEscape")),
    };
    let valid_hash =
        |h: &str| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if domain::paths::validate(&j.root_tex).is_err()
        || j.entries
            .iter()
            .any(|e| domain::paths::validate(&e.path).is_err() || !valid_hash(&e.sha256))
    {
        return Err(bad("entries"));
    }
    Ok(BuildManifest {
        build_id: j.build_id,
        project_id: ProjectId::parse(&j.project_id).map_err(|_| bad("projectId"))?,
        root_tex: j.root_tex,
        engine,
        shell_escape,
        entries: j
            .entries
            .into_iter()
            .map(|e| ManifestEntry {
                path: e.path,
                sha256: e.sha256,
            })
            .collect(),
        main_key: j.main_key,
        snapshot_root_key: j.snapshot_root_key,
        output_root_key: j.output_root_key,
        tools: ToolVersions {
            latexmk: j.tools.latexmk,
            engine: j.tools.engine,
        },
    })
}

fn fs_err(e: FsError) -> SnapshotError {
    match e {
        FsError::NotFound => SnapshotError::Io {
            operation: "open project",
            message: "the Project Folder was not found".into(),
        },
        other => SnapshotError::Io {
            operation: "open project",
            message: other.to_string(),
        },
    }
}

impl Snapshotter for SnapshotStore {
    fn prepare(&self, job: &BuildJob, cancel: &Cancel) -> Result<PreparedSnapshot, SnapshotError> {
        let plan = &job.plan;
        domain::paths::validate(&plan.main_document)
            .map_err(|_| SnapshotError::MainDocumentMissing)?;
        let _guard = self
            .locks
            .acquire(plan.project_id.as_str(), cancel)
            .ok_or(SnapshotError::Canceled)?;
        let project = ProjectFs::open(&plan.project_root).map_err(fs_err)?;
        // The listed spelling: stable key and paths whatever spelling was stored.
        let listed = listed_spelling(project.root_dir(), &plan.main_document)
            .ok_or(SnapshotError::MainDocumentMissing)?;
        let main_document = listed.as_str();
        let key = main_key(main_document);
        let out_rel = out_rel(main_document);
        let pdir = self.project_cache(&plan.project_id)?;
        // After creating it, so a cache inside the Project Folder is recognized on the first Build.
        let exclude = self.cache_inside(project.root_path())?;
        let main_rel = format!("main/{key}");
        pdir.create_dir_all(format!("{main_rel}/src"))
            .map_err(io("create snapshot"))?;
        let main = pdir
            .open_dir_nofollow(&main_rel)
            .map_err(io("open snapshot"))?;
        let src = main.open_dir_nofollow("src").map_err(io("open snapshot"))?;

        let mut stats = SyncStats::default();
        let scanned = loop {
            stats.attempts += 1;
            match self.sync_once(
                project.root_dir(),
                &main,
                &src,
                main_document,
                exclude.as_deref(),
                cancel,
                &mut stats,
            ) {
                Ok(s) => break s,
                Err(Stop::Changed(_)) if stats.attempts < 2 => continue,
                Err(Stop::Changed(path)) => return Err(SnapshotError::SourceChanged { path }),
                Err(Stop::Fail(e)) => return Err(e),
            }
        };
        // latexmk does not rerun when only `-latexoption` changes, and the
        // auxiliaries of another engine or shell-escape mode don't belong
        // here: a different mode starts from an empty output directory (M4-03).
        let mode = OutputMode {
            engine: plan.engine.as_str().to_owned(),
            shell_escape: shell_escape_str(plan.shell_escape).to_owned(),
        };
        // Unknown counts as different: a record that can't be read, or none
        // next to an output directory that already has something in it.
        let last_mode = match main.read(OUTPUT_MODE_FILE) {
            Ok(b) => serde_json::from_slice::<OutputMode>(&b).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(io("read output mode")(e)),
        };
        let mode_changed = match &last_mode {
            Some(last) => *last != mode,
            None => !dir_is_empty(&src, &out_rel)?,
        };
        if plan.clean || mode_changed {
            empty_out_dir(&src, &out_rel)?;
            stats.cleaned = true;
        }
        if last_mode.as_ref() != Some(&mode) {
            write_atomic(
                &main,
                OUTPUT_MODE_FILE,
                &serde_json::to_vec(&mode).unwrap_or_default(),
            )?;
        }
        if cancel.is_cancelled() {
            return Err(SnapshotError::Canceled);
        }

        let manifest = BuildManifest {
            build_id: job.build_id.clone(),
            project_id: plan.project_id.clone(),
            // As requested (`build.root_tex`); entries use the listed spellings.
            root_tex: plan.main_document.clone(),
            engine: plan.engine,
            shell_escape: plan.shell_escape,
            entries: scanned
                .into_iter()
                .map(|e| ManifestEntry {
                    path: e.path,
                    sha256: e.sha256,
                })
                .collect(),
            snapshot_root_key: format!("{main_rel}/src"),
            output_root_key: format!("{main_rel}/src/{out_rel}"),
            main_key: key,
            tools: plan.toolchain.versions.clone(),
        };
        let artifact_rel = format!("artifacts/{}", job.build_id);
        // Validates the Build id as a single cache component.
        self.cache
            .artifact_dir(&plan.project_id, &job.build_id)
            .map_err(cache_err)?;
        pdir.create_dir_all(&artifact_rel)
            .map_err(io("create artifact directory"))?;
        let artifact = pdir
            .open_dir_nofollow(&artifact_rel)
            .map_err(io("open artifact directory"))?;
        write_atomic(&artifact, MANIFEST_FILE, &manifest_json(&manifest))?;

        let src_dir = self
            .cache
            .project_dir(&plan.project_id)
            .join(&main_rel)
            .join("src");
        let src_dir = src_dir.canonicalize().unwrap_or(src_dir);
        let (main_parent, root_rel) = split(main_document);
        let cwd = if main_parent.is_empty() {
            src_dir.clone()
        } else {
            src_dir.join(main_parent)
        };
        Ok(PreparedSnapshot {
            out_dir: cwd.join(OUT_DIR),
            cwd,
            src_dir,
            root_rel: root_rel.to_owned(),
            out_dir_rel: OUT_DIR.to_owned(),
            manifest,
            manifest_key: format!("{artifact_rel}/{MANIFEST_FILE}"),
            stats,
        })
        // The operation lock is released here, before anything compiles.
    }

    fn discard(&self, project: &ProjectId, build_id: &str) {
        if let Err(e) = self.discard_manifest(project, build_id) {
            eprintln!("build: could not discard a manifest ({})", e.error_code());
        }
    }
}

/// What a Build would compile now (M4-05 Stale): the same scan and
/// exclusions as the snapshot, without copying anything or taking the
/// workspace operation lock. A file whose size and mtime match the previous
/// scan, and whose mtime is older than that scan's start by more than a
/// coarse mtime tick, keeps its hash (as the snapshot's verify pass does).
impl ProjectScanner for SnapshotStore {
    fn entries(
        &self,
        project: &ProjectId,
        root: &Path,
    ) -> Result<Vec<ManifestEntry>, AppErrorKind> {
        let fail = |e: SnapshotError| AppErrorKind::Io {
            operation: "scan project",
            message: e.to_string(),
        };
        let fs = ProjectFs::open(root).map_err(|e| fail(fs_err(e)))?;
        let exclude = self.cache_inside(fs.root_path()).map_err(fail)?;
        let (previous, previous_start) = self
            .scans
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(project.as_str())
            .unwrap_or_default();
        let started = now_ns();
        let known: HashMap<&str, &Scanned> =
            previous.iter().map(|s| (s.path.as_str(), s)).collect();
        let mut skipped = 0;
        let result = self.scan(
            fs.root_dir(),
            exclude.as_deref(),
            &Cancel::default(),
            Some((&known, previous_start)),
            &mut skipped,
        );
        drop(known);
        let scanned = match result {
            Ok(s) => s,
            Err(stop) => {
                // A failed scan keeps the previous one's hashes (unless a
                // newer scan stored its own meanwhile).
                self.scans
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .entry(project.as_str().to_owned())
                    .or_insert((previous, previous_start));
                return Err(match stop {
                    Stop::Fail(e) => fail(e),
                    // Only the snapshot's verify pass reports this; a scan alone can't.
                    Stop::Changed(path) => fail(SnapshotError::SourceChanged { path }),
                });
            }
        };
        let entries = scanned
            .iter()
            .map(|s| ManifestEntry {
                path: s.path.clone(),
                sha256: s.sha256.clone(),
            })
            .collect();
        self.scans
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(project.as_str().to_owned(), (scanned, started));
        Ok(entries)
    }
}

#[cfg(test)]
mod tests;
