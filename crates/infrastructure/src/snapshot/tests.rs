//! The snapshot store against real temp directories. Fixtures are only read:
//! anything that is modified is a copy in a temp dir.

use super::*;
use application::ports::BuildPlan;
use domain::build::Trigger;
use std::collections::BTreeMap;
use std::time::Instant;

fn pid() -> ProjectId {
    ProjectId::parse("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d").unwrap()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
        .canonicalize()
        .unwrap()
}

fn job(root: &Path, main: &str, build_id: &str, clean: bool) -> BuildJob {
    BuildJob {
        build_id: build_id.into(),
        trigger: Trigger::Manual,
        plan: BuildPlan {
            project_id: pid(),
            project_root: root.to_path_buf(),
            main_document: main.into(),
            active_path: None,
            engine: Engine::Pdflatex,
            shell_escape: ShellEscape::Off,
            timeout: Duration::from_secs(120),
            clean,
            toolchain: Default::default(),
        },
    }
}

struct Env {
    tmp: tempfile::TempDir,
    store: SnapshotStore,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let store = SnapshotStore::new(tmp.path().join("cache"), Arc::default());
        Self { tmp, store }
    }
    fn project(&self, name: &str) -> PathBuf {
        let p = self.tmp.path().join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    fn prepare(&self, root: &Path, main: &str, id: &str) -> PreparedSnapshot {
        self.store
            .prepare(&job(root, main, id, false), &Cancel::default())
            .unwrap()
    }
}

fn write(root: &Path, rel: &str, text: impl AsRef<[u8]>) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Copies a fixture into `dst` (fixtures are never written).
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = e.file_type().unwrap();
        if t.is_dir() {
            copy_tree(&e.path(), &to.join(e.file_name()));
        } else if t.is_file() {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// Every regular file under `root` (relative path → SHA-256), skipping `skip` dirs by name.
fn files(root: &Path, skip: &[&str]) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, skip: &[&str], out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let t = e.file_type().unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            if t.is_dir() {
                if !skip.contains(&name.as_str()) {
                    walk(root, &e.path(), skip, out);
                }
            } else {
                let rel = e
                    .path()
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let hash = if t.is_file() {
                    crate::documents::sha256_hex(&std::fs::read(e.path()).unwrap())
                } else {
                    "not a regular file".into()
                };
                out.insert(rel, hash);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, skip, &mut out);
    out
}

/// Everything under `root` with its kind, size and mtime (detects any write).
fn listing(
    root: &Path,
    skip: &Path,
) -> BTreeMap<PathBuf, (bool, u64, Option<std::time::SystemTime>)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            if e.path() == skip {
                continue;
            }
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            out.insert(e.path(), (m.is_dir(), m.len(), m.modified().ok()));
            if m.is_dir() {
                stack.push(e.path());
            }
        }
    }
    out
}

fn manifest_map(p: &PreparedSnapshot) -> BTreeMap<String, String> {
    p.manifest
        .entries
        .iter()
        .map(|e| (e.path.clone(), e.sha256.clone()))
        .collect()
}

#[test]
fn stable_fixture_syncs_once_then_copies_only_what_changed() {
    let env = Env::new();
    // Straight from the fixture (read only): the second sync copies nothing.
    let fixture = fixture("multi-file");
    let before = listing(&fixture, Path::new("/nonexistent"));
    let a = env.prepare(&fixture, "main.tex", "b1");
    assert_eq!(
        (a.stats.copied, a.stats.unchanged, a.stats.deleted),
        (4, 0, 0)
    );
    let b = env.prepare(&fixture, "main.tex", "b2");
    assert_eq!(
        (b.stats.copied, b.stats.unchanged, b.stats.deleted),
        (0, 4, 0)
    );
    assert_eq!(b.stats.attempts, 1);
    assert_eq!(
        listing(&fixture, Path::new("/nonexistent")),
        before,
        "the fixture is never written"
    );
    assert_eq!(manifest_map(&b), files(&fixture, &[]));

    // A copy: edit one file, remove another; auxiliaries survive.
    let root = env.project("multi-file");
    copy_tree(&fixture, &root);
    let first = env.prepare(&root, "main.tex", "b3");
    assert_eq!(
        first.stats.copied, 0,
        "same content, same Main Document: same snapshot"
    );
    std::fs::write(first.out_dir.join("main.aux"), "aux").unwrap();
    write(&root, "chapters/intro.tex", "\\section{Changed}\n");
    let edited = env.prepare(&root, "main.tex", "b4");
    assert_eq!((edited.stats.copied, edited.stats.unchanged), (1, 3));
    assert_eq!(
        std::fs::read_to_string(edited.src_dir.join("chapters/intro.tex")).unwrap(),
        "\\section{Changed}\n"
    );
    std::fs::remove_file(root.join("refs.bib")).unwrap();
    let removed = env.prepare(&root, "main.tex", "b5");
    assert_eq!((removed.stats.copied, removed.stats.deleted), (0, 1));
    assert!(!removed.src_dir.join("refs.bib").exists());
    assert_eq!(
        std::fs::read_to_string(removed.out_dir.join("main.aux")).unwrap(),
        "aux",
        "the output directory is never copied into or deleted from"
    );
    assert_eq!(files(&removed.src_dir, &[OUT_DIR]), files(&root, &[]));
    assert_eq!(manifest_map(&removed), files(&root, &[]));
}

#[test]
fn what_a_build_left_in_the_snapshot_is_undone() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "\\documentclass{article}");
    write(&root, "img/a.png", "png");
    let p = env.prepare(&root, "main.tex", "b1");
    // TeX may write anywhere under its cwd: a stray file, an overwritten source.
    write(&p.src_dir, "stray.txt", "x");
    write(&p.src_dir, "_minted-main/x.pyg", "x");
    write(&p.src_dir, "main.tex", "OVERWRITTEN BY A BUILD");
    std::os::unix::fs::symlink("/etc", p.src_dir.join("img/etc")).unwrap();
    // A link inside a directory that is removed whole is unlinked, never followed.
    let outside = env.project("outside");
    write(&outside, "keep.txt", "keep");
    std::os::unix::fs::symlink(&outside, p.src_dir.join("_minted-main/out")).unwrap();
    let q = env.prepare(&root, "main.tex", "b2");
    assert_eq!(q.stats.copied, 1, "the overwritten source is copied again");
    assert_eq!(q.stats.deleted, 3);
    assert_eq!(files(&q.src_dir, &[OUT_DIR]), files(&root, &[]));
    assert!(Path::new("/etc").exists());
    assert_eq!(
        std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn a_file_mutated_between_hashing_and_copying_is_retried_once_then_typed() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "v1");
    write(&root, "other.tex", "o");
    let p = env.prepare(&root, "main.tex", "b1");
    write(&root, "main.tex", "v2");

    // Every attempt sees main.tex change right before it is copied.
    let n = Arc::new(AtomicU64::new(0));
    let (r, c) = (root.clone(), n.clone());
    *env.store.before_copy.lock().unwrap() = Some(Arc::new(move |path: &str| {
        if path == "main.tex" {
            let i = c.fetch_add(1, Ordering::SeqCst);
            std::fs::write(r.join("main.tex"), format!("mutated {i}")).unwrap();
        }
    }));
    let err = env
        .store
        .prepare(&job(&root, "main.tex", "b2", false), &Cancel::default())
        .unwrap_err();
    assert_eq!(
        err,
        SnapshotError::SourceChanged {
            path: "main.tex".into()
        }
    );
    assert_eq!(n.load(Ordering::SeqCst), 2, "one retry");
    assert!(err.retryable() && err.error_code() == "CONFLICT");
    assert!(
        env.store.read_manifest(&pid(), "b2").is_err(),
        "no manifest for bytes that were not copied"
    );
    assert_eq!(
        std::fs::read_to_string(p.src_dir.join("main.tex")).unwrap(),
        "v1",
        "the snapshot keeps the last verified copy"
    );

    // It changes once: the retry copies the final bytes and the manifest describes them.
    let (r, once) = (root.clone(), Arc::new(AtomicU64::new(0)));
    *env.store.before_copy.lock().unwrap() = Some(Arc::new(move |path: &str| {
        if path == "main.tex" && once.fetch_add(1, Ordering::SeqCst) == 0 {
            std::fs::write(r.join("main.tex"), "final").unwrap();
        }
    }));
    let ok = env.prepare(&root, "main.tex", "b3");
    assert_eq!(ok.stats.attempts, 2);
    assert_eq!(
        std::fs::read_to_string(ok.src_dir.join("main.tex")).unwrap(),
        "final"
    );
    assert_eq!(manifest_map(&ok), files(&ok.src_dir, &[OUT_DIR]));
    assert_eq!(manifest_map(&ok), files(&root, &[]));
}

#[test]
fn a_change_elsewhere_during_the_pass_triggers_the_retry() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "a.tex", "a");
    write(&root, "main.tex", "m");
    // While main.tex is copied, an already handled file changes: the verify pass sees it.
    let (r, once) = (root.clone(), Arc::new(AtomicU64::new(0)));
    *env.store.before_copy.lock().unwrap() = Some(Arc::new(move |path: &str| {
        if path == "main.tex" && once.fetch_add(1, Ordering::SeqCst) == 0 {
            std::fs::write(r.join("a.tex"), "a changed later").unwrap();
        }
    }));
    let p = env.prepare(&root, "main.tex", "b1");
    assert_eq!(p.stats.attempts, 2);
    assert_eq!(manifest_map(&p), files(&root, &[]));
    assert_eq!(files(&p.src_dir, &[OUT_DIR]), files(&root, &[]));
}

#[test]
fn links_vcs_special_files_and_metadata_are_skipped_a_pdf_asset_is_copied() {
    let env = Env::new();
    let root = env.project("p");
    let outside = env.project("outside");
    write(&outside, "secret.tex", "SECRET");
    write(&root, "main.tex", "\\documentclass{article}");
    write(&root, "figs/plot.pdf", "%PDF-1.5 asset");
    write(&root, ".git/HEAD", "ref: refs/heads/main");
    write(&root, ".svn/x", "x");
    write(&root, "node_modules/pkg/index.tex", "x");
    write(&root, "sub/_latex-editor-out/old.aux", "x");
    write(&root, ".DS_Store", "x");
    write(&root, ".main.tex.tmp-12-3", "half-saved");
    std::os::unix::fs::symlink(outside.join("secret.tex"), root.join("secret.tex")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("outside-dir")).unwrap();
    std::os::unix::fs::symlink("main.tex", root.join("alias.tex")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(root.join("sock")).unwrap();
    let fifo = std::process::Command::new("mkfifo")
        .arg(root.join("pipe"))
        .status()
        .is_ok_and(|s| s.success());

    let cache = env.tmp.path().join("cache");
    let before = listing(env.tmp.path(), &cache);
    let p = env.prepare(&root, "main.tex", "b1");
    let snap = files(&p.src_dir, &[OUT_DIR]);
    assert_eq!(
        snap.keys().map(String::as_str).collect::<Vec<_>>(),
        ["figs/plot.pdf", "main.tex"],
        "{snap:?}"
    );
    assert_eq!(
        p.stats.skipped,
        4 + usize::from(fifo),
        "3 links, the socket (and the FIFO)"
    );
    assert_eq!(
        listing(env.tmp.path(), &cache),
        before,
        "nothing is written outside the cache directory"
    );
    assert_eq!(
        std::fs::read_to_string(outside.join("secret.tex")).unwrap(),
        "SECRET"
    );
    // And nothing the snapshot wrote is a link or leads outside the cache.
    for e in listing(&cache, Path::new("/nonexistent")).keys() {
        assert!(
            !std::fs::symlink_metadata(e)
                .unwrap()
                .file_type()
                .is_symlink(),
            "{e:?}"
        );
    }
}

#[test]
fn limits_raise_limit_exceeded() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "m");
    for i in 0..10_000 {
        write(&root, &format!("many/f{i:05}.tex"), "");
    }
    let err = env
        .store
        .prepare(&job(&root, "main.tex", "b1", false), &Cancel::default())
        .unwrap_err();
    assert_eq!(
        err,
        SnapshotError::LimitExceeded(SnapshotLimit::Files(10_000))
    );
    assert_eq!(err.error_code(), "LIMIT_EXCEEDED");
    assert!(err.to_string().contains("10000 files"));

    let big = env.project("big");
    write(&big, "main.tex", "m");
    // Sparse: the size is checked before anything is read.
    let f = std::fs::File::create(big.join("data.bin")).unwrap();
    f.set_len(512 * 1024 * 1024).unwrap();
    let err = env
        .store
        .prepare(&job(&big, "main.tex", "b2", false), &Cancel::default())
        .unwrap_err();
    assert_eq!(
        err,
        SnapshotError::LimitExceeded(SnapshotLimit::Bytes(512 * 1024 * 1024))
    );

    let small =
        SnapshotStore::new(env.tmp.path().join("cache2"), Arc::default()).with_limits(Limits {
            max_files: 2,
            max_bytes: 1 << 20,
        });
    let three = env.project("three");
    for n in ["a.tex", "b.tex", "main.tex"] {
        write(&three, n, "x");
    }
    assert_eq!(
        small.prepare(&job(&three, "main.tex", "b3", false), &Cancel::default()),
        Err(SnapshotError::LimitExceeded(SnapshotLimit::Files(2)))
    );
}

#[test]
fn cancel_mid_copy_stops_promptly_and_leaves_a_usable_snapshot() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "m");
    for i in 0..30 {
        write(&root, &format!("ch/{i:02}.tex"), format!("chapter {i}"));
    }
    let cancel = Cancel::default();
    let (c, n) = (cancel.clone(), Arc::new(AtomicU64::new(0)));
    *env.store.before_copy.lock().unwrap() = Some(Arc::new(move |_: &str| {
        if n.fetch_add(1, Ordering::SeqCst) == 5 {
            c.cancel();
        }
    }));
    let t = Instant::now();
    let err = env
        .store
        .prepare(&job(&root, "main.tex", "b1", false), &cancel)
        .unwrap_err();
    assert_eq!(err, SnapshotError::Canceled);
    assert!(t.elapsed() < Duration::from_secs(2));
    assert!(env.store.read_manifest(&pid(), "b1").is_err());
    assert!(
        !env.store.locks().is_held(pid().as_str()),
        "the lock is released"
    );

    *env.store.before_copy.lock().unwrap() = None;
    let p = env.prepare(&root, "main.tex", "b2");
    assert_eq!(
        p.stats.copied,
        31 - 6,
        "what the canceled pass copied is kept"
    );
    assert_eq!(files(&p.src_dir, &[OUT_DIR]), files(&root, &[]));

    // Canceled while waiting for the operation lock.
    let locks = env.store.locks().clone();
    let guard = locks.acquire(pid().as_str(), &Cancel::default()).unwrap();
    let cancel = Cancel::default();
    cancel.cancel();
    assert_eq!(
        env.store
            .prepare(&job(&root, "main.tex", "b3", false), &cancel),
        Err(SnapshotError::Canceled)
    );
    drop(guard);
}

#[test]
fn preparation_holds_the_operation_lock_and_releases_it_before_returning() {
    let env = Arc::new(Env::new());
    let root = env.project("p");
    write(&root, "main.tex", "m");
    let guard = env
        .store
        .locks()
        .acquire(pid().as_str(), &Cancel::default())
        .unwrap();
    let (e, r) = (env.clone(), root.clone());
    let t = std::thread::spawn(move || e.prepare(&r, "main.tex", "b1"));
    std::thread::sleep(Duration::from_millis(150));
    assert!(!t.is_finished(), "waits for the Project's operation lock");
    drop(guard);
    let p = t.join().unwrap();
    assert_eq!(p.stats.copied, 1);
    assert!(!env.store.locks().is_held(pid().as_str()));
}

#[test]
fn manifest_round_trips_and_matches_the_snapshot() {
    let env = Env::new();
    let root = env.project("p");
    copy_tree(&fixture("multi-file"), &root);
    let mut j = job(
        &root,
        "main.tex",
        "0f8fad5b-d9cb-469f-a165-70867728950e",
        false,
    );
    j.plan.engine = Engine::Lualatex;
    j.plan.shell_escape = ShellEscape::Restricted;
    // The versions the last detection reported go into the manifest (M4-03).
    j.plan.toolchain.versions.latexmk = Some("Latexmk 4.88".into());
    let p = env.store.prepare(&j, &Cancel::default()).unwrap();
    assert_eq!(
        p.manifest_key,
        "artifacts/0f8fad5b-d9cb-469f-a165-70867728950e/manifest.json"
    );
    let back = env.store.read_manifest(&pid(), &j.build_id).unwrap();
    assert_eq!(back, p.manifest);
    assert_eq!(parse_manifest(&manifest_json(&back)).unwrap(), back);
    assert_eq!(
        manifest_map(&p),
        files(&p.src_dir, &[OUT_DIR]),
        "entries match the files on disk"
    );
    let raw: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            env.tmp
                .path()
                .join("cache/projects")
                .join(pid().as_str())
                .join(&p.manifest_key),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(raw["schemaVersion"], 1);
    assert_eq!(raw["rootTex"], "main.tex");
    assert_eq!(raw["engine"], "lualatex");
    assert_eq!(raw["shellEscape"], "restricted");
    assert_eq!(
        raw["tools"],
        serde_json::json!({ "latexmk": "Latexmk 4.88", "engine": null })
    );
    let key = main_key("main.tex");
    assert_eq!(raw["snapshotRootKey"], format!("main/{key}/src"));
    assert_eq!(
        raw["outputRootKey"],
        format!("main/{key}/src/_latex-editor-out")
    );
    // Only what the backend writes is accepted.
    for bad in [
        raw.to_string().replace("\"lualatex\"", "\"sh\""),
        raw.to_string()
            .replace("chapters/intro.tex", "../intro.tex"),
        raw.to_string()
            .replace("\"schemaVersion\":1", "\"schemaVersion\":2"),
    ] {
        assert!(parse_manifest(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn main_keys_are_stable_unique_single_components() {
    let mains = [
        "main.tex",
        "Main.tex",
        "thesis/main.tex",
        "thesis/main.ltx",
        "capítulos/tésis final.tex",
        "a b/c d.tex",
    ];
    let keys: Vec<String> = mains.iter().map(|m| main_key(m)).collect();
    assert_eq!(
        keys.iter().collect::<HashSet<_>>().len(),
        mains.len(),
        "{keys:?}"
    );
    assert_eq!(main_key("thesis/main.tex"), keys[2], "stable");
    let cm = CacheManager::new(PathBuf::from("/cache"));
    for k in &keys {
        assert!(cm.main_dir(&pid(), k).is_ok(), "{k}");
    }
    assert!(keys[0].starts_with("main-"));

    // Two Main Documents of one Project: two snapshots, two output directories.
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "a");
    write(&root, "thesis/main.tex", "b");
    let a = env.prepare(&root, "main.tex", "b1");
    let b = env.prepare(&root, "thesis/main.tex", "b2");
    assert_ne!(a.src_dir, b.src_dir);
    assert_ne!(a.manifest.main_key, b.manifest.main_key);
}

#[test]
fn unicode_spaces_and_a_main_document_in_a_subdirectory() {
    let env = Env::new();
    // Straight from the Unicode fixture.
    let u = fixture("unicode");
    let p = env.prepare(&u, "main.tex", "b1");
    assert_eq!(files(&p.src_dir, &[OUT_DIR]), files(&u, &[]));

    let root = env.project("Tésis con espacios");
    copy_tree(&u, &root.join("capítulo uno"));
    write(&root, "shared/macros ñ.tex", "\\newcommand{\\x}{x}");
    write(&root, "capítulo uno/figuras/gráfico 1.pdf", "%PDF-1.4");
    let p = env.prepare(&root, "capítulo uno/main.tex", "b2");
    assert_eq!(files(&p.src_dir, &[OUT_DIR]), files(&root, &[]));
    assert_eq!(p.cwd, p.src_dir.join("capítulo uno"));
    assert_eq!(
        (p.root_rel.as_str(), p.out_dir_rel.as_str()),
        ("main.tex", OUT_DIR)
    );
    assert_eq!(p.out_dir, p.src_dir.join("capítulo uno/_latex-editor-out"));
    assert!(p.out_dir.is_dir());
    assert!(
        !p.src_dir.join(OUT_DIR).exists(),
        "no output directory at the snapshot root"
    );
    assert!(p.cwd.join(&p.root_rel).is_file());
    assert_eq!(
        p.manifest.output_root_key,
        format!(
            "main/{}/src/capítulo uno/_latex-editor-out",
            p.manifest.main_key
        )
    );
    let again = env.prepare(&root, "capítulo uno/main.tex", "b3");
    assert_eq!(again.stats.copied, 0);
}

#[test]
fn clean_and_rebuild_empties_only_the_output_directory() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "thesis/main.tex", "\\documentclass{article}");
    write(&root, "thesis/refs.bib", "@book{a}");
    let p = env.prepare(&root, "thesis/main.tex", "b1");
    write(&p.out_dir, "main.aux", "corrupt");
    write(&p.out_dir, "sub/main.bbl", "x");
    let sources = files(&p.src_dir, &[OUT_DIR]);

    let c = env
        .store
        .prepare(
            &job(&root, "thesis/main.tex", "b2", true),
            &Cancel::default(),
        )
        .unwrap();
    assert!(c.stats.cleaned);
    assert_eq!(c.stats.copied, 0);
    assert!(c.out_dir.is_dir());
    assert_eq!(
        std::fs::read_dir(&c.out_dir).unwrap().count(),
        0,
        "the next Build starts cold"
    );
    assert_eq!(files(&c.src_dir, &[OUT_DIR]), sources, "sources untouched");
    assert_eq!(files(&root, &[]).len(), 2, "the Project Folder untouched");

    // Outside a Build, under the operation lock.
    write(&c.out_dir, "main.log", "x");
    assert!(
        env.store
            .clean(&pid(), &root, "thesis/main.tex", &Cancel::default())
            .unwrap()
    );
    assert_eq!(std::fs::read_dir(&c.out_dir).unwrap().count(), 0);
    assert_eq!(files(&c.src_dir, &[OUT_DIR]), sources);
    assert!(
        !env.store
            .clean(&pid(), &root, "never-built.tex", &Cancel::default())
            .unwrap()
    );
    let plain = env.prepare(&root, "thesis/main.tex", "b3");
    assert!(!plain.stats.cleaned);
}

#[test]
fn another_engine_or_shell_escape_mode_starts_from_an_empty_output_directory() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "\\documentclass{article}");
    let build = |id: &str, engine: Engine, shell_escape: ShellEscape| {
        let mut j = job(&root, "main.tex", id, false);
        j.plan.engine = engine;
        j.plan.shell_escape = shell_escape;
        let p = env.store.prepare(&j, &Cancel::default()).unwrap();
        let cleaned = p.stats.cleaned;
        let aux = std::fs::read_dir(&p.out_dir).unwrap().count();
        write(&p.out_dir, "main.aux", "aux");
        (cleaned, aux)
    };
    assert_eq!(build("b1", Engine::Pdflatex, ShellEscape::Off), (false, 0));
    assert_eq!(
        build("b2", Engine::Pdflatex, ShellEscape::Off),
        (false, 1),
        "same mode: auxiliaries kept"
    );
    assert_eq!(
        build("b3", Engine::Pdflatex, ShellEscape::Restricted),
        (true, 0),
        "latexmk would not rerun for a changed -latexoption"
    );
    assert_eq!(
        build("b4", Engine::Pdflatex, ShellEscape::Restricted),
        (false, 1)
    );
    assert_eq!(
        build("b5", Engine::Xelatex, ShellEscape::Restricted),
        (true, 0)
    );
    // An unreadable record, or none next to outputs, is an unknown mode: cleaned.
    let mode_file = env
        .store
        .main_dir(&pid(), "main.tex")
        .unwrap()
        .join("output-mode.json");
    std::fs::write(&mode_file, "{not json").unwrap();
    assert_eq!(
        build("b6", Engine::Xelatex, ShellEscape::Restricted),
        (true, 0)
    );
    assert_eq!(
        build("b7", Engine::Xelatex, ShellEscape::Restricted),
        (false, 1)
    );
    std::fs::remove_file(&mode_file).unwrap();
    assert_eq!(
        build("b8", Engine::Xelatex, ShellEscape::Restricted),
        (true, 0)
    );
    assert_eq!(
        build("b9", Engine::Xelatex, ShellEscape::Restricted),
        (false, 1)
    );
}

#[test]
fn the_cache_inside_the_project_folder_is_never_copied() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("home");
    write(&root, "main.tex", "m");
    let store = SnapshotStore::new(root.join("Library/Caches/app"), Arc::default());
    let p = store
        .prepare(&job(&root, "main.tex", "b1", false), &Cancel::default())
        .unwrap();
    let again = store
        .prepare(&job(&root, "main.tex", "b2", false), &Cancel::default())
        .unwrap();
    assert_eq!(again.stats.copied, 0);
    assert_eq!(
        files(&p.src_dir, &[OUT_DIR]).keys().collect::<Vec<_>>(),
        ["main.tex"]
    );
}

#[test]
fn a_missing_main_document_fails_before_touching_the_snapshot() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "m");
    std::os::unix::fs::symlink("main.tex", root.join("link.tex")).unwrap();
    for main in ["gone.tex", "link.tex", "../x.tex"] {
        assert_eq!(
            env.store
                .prepare(&job(&root, main, "b1", false), &Cancel::default()),
            Err(SnapshotError::MainDocumentMissing),
            "{main}"
        );
    }
}

// ---- Review fixes (M4-02) ----

#[test]
fn a_file_named_like_the_output_directory_never_breaks_the_build() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "m");
    write(&root, "_latex-editor-out", "a stray file");
    write(&root, "thesis/main.tex", "t");
    write(&root, "thesis/_latex-editor-out", "another stray file");
    let p = env.prepare(&root, "main.tex", "b1");
    assert!(p.out_dir.is_dir());
    let t = env.prepare(&root, "thesis/main.tex", "b2");
    assert!(t.out_dir.is_dir());
    assert!(!t.src_dir.join("_latex-editor-out").exists());
    // A stale non-directory where the output directory must be is replaced.
    std::fs::remove_dir_all(&t.out_dir).unwrap();
    std::fs::write(&t.out_dir, "stale").unwrap();
    let again = env.prepare(&root, "thesis/main.tex", "b3");
    assert!(again.out_dir.is_dir());
    assert_eq!(again.stats.deleted, 1);
}

#[test]
fn output_and_excluded_names_match_in_any_letter_case() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "m");
    write(
        &root,
        "_Latex-Editor-Out/x.tex",
        "would land in the real output directory",
    );
    write(&root, "Node_Modules/pkg/y.tex", "y");
    write(&root, ".HG/z", "z");
    write(&root, "sub/.ds_store", "metadata");
    let p = env.prepare(&root, "main.tex", "b1");
    assert_eq!(
        files(&p.src_dir, &[])
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["main.tex"]
    );
    assert_eq!(std::fs::read_dir(&p.out_dir).unwrap().count(), 0);
}

#[test]
fn paths_that_fold_together_are_a_typed_error() {
    assert_eq!(find_collision(["a/main.tex", "b.tex"]), None);
    assert_eq!(
        find_collision(["Fig.png", "main.tex", "fig.png"]),
        Some(("Fig.png".into(), "fig.png".into()))
    );
    assert_eq!(
        find_collision(["Cap/a.tex", "cap/b.tex"]),
        Some(("Cap".into(), "cap".into())),
        "folders that would merge"
    );
    assert_eq!(
        find_collision(["Ñ.tex", "ñ.tex"]),
        Some(("Ñ.tex".into(), "ñ.tex".into()))
    );
    let e = SnapshotError::NameCollision {
        first: "A.tex".into(),
        second: "a.tex".into(),
    };
    assert_eq!((e.error_code(), e.retryable()), ("PATH_DENIED", false));
}

#[test]
fn a_main_document_stored_in_another_spelling_is_found() {
    let env = Env::new();
    let root = env.project("p");
    let nfd = "capi\u{301}tulo/te\u{301}sis.tex";
    let nfc = "cap\u{ed}tulo/t\u{e9}sis.tex";
    write(&root, nfd, "\\documentclass{article}");
    let a = env.prepare(&root, nfc, "b1");
    assert_eq!(a.manifest.root_tex, nfc, "as requested (build.root_tex)");
    assert_eq!(a.manifest.entries[0].path, nfd, "entries as listed");
    assert_eq!(a.root_rel, "te\u{301}sis.tex");
    assert!(a.cwd.join(&a.root_rel).is_file());
    // The same snapshot whatever the spelling, and the letter case on this volume.
    let b = env.prepare(&root, nfd, "b2");
    assert_eq!((b.src_dir.clone(), b.stats.copied), (a.src_dir.clone(), 0));
    let case_insensitive = root.join("CAPI\u{301}TULO").exists();
    if case_insensitive {
        let c = env.prepare(&root, "CAP\u{cd}TULO/T\u{c9}SIS.tex", "b3");
        assert_eq!((c.src_dir, c.stats.copied), (a.src_dir, 0));
    }
}

#[test]
fn a_long_file_name_is_copied() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "m");
    let long = format!("{}.tex", "x".repeat(250));
    write(&root, &long, "long");
    let p = env.prepare(&root, "main.tex", "b1");
    assert_eq!(
        std::fs::read_to_string(p.src_dir.join(&long)).unwrap(),
        "long"
    );
}

#[test]
fn a_same_size_change_with_a_coarse_mtime_is_caught_by_the_verify_pass() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "a.tex", "aaaa");
    write(&root, "main.tex", "m");
    // While main.tex is copied, a.tex changes to bytes of the same size and its
    // mtime is put back: what a whole-second mtime volume would show.
    let (r, once) = (root.clone(), Arc::new(AtomicU64::new(0)));
    *env.store.before_copy.lock().unwrap() = Some(Arc::new(move |path: &str| {
        if path == "main.tex" && once.fetch_add(1, Ordering::SeqCst) == 0 {
            let f = r.join("a.tex");
            let mtime = std::fs::metadata(&f).unwrap().modified().unwrap();
            std::fs::write(&f, "bbbb").unwrap();
            std::fs::File::options()
                .write(true)
                .open(&f)
                .unwrap()
                .set_modified(mtime)
                .unwrap();
        }
    }));
    let p = env.prepare(&root, "main.tex", "b1");
    assert_eq!(p.stats.attempts, 2);
    assert_eq!(
        std::fs::read_to_string(p.src_dir.join("a.tex")).unwrap(),
        "bbbb"
    );
    assert_eq!(manifest_map(&p), files(&root, &[]));
}

#[test]
fn discarding_a_manifest_keeps_an_artifact() {
    let env = Env::new();
    let root = env.project("p");
    write(&root, "main.tex", "m");
    env.prepare(&root, "main.tex", "b1");
    env.prepare(&root, "main.tex", "b2");
    let artifacts = env
        .tmp
        .path()
        .join("cache/projects")
        .join(pid().as_str())
        .join("artifacts");
    std::fs::write(artifacts.join("b2/main.pdf"), "%PDF").unwrap();
    env.store.discard(&pid(), "b1");
    env.store.discard(&pid(), "b2");
    env.store.discard(&pid(), "never-prepared");
    assert!(
        !artifacts.join("b1").exists(),
        "manifest-only directory removed"
    );
    assert!(artifacts.join("b2/main.pdf").exists());
    // M4-05: an Artifact keeps its manifest (Stale and SyncTeX need it).
    assert!(artifacts.join("b2/manifest.json").exists());
}

#[test]
fn a_failed_stale_scan_keeps_the_previous_scans_hashes() {
    let env = Env::new();
    let small =
        SnapshotStore::new(env.tmp.path().join("cache2"), Arc::default()).with_limits(Limits {
            max_files: 2,
            max_bytes: 1 << 20,
        });
    let root = env.project("p");
    write(&root, "main.tex", "m");
    write(&root, "a.tex", "a");
    let first = small.entries(&pid(), &root).unwrap();
    assert_eq!(first.len(), 2);
    let kept = |s: &SnapshotStore| {
        s.scans
            .lock()
            .unwrap()
            .get(pid().as_str())
            .map(|(scanned, _)| scanned.len())
    };
    assert_eq!(kept(&small), Some(2));
    // Over the limit: the scan fails, the previous one stays for the next.
    write(&root, "b.tex", "b");
    assert!(small.entries(&pid(), &root).is_err());
    assert_eq!(kept(&small), Some(2), "the previous scan was kept");
    std::fs::remove_file(root.join("b.tex")).unwrap();
    assert_eq!(small.entries(&pid(), &root).unwrap(), first);
}
