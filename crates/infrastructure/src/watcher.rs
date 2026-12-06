//! Project watcher (TRD §3, M2-05). `notify` events are debounced, grouped by
//! Project-relative path and resolved against the disk (what is there now and
//! its hash). The watcher only invalidates: saving stays compare-and-swap, so a
//! missed event is still caught when writing.

use crate::documents::sha256_hex;
use crate::project_fs::{FsError, HIDDEN, Kind, ProjectFs};
use domain::document::MAX_TEXT_BYTES;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// A batch is flushed after this long without events (TRD: 150–300 ms)…
pub const QUIET: Duration = Duration::from_millis(200);
/// …or, during a continuous stream of events, after this long.
pub const MAX_WINDOW: Duration = Duration::from_secs(1);
/// More distinct paths than this in one batch becomes a rescan.
pub const MAX_PATHS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeKind {
    /// `disk_hash` is None above the text limit or if the file could not be read.
    File {
        disk_hash: Option<String>,
    },
    Dir,
    Removed,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Batch {
    pub changes: Vec<Change>,
    /// Events were lost: the receiver must refresh everything.
    pub rescan: bool,
}

/// Our own atomic-save temp files (`.{name}.tmp-{pid}-{n}`), VCS internals,
/// build output and OS metadata: never reported.
pub fn ignored(rel: &str) -> bool {
    rel.split('/').any(|c| HIDDEN.contains(&c)) || rel.rsplit('/').next().is_some_and(is_temp_name)
}

pub(crate) fn is_temp_name(name: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let Some((_, tail)) = name
        .strip_prefix('.')
        .and_then(|rest| rest.rsplit_once(".tmp-"))
    else {
        return false;
    };
    matches!(tail.split_once('-'), Some((pid, n)) if digits(pid) && digits(n))
}

/// Collects raw events between flushes.
pub struct Coalescer {
    /// The Project Folder as given and canonicalized (macOS reports `/private/var/…`).
    roots: Vec<PathBuf>,
    paths: BTreeSet<String>,
    rescan: bool,
}

impl Coalescer {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self {
            roots,
            paths: BTreeSet::new(),
            rescan: false,
        }
    }

    pub fn push(&mut self, event: notify::Result<notify::Event>) {
        match event {
            Err(_) => self.overflow(),
            Ok(e) => {
                if e.need_rescan() {
                    self.overflow();
                }
                for p in &e.paths {
                    self.add(p);
                }
            }
        }
    }

    fn overflow(&mut self) {
        self.rescan = true;
        self.paths.clear();
    }

    pub fn add(&mut self, abs: &Path) {
        if self.rescan {
            return;
        }
        let Some(rel) = self.relative(abs) else {
            return;
        };
        if ignored(&rel) {
            return;
        }
        self.paths.insert(rel);
        if self.paths.len() > MAX_PATHS {
            self.overflow();
        }
    }

    fn relative(&self, abs: &Path) -> Option<String> {
        let rest = self.roots.iter().find_map(|r| abs.strip_prefix(r).ok())?;
        let mut parts = Vec::new();
        for c in rest.components() {
            match c {
                Component::Normal(s) => parts.push(s.to_str()?),
                _ => return None,
            }
        }
        Some(parts.join("/"))
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && !self.rescan
    }

    /// The grouped paths (sorted) and whether events were lost; resets.
    pub fn take(&mut self) -> (Vec<String>, bool) {
        (
            std::mem::take(&mut self.paths).into_iter().collect(),
            std::mem::take(&mut self.rescan),
        )
    }
}

/// What is at each path now. Paths that cannot be inspected safely (behind a
/// symlink, invalid) are dropped.
pub fn resolve(fs: &ProjectFs, paths: &[String]) -> Vec<Change> {
    paths
        .iter()
        .filter_map(|p| {
            let kind = if p.is_empty() {
                ChangeKind::Dir
            } else {
                match fs.kind(p) {
                    Ok(Kind::File) => ChangeKind::File {
                        disk_hash: fs
                            .read(p, MAX_TEXT_BYTES as u64 + 1)
                            .ok()
                            .filter(|b| b.len() <= MAX_TEXT_BYTES)
                            .map(|b| sha256_hex(&b)),
                    },
                    Ok(Kind::Dir) => ChangeKind::Dir,
                    Ok(_) => ChangeKind::Other,
                    Err(FsError::NotFound) => ChangeKind::Removed,
                    Err(_) => return None,
                }
            };
            Some(Change {
                path: p.clone(),
                kind,
            })
        })
        .collect()
}

/// Watches one Project Folder until dropped. The sink runs on the watcher's
/// worker thread, once per debounced batch.
pub struct ProjectWatcher {
    _watcher: RecommendedWatcher,
}

impl ProjectWatcher {
    pub fn start(
        root: &Path,
        mut sink: impl FnMut(Batch) + Send + 'static,
    ) -> Result<Self, String> {
        let fs = ProjectFs::open(root).map_err(|e| format!("open: {e:?}"))?;
        let canonical = fs.root_path().to_path_buf();
        let mut roots = vec![canonical.clone()];
        if root != canonical {
            roots.push(root.to_path_buf());
        }
        let (tx, rx) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |e| {
            let _ = tx.send(e);
        })
        .map_err(|e| format!("watcher: {e}"))?;
        watcher
            .watch(&canonical, RecursiveMode::Recursive)
            .map_err(|e| format!("watch: {e}"))?;
        std::thread::Builder::new()
            .name("project-watcher".into())
            .spawn(move || {
                let mut c = Coalescer::new(roots);
                // Ends when the watcher (and with it the sender) is dropped.
                while let Ok(first) = rx.recv() {
                    c.push(first);
                    let start = Instant::now();
                    loop {
                        let left = MAX_WINDOW.saturating_sub(start.elapsed());
                        if left.is_zero() {
                            break;
                        }
                        match rx.recv_timeout(QUIET.min(left)) {
                            Ok(e) => c.push(e),
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    if c.is_empty() {
                        continue;
                    }
                    let (paths, rescan) = c.take();
                    let changes = if rescan {
                        Vec::new()
                    } else {
                        resolve(&fs, &paths)
                    };
                    if rescan || !changes.is_empty() {
                        sink(Batch { changes, rescan });
                    }
                }
            })
            .map_err(|e| format!("thread: {e}"))?;
        Ok(Self { _watcher: watcher })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{Event, EventKind, Flag};
    use std::collections::HashMap;
    use std::sync::mpsc::Receiver;

    fn ev(paths: &[&Path]) -> notify::Result<Event> {
        let mut e = Event::new(EventKind::Any);
        for p in paths {
            e = e.add_path(p.to_path_buf());
        }
        Ok(e)
    }

    #[test]
    fn own_temp_files_vcs_and_os_metadata_are_ignored() {
        for p in [
            ".main.tex.tmp-123-0",
            "capítulos/.intro.tex.tmp-9-41",
            ".git/index",
            "sub/.git/HEAD",
            ".DS_Store",
            "_latex-editor-out/main.pdf",
        ] {
            assert!(ignored(p), "{p}");
        }
        for p in [
            "main.tex",
            ".latexmkrc",
            "a.tmp-1-2",
            ".x.tmp-1",
            ".x.tmp-a-1",
        ] {
            assert!(!ignored(p), "{p}");
        }
    }

    #[test]
    fn events_are_grouped_by_relative_path_under_either_root() {
        let mut c = Coalescer::new(vec!["/private/p".into(), "/p".into()]);
        c.push(ev(&[
            Path::new("/p/main.tex"),
            Path::new("/private/p/main.tex"),
            Path::new("/p/capítulos/intro.tex"),
            Path::new("/elsewhere/x.tex"),
            Path::new("/p/.main.tex.tmp-1-2"),
            Path::new("/p"),
        ]));
        assert_eq!(
            c.take(),
            (
                vec!["".into(), "capítulos/intro.tex".into(), "main.tex".into()],
                false
            )
        );
        assert!(c.is_empty());
    }

    #[test]
    fn overflow_errors_and_bursts_become_a_rescan() {
        let root = Path::new("/p");
        let mut c = Coalescer::new(vec![root.into()]);
        c.push(Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan)));
        assert_eq!(c.take(), (vec![], true));

        c.push(Err(notify::Error::generic("queue overflow")));
        c.push(ev(&[&root.join("a.tex")]));
        assert_eq!(c.take(), (vec![], true), "paths after an overflow are moot");

        for i in 0..=MAX_PATHS {
            c.add(&root.join(format!("f{i}.tex")));
        }
        assert_eq!(c.take(), (vec![], true));
    }

    #[test]
    fn resolve_reports_what_is_there_now() {
        let dir = tempfile::tempdir().unwrap();
        let fs = ProjectFs::open(dir.path()).unwrap();
        fs.create_new("main.tex", b"hola\n").unwrap();
        fs.create_dir("cap").unwrap();
        fs.create_new("big.tex", &vec![b'a'; MAX_TEXT_BYTES + 1])
            .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("main.tex", dir.path().join("link")).unwrap();
        let paths: Vec<String> = ["main.tex", "cap", "gone.tex", "big.tex", "", "cap/../x"]
            .into_iter()
            .map(String::from)
            .collect();
        let got: HashMap<String, ChangeKind> = resolve(&fs, &paths)
            .into_iter()
            .map(|c| (c.path, c.kind))
            .collect();
        assert_eq!(
            got["main.tex"],
            ChangeKind::File {
                disk_hash: Some(sha256_hex(b"hola\n"))
            }
        );
        assert_eq!(got["cap"], ChangeKind::Dir);
        assert_eq!(got["gone.tex"], ChangeKind::Removed);
        assert_eq!(got["big.tex"], ChangeKind::File { disk_hash: None });
        assert_eq!(got[""], ChangeKind::Dir);
        assert!(!got.contains_key("cap/../x"), "invalid paths are dropped");
        #[cfg(unix)]
        assert_eq!(resolve(&fs, &["link".into()])[0].kind, ChangeKind::Other);
    }

    /// Collects batches until `done` holds for everything seen so far.
    fn wait_for(rx: &Receiver<Batch>, done: impl Fn(&[Batch]) -> bool) -> Vec<Batch> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut seen = Vec::new();
        while !done(&seen) {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(b) => seen.push(b),
                Err(_) => panic!("timed out; got {seen:?}"),
            }
        }
        seen
    }

    fn kind_of<'a>(batches: &'a [Batch], path: &str) -> Option<&'a ChangeKind> {
        batches
            .iter()
            .flat_map(|b| &b.changes)
            .filter(|c| c.path == path)
            .map(|c| &c.kind)
            .next_back()
    }

    /// The real OS watcher: external writes, our own atomic save (temp file never
    /// reported, final hash equals what we wrote), a move, and a burst.
    #[test]
    fn the_os_watcher_reports_debounced_resolved_changes() {
        let dir = tempfile::tempdir().unwrap();
        let fs = ProjectFs::open(dir.path()).unwrap();
        fs.create_new("main.tex", b"v1\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = ProjectWatcher::start(dir.path(), move |b| {
            let _ = tx.send(b);
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(300)); // FSEvents needs a moment to start

        // External edit.
        std::fs::write(dir.path().join("main.tex"), b"v2\n").unwrap();
        let v2 = Some(sha256_hex(b"v2\n"));
        wait_for(&rx, |s| {
            kind_of(s, "main.tex")
                == Some(&ChangeKind::File {
                    disk_hash: v2.clone(),
                })
        });

        // Our own atomic save: recognizable by its hash, temp file never surfaces.
        fs.write_atomic("main.tex", b"v3\n").unwrap();
        let v3 = Some(sha256_hex(b"v3\n"));
        let seen = wait_for(&rx, |s| {
            kind_of(s, "main.tex")
                == Some(&ChangeKind::File {
                    disk_hash: v3.clone(),
                })
        });
        assert!(
            seen.iter()
                .flat_map(|b| &b.changes)
                .all(|c| !c.path.contains(".tmp-")),
            "{seen:?}"
        );

        // A move: the old path is removed, the new one carries the same hash.
        std::fs::rename(dir.path().join("main.tex"), dir.path().join("moved.tex")).unwrap();
        wait_for(&rx, |s| {
            kind_of(s, "main.tex") == Some(&ChangeKind::Removed)
                && kind_of(s, "moved.tex")
                    == Some(&ChangeKind::File {
                        disk_hash: v3.clone(),
                    })
        });

        // A burst of 200 files arrives grouped, in far fewer batches than files.
        for i in 0..200 {
            std::fs::write(dir.path().join(format!("f{i}.tex")), b"x").unwrap();
        }
        let seen = wait_for(&rx, |s| {
            s.iter().any(|b| b.rescan)
                || (0..200).all(|i| kind_of(s, &format!("f{i}.tex")).is_some())
        });
        assert!(seen.len() < 20, "{} batches", seen.len());
    }
}
