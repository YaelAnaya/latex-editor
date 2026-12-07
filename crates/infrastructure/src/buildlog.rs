//! A Build's output log and its diagnostics (M4-04, TRD §5).
//!
//! The supervisor hands raw bytes per channel to a [`BuildLog`] (bounded by its
//! limits: 16 MiB stdout + 4 MiB stderr, 20 MiB per Build). Readers follow it
//! by byte cursor per channel ([`BuildLog::read`]): text is cut on character
//! boundaries, so a multi-byte sequence split between two reads of the
//! process waits for its last byte instead of being corrupted. When the Build
//! ends the log is kept on disk (`logs/<buildId>/` in the Project's cache,
//! `build.log_key`) so it can still be read once it leaves memory, and its
//! diagnostics are parsed from the engine's `.log` (`domain::logparse`), with
//! paths mapped through the Build's manifest.

use application::error::AppErrorKind;
use application::ports::{BuildRepository, OutputChannel, OutputSink, PreparedSnapshot};
use domain::logparse::{self, Diagnostic, SnapshotPaths};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// Logs kept in memory: the current Build's and a few before it.
pub const KEEP_LOGS: usize = 4;
/// Logs kept on disk per Project.
pub const KEEP_PERSISTED_LOGS: usize = 8;
/// Largest engine `.log` read for diagnostics (the Build's log cap).
pub const MAX_ENGINE_LOG_BYTES: u64 = 20 * 1024 * 1024;
/// The bytes of one [`BuildLog::read`] at most.
pub const READ_BUDGET: usize = 64 * 1024;

/// A chunk of output as the process wrote it; `offset` counts bytes per channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogChunk {
    pub channel: OutputChannel,
    pub offset: u64,
    pub bytes: Vec<u8>,
}

/// Text read from a log: the source bytes it covers in its channel
/// (`offset..end`), and whether it ends where the channel was truncated.
/// `end - offset` is not the text's length: an invalid byte becomes U+FFFD
/// (three bytes of text for one of source), so readers resume from `end`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogText {
    pub channel: OutputChannel,
    pub offset: u64,
    pub end: u64,
    pub text: String,
    pub truncated: bool,
}

/// Bytes read so far per channel (stdout, stderr).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cursor {
    pub stdout: u64,
    pub stderr: u64,
}

impl Cursor {
    fn get(&self, c: OutputChannel) -> u64 {
        match c {
            OutputChannel::Stdout => self.stdout,
            OutputChannel::Stderr => self.stderr,
        }
    }
    fn set(&mut self, c: OutputChannel, v: u64) {
        match c {
            OutputChannel::Stdout => self.stdout = v,
            OutputChannel::Stderr => self.stderr = v,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRead {
    /// In the order the process wrote them.
    pub texts: Vec<LogText>,
    pub cursor: Cursor,
    /// The Build ended and everything has been read.
    pub done: bool,
}

const fn idx(c: OutputChannel) -> usize {
    match c {
        OutputChannel::Stdout => 0,
        OutputChannel::Stderr => 1,
    }
}

#[derive(Default)]
struct LogState {
    bytes: [Vec<u8>; 2],
    /// Arrival order: (channel, offset, length).
    marks: Vec<(OutputChannel, u64, usize)>,
    truncated: [bool; 2],
    finished: bool,
    diagnostics: Option<Vec<Diagnostic>>,
    compiled: Vec<(String, String)>,
}

/// One Build's output.
#[derive(Default)]
pub struct BuildLog {
    state: Mutex<LogState>,
    changed: tokio::sync::Notify,
}

impl BuildLog {
    fn lock(&self) -> MutexGuard<'_, LogState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A finished log read back from disk.
    fn restored(stdout: Vec<u8>, stderr: Vec<u8>, truncated: [bool; 2]) -> Self {
        let mut marks = Vec::new();
        for (c, b) in [
            (OutputChannel::Stdout, &stdout),
            (OutputChannel::Stderr, &stderr),
        ] {
            if !b.is_empty() {
                marks.push((c, 0, b.len()));
            }
        }
        Self {
            state: Mutex::new(LogState {
                bytes: [stdout, stderr],
                marks,
                truncated,
                finished: true,
                diagnostics: None,
                compiled: Vec::new(),
            }),
            changed: tokio::sync::Notify::new(),
        }
    }

    pub fn chunks(&self) -> Vec<LogChunk> {
        let s = self.lock();
        s.marks
            .iter()
            .map(|&(channel, offset, len)| {
                let start = usize::try_from(offset).unwrap_or(usize::MAX);
                LogChunk {
                    channel,
                    offset,
                    bytes: s.bytes[idx(channel)]
                        .get(start..start.saturating_add(len))
                        .unwrap_or_default()
                        .to_vec(),
                }
            })
            .collect()
    }

    /// The channel's bytes decoded leniently (invalid UTF-8 replaced).
    pub fn text(&self, channel: OutputChannel) -> String {
        String::from_utf8_lossy(&self.lock().bytes[idx(channel)]).into_owned()
    }

    /// The channel's raw bytes.
    pub fn bytes(&self, channel: OutputChannel) -> Vec<u8> {
        self.lock().bytes[idx(channel)].clone()
    }

    /// A channel reached its limit and later output was dropped.
    pub fn truncated(&self) -> bool {
        let s = self.lock();
        s.truncated[0] || s.truncated[1]
    }

    /// The Build ended: nothing more will be written.
    pub fn is_finished(&self) -> bool {
        self.lock().finished
    }

    pub fn finish(&self) {
        self.lock().finished = true;
        self.changed.notify_waiters();
    }

    /// The Build's diagnostics, once parsed (after it ran, never for a canceled one).
    pub fn diagnostics(&self) -> Option<Vec<Diagnostic>> {
        self.lock().diagnostics.clone()
    }

    pub fn set_diagnostics(&self, d: Vec<Diagnostic>) {
        self.lock().diagnostics = Some(d);
    }

    /// (path, SHA-256) of the compiled files the diagnostics point at, from
    /// the manifest: the UI marks a diagnostic stale once its file differs.
    pub fn compiled(&self) -> Vec<(String, String)> {
        self.lock().compiled.clone()
    }

    pub fn set_compiled(&self, files: Vec<(String, String)>) {
        self.lock().compiled = files;
    }

    /// Resolves when something is written or the log finishes. Create it
    /// before reading, then await it, so nothing in between is missed.
    pub fn changed(&self) -> tokio::sync::futures::Notified<'_> {
        self.changed.notified()
    }

    /// Up to [`READ_BUDGET`] bytes after `from`, as text in arrival order.
    /// A multi-byte sequence cut at the end of what was written is left for
    /// the next read, unless the log is finished (then it is replaced).
    pub fn read(&self, from: Cursor) -> LogRead {
        let s = self.lock();
        let mut r = Reader {
            state: &s,
            cursor: from,
            texts: Vec::new(),
            budget: READ_BUDGET,
            blocked: [false; 2],
        };
        // Consecutive marks of one channel are read as one run, so a
        // character split between two writes is decoded whole.
        let mut run: Option<(OutputChannel, u64, u64)> = None;
        for &(c, off, len) in &s.marks {
            let end = off + len as u64;
            if r.blocked[idx(c)] || end <= r.cursor.get(c) {
                continue;
            }
            let start = off.max(r.cursor.get(c));
            if let Some((rc, rs, re)) = run {
                if rc == c && re == start {
                    run = Some((rc, rs, end));
                    continue;
                }
                run = None;
                r.flush(rc, rs, re);
                if r.budget == 0 {
                    break;
                }
                if r.blocked[idx(c)] {
                    continue;
                }
            }
            run = Some((c, start, end));
        }
        if let Some((c, start, end)) = run {
            r.flush(c, start, end);
        }
        let (mut texts, cursor) = (r.texts, r.cursor);
        let done = s.finished
            && cursor.stdout >= s.bytes[0].len() as u64
            && cursor.stderr >= s.bytes[1].len() as u64;
        // The cap may be reported after its last bytes were read: a finished
        // log always ends with the indicator of each truncated channel.
        for c in [OutputChannel::Stdout, OutputChannel::Stderr] {
            if done && s.truncated[idx(c)] && !texts.iter().any(|t| t.channel == c && t.truncated) {
                let len = s.bytes[idx(c)].len() as u64;
                texts.push(LogText {
                    channel: c,
                    offset: len,
                    end: len,
                    text: String::new(),
                    truncated: true,
                });
            }
        }
        LogRead {
            texts,
            cursor,
            done,
        }
    }
}

/// One [`BuildLog::read`] in progress.
struct Reader<'a> {
    state: &'a LogState,
    cursor: Cursor,
    texts: Vec<LogText>,
    budget: usize,
    /// A channel whose run stopped short (an incomplete sequence, the budget)
    /// isn't read further this time: its later bytes would leave a gap.
    blocked: [bool; 2],
}

impl Reader<'_> {
    fn flush(&mut self, c: OutputChannel, start: u64, end: u64) {
        let buf = &self.state.bytes[idx(c)];
        let lo = usize::try_from(start).unwrap_or(usize::MAX).min(buf.len());
        let hi = usize::try_from(end)
            .unwrap_or(usize::MAX)
            .min(buf.len())
            .min(lo.saturating_add(self.budget));
        let at_end = self.state.finished && hi == buf.len();
        let (text, used) = decode(&buf[lo..hi], at_end);
        self.budget = self.budget.saturating_sub(used);
        let next = start + used as u64;
        self.cursor.set(c, next);
        if next < end {
            self.blocked[idx(c)] = true;
        }
        if text.is_empty() {
            return;
        }
        let truncated = self.state.truncated[idx(c)] && next == buf.len() as u64;
        // Source bytes, not text length, say where the next read starts.
        match self.texts.last_mut() {
            Some(t) if t.channel == c && t.end == start => {
                t.text.push_str(&text);
                t.end = next;
                t.truncated = truncated;
            }
            _ => self.texts.push(LogText {
                channel: c,
                offset: start,
                end: next,
                text,
                truncated,
            }),
        }
    }
}

/// Decodes a UTF-8 prefix of `bytes`: invalid sequences become U+FFFD; an
/// incomplete one at the end is left out (counted only when `at_end`).
/// Returns the text and how many bytes it used.
fn decode(bytes: &[u8], at_end: bool) -> (String, usize) {
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    loop {
        match std::str::from_utf8(&bytes[i..]) {
            Ok(v) => {
                out.push_str(v);
                return (out, bytes.len());
            }
            Err(e) => {
                let good = i + e.valid_up_to();
                out.push_str(std::str::from_utf8(&bytes[i..good]).unwrap_or_default());
                match e.error_len() {
                    Some(n) => {
                        out.push('\u{FFFD}');
                        i = good + n;
                    }
                    None if at_end => {
                        out.push('\u{FFFD}');
                        return (out, bytes.len());
                    }
                    None => return (out, good),
                }
            }
        }
    }
}

impl OutputSink for BuildLog {
    fn chunk(&self, channel: OutputChannel, bytes: &[u8]) {
        {
            let mut s = self.lock();
            let buf = &mut s.bytes[idx(channel)];
            let offset = buf.len() as u64;
            buf.extend_from_slice(bytes);
            s.marks.push((channel, offset, bytes.len()));
        }
        self.changed.notify_waiters();
    }

    fn truncated(&self, channel: OutputChannel) {
        self.lock().truncated[idx(channel)] = true;
        self.changed.notify_waiters();
    }
}

/// Where finished logs are kept: `<appCache>/projects/<projectId>/logs/<buildId>/`
/// (`stdout.log`, `stderr.log`, `meta.json`), recorded in `build.log_key`.
struct LogStore {
    cache: PathBuf,
    repo: Arc<dyn BuildRepository>,
}

/// Build ids and Project ids name directories: plain ASCII, no separators.
fn safe_component(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl LogStore {
    fn logs_dir(&self, project: &str) -> Option<PathBuf> {
        safe_component(project).then(|| self.cache.join("projects").join(project).join("logs"))
    }

    fn save(&self, project: &str, build_id: &str, log: &BuildLog) -> Result<(), AppErrorKind> {
        let io = |operation: &'static str| {
            move |e: std::io::Error| AppErrorKind::Io {
                operation,
                message: e.kind().to_string(),
            }
        };
        let Some(dir) = self.logs_dir(project).filter(|_| safe_component(build_id)) else {
            return Ok(());
        };
        let target = dir.join(build_id);
        std::fs::create_dir_all(&target).map_err(io("create log directory"))?;
        let (stdout, stderr, truncated) = {
            let s = log.lock();
            (s.bytes[0].clone(), s.bytes[1].clone(), s.truncated)
        };
        std::fs::write(target.join("stdout.log"), stdout).map_err(io("write log"))?;
        std::fs::write(target.join("stderr.log"), stderr).map_err(io("write log"))?;
        let meta =
            serde_json::json!({ "truncated": { "stdout": truncated[0], "stderr": truncated[1] } });
        std::fs::write(target.join("meta.json"), meta.to_string()).map_err(io("write log"))?;
        self.repo.set_log(
            build_id,
            &format!("logs/{build_id}"),
            truncated[0] || truncated[1],
        )?;
        self.prune(&dir, build_id);
        Ok(())
    }

    /// Keeps the most recent logs of the Project (and always `keep`).
    fn prune(&self, dir: &Path, keep: &str) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut all: Vec<(std::time::SystemTime, PathBuf, String)> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let modified = e.metadata().and_then(|m| m.modified()).ok()?;
                Some((modified, e.path(), name))
            })
            .collect();
        all.sort_by_key(|e| std::cmp::Reverse(e.0));
        for (_, path, name) in all.into_iter().skip(KEEP_PERSISTED_LOGS) {
            // `build.log_key` never points at a pruned log.
            if name != keep
                && safe_component(&name)
                && std::fs::remove_dir_all(path).is_ok()
                && let Err(e) = self.repo.clear_log(&name)
            {
                eprintln!("build {name}: could not clear the pruned log's key: {e}");
            }
        }
    }

    fn load(&self, project: &str, build_id: &str) -> Option<BuildLog> {
        let dir = self.logs_dir(project)?.join(build_id);
        if !safe_component(build_id) {
            return None;
        }
        let read = |name: &str| -> Option<Vec<u8>> {
            let f = std::fs::File::open(dir.join(name)).ok()?;
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(f, MAX_ENGINE_LOG_BYTES), &mut buf)
                .ok()?;
            Some(buf)
        };
        let stdout = read("stdout.log")?;
        let stderr = read("stderr.log").unwrap_or_default();
        let meta: serde_json::Value = read("meta.json")
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let flag = |k: &str| meta["truncated"][k].as_bool().unwrap_or(false);
        Some(BuildLog::restored(
            stdout,
            stderr,
            [flag("stdout"), flag("stderr")],
        ))
    }
}

struct Entry {
    project: String,
    build_id: String,
    log: Arc<BuildLog>,
}

/// The logs of the most recent Builds, by Build id; optionally kept on disk.
pub struct BuildLogs {
    keep: usize,
    logs: Mutex<VecDeque<Entry>>,
    store: Option<LogStore>,
}

impl Default for BuildLogs {
    fn default() -> Self {
        Self {
            keep: KEEP_LOGS,
            logs: Mutex::default(),
            store: None,
        }
    }
}

impl BuildLogs {
    /// Finished logs are also written under `<cache>/projects/<projectId>/logs/`
    /// and recorded in `build.log_key` / `build.log_truncated`.
    pub fn persistent(cache: PathBuf, repo: Arc<dyn BuildRepository>) -> Self {
        Self {
            store: Some(LogStore { cache, repo }),
            ..Self::default()
        }
    }

    fn list(&self) -> MutexGuard<'_, VecDeque<Entry>> {
        self.logs.lock().unwrap_or_else(|p| p.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn start(&self, build_id: &str) -> Arc<BuildLog> {
        self.start_in("", build_id)
    }

    /// A new, empty log for a Build of `project`.
    pub(crate) fn start_in(&self, project: &str, build_id: &str) -> Arc<BuildLog> {
        let log = Arc::new(BuildLog::default());
        let mut logs = self.list();
        logs.retain(|e| e.build_id != build_id);
        logs.push_back(Entry {
            project: project.to_owned(),
            build_id: build_id.to_owned(),
            log: log.clone(),
        });
        while logs.len() > self.keep.max(1) {
            logs.pop_front();
        }
        log
    }

    pub fn get(&self, build_id: &str) -> Option<Arc<BuildLog>> {
        self.list()
            .iter()
            .find(|e| e.build_id == build_id)
            .map(|e| e.log.clone())
    }

    /// That Project's log of the Build: in memory, or else the one kept on disk.
    pub fn get_or_load(&self, project: &str, build_id: &str) -> Option<Arc<BuildLog>> {
        let in_memory = self
            .list()
            .iter()
            .find(|e| e.build_id == build_id && e.project == project)
            .map(|e| e.log.clone());
        in_memory.or_else(|| {
            self.store
                .as_ref()
                .and_then(|s| s.load(project, build_id))
                .map(Arc::new)
        })
    }

    /// The Build ended: no more output; the log is written to disk. Blocking.
    pub(crate) fn finish(&self, project: &str, build_id: &str, log: &BuildLog) {
        log.finish();
        if let Some(store) = &self.store
            && let Err(e) = store.save(project, build_id, log)
        {
            eprintln!("build {build_id}: could not keep the log: {e}");
        }
    }
}

/// The diagnostics of a Build that ran: from the engine's `<job>.log` in the
/// output directory (TRD §5), or the captured output when there is none.
/// Paths are mapped through the manifest; lines TeX wrapped at
/// `max_print_line` are joined first. Blocking.
///
/// The output directory persists between Builds, so the `.log` may be an
/// older run's. With `written_since`, it is used only if it was written at or
/// after that time (whole seconds, for coarse-mtime volumes); otherwise the
/// captured output is parsed. A succeeded Build passes `None`: latexmk only
/// skips the engine when its sources are unchanged, so the older log still
/// describes them (XeLaTeX remaking only the PDF).
pub fn diagnose(
    snapshot: &PreparedSnapshot,
    log: &BuildLog,
    written_since: Option<std::time::SystemTime>,
) -> Vec<Diagnostic> {
    let fresh = |meta: &std::fs::Metadata| {
        let Some(since) = written_since else {
            return true;
        };
        let floor = since
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| std::time::UNIX_EPOCH + std::time::Duration::from_secs(d.as_secs()))
            .unwrap_or(since);
        meta.modified().is_ok_and(|m| m >= floor)
    };
    let engine_log = Path::new(&snapshot.root_rel)
        .file_stem()
        .map(|stem| {
            let mut name = stem.to_os_string();
            name.push(".log");
            snapshot.out_dir.join(name)
        })
        .and_then(|p| {
            let f = std::fs::File::open(p).ok()?;
            if !f.metadata().is_ok_and(|m| fresh(&m)) {
                return None;
            }
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(f, MAX_ENGINE_LOG_BYTES), &mut buf)
                .ok()?;
            Some(buf)
        });
    let bytes = engine_log.unwrap_or_else(|| {
        let mut b = log.bytes(OutputChannel::Stdout);
        b.push(b'\n');
        b.extend(log.bytes(OutputChannel::Stderr));
        b
    });
    let width: usize = application::latexmk::MAX_PRINT_LINE
        .parse()
        .unwrap_or(10_000);
    let mut roots = vec![snapshot.src_dir.to_string_lossy().into_owned()];
    if let Ok(c) = snapshot.src_dir.canonicalize() {
        roots.push(c.to_string_lossy().into_owned());
    }
    let paths = SnapshotPaths::new(
        roots,
        &snapshot.manifest.root_tex,
        snapshot.manifest.entries.iter().map(|e| e.path.clone()),
    );
    logparse::parse(&logparse::unwrap_log(&bytes, width), &paths)
}

/// Parses the Build's diagnostics into its log, with the manifest hash of
/// each file they point at (`written_since`: see [`diagnose`]). Blocking.
pub fn record_diagnostics(
    snapshot: &PreparedSnapshot,
    log: &BuildLog,
    written_since: Option<std::time::SystemTime>,
) {
    let d = diagnose(snapshot, log, written_since);
    let mut compiled: Vec<(String, String)> = snapshot
        .manifest
        .entries
        .iter()
        .filter(|e| {
            d.iter()
                .any(|d| d.location.as_ref().is_some_and(|l| l.path == e.path))
        })
        .map(|e| (e.path.clone(), e.sha256.clone()))
        .collect();
    compiled.dedup();
    log.set_compiled(compiled);
    log.set_diagnostics(d);
}

#[cfg(test)]
mod tests;
