//! Path policy against the `malicious-path` fixture and a symlink-swap race.
//! Lines starting with `PROBE` are evidence for FINDINGS.md.

use security_guard::paths::{naive, Kind, PathError, ProjectFs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures").join(name)
}

fn copy(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy(&e.path(), &to) } else { std::fs::copy(e.path(), to).unwrap(); }
    }
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| {
        let e = e.unwrap();
        (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap_or_default())
    }).collect();
    v.sort();
    v
}

#[test]
fn malicious_path_fixture_never_escapes() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    let outside = tmp.path().join("outside");
    copy(&fixture("malicious-path"), &project);
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.tex"), "SECRET").unwrap();
    let attacks: serde_json::Value = serde_json::from_slice(&std::fs::read(project.join("attacks.json")).unwrap()).unwrap();
    for (link, target) in attacks["symlinks"].as_object().unwrap() {
        let target = target.as_str().unwrap().replace("<outside>", &outside.display().to_string());
        std::os::unix::fs::symlink(target, project.join(link)).unwrap();
    }
    let before = snapshot(&outside);
    let fs = ProjectFs::open(&project).unwrap();

    let mut refused = 0;
    for p in attacks["lexical"].as_array().unwrap().iter().chain(attacks["through_symlinks"].as_array().unwrap()) {
        let p = p.as_str().unwrap();
        let r = fs.read(p);
        let w = fs.write_atomic(p, b"PWNED");
        assert!(!matches!(&r, Ok(b) if b == b"SECRET"), "{p:?}: read the outside secret");
        assert!(r.is_err() && w.is_err(), "{p:?}: read={r:?} write={w:?}");
        refused += 1;
        println!("PROBE refused {p:?}: read={:?} write={:?}", r.unwrap_err(), w.unwrap_err());
    }
    assert_eq!(snapshot(&outside), before, "nothing outside the Project Folder changed");
    assert_eq!(std::fs::read_link(project.join("inside-link.tex")).unwrap(), Path::new("main.tex"), "symlinks are left untouched");

    // Legitimate operations still work, and symlinks are listed as non-editable.
    fs.write_atomic("chapters/intro.tex", "Edited.\n".as_bytes()).unwrap();
    assert_eq!(fs.read("chapters/intro.tex").unwrap(), b"Edited.\n");
    fs.write_atomic("archivo nuevo.tex", b"x").unwrap();
    let listing = fs.list().unwrap();
    let links: Vec<_> = listing.iter().filter(|(_, k)| *k == Kind::Symlink).map(|(p, _)| p.as_str()).collect();
    println!("PROBE {refused} attacks refused; outside unchanged; symlinks listed as non-editable: {links:?}");
    assert_eq!(links.len(), 5);
}

#[test]
fn unicode_and_spaces_are_allowed() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("capítulos")).unwrap();
    let fs = ProjectFs::open(tmp.path()).unwrap();
    fs.write_atomic("capítulos/sección con espacios.tex", "ñ\n".as_bytes()).unwrap();
    assert_eq!(fs.read("capítulos/sección con espacios.tex").unwrap(), "ñ\n".as_bytes());
    assert_eq!(fs.read("capítulos/missing.tex").unwrap_err(), PathError::NotFound);
}

struct RaceResult { attempts: u64, ok: u64, refused_reads: u64, escaped_reads: u64, escaped_writes: u64, swaps: u64 }

/// An attacker swaps `chapters/` for a symlink to `outside/` in a tight loop
/// while the victim reads and writes `chapters/a.tex`.
fn race(guarded: bool, dur: Duration) -> RaceResult {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(project.join("chapters")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(project.join("chapters/a.tex"), "inside").unwrap();
    std::fs::write(outside.join("a.tex"), "SECRET").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let attacker = {
        let (project, outside, stop) = (project.clone(), outside.clone(), stop.clone());
        std::thread::spawn(move || {
            let (real, link) = (project.join("chapters.real"), project.join("chapters"));
            let mut swaps = 0u64;
            while !stop.load(Ordering::Relaxed) {
                if std::fs::rename(&link, &real).is_ok() {
                    let _ = std::os::unix::fs::symlink(&outside, &link);
                    std::thread::sleep(Duration::from_micros(30));
                    let _ = std::fs::remove_file(&link);
                    let _ = std::fs::rename(&real, &link);
                    std::thread::sleep(Duration::from_micros(30));
                    swaps += 1;
                }
            }
            swaps
        })
    };
    let fs = ProjectFs::open(&project).unwrap();
    let mut r = RaceResult { attempts: 0, ok: 0, refused_reads: 0, escaped_reads: 0, escaped_writes: 0, swaps: 0 };
    let end = Instant::now() + dur;
    while Instant::now() < end {
        r.attempts += 1;
        let read = if guarded { fs.read("chapters/a.tex").ok() } else { naive::read(&project, "chapters/a.tex").ok() };
        if read.is_none() {
            r.refused_reads += 1;
        }
        if read.as_deref() == Some(b"SECRET") {
            r.escaped_reads += 1;
        }
        let w = if guarded { fs.write_atomic("chapters/a.tex", b"victim").is_ok() } else { naive::write(&project, "chapters/a.tex", b"victim").is_ok() };
        if w {
            r.ok += 1;
        }
        if std::fs::read(outside.join("a.tex")).unwrap() != b"SECRET" {
            r.escaped_writes += 1;
            std::fs::write(outside.join("a.tex"), "SECRET").unwrap();
        }
    }
    stop.store(true, Ordering::Relaxed);
    r.swaps = attacker.join().unwrap();
    // Temp files must not leak outside either.
    let stray = std::fs::read_dir(&outside).unwrap().count() - 1;
    r.escaped_writes += stray as u64;
    r
}

/// Deterministic version of the race: the swap lands exactly in the window.
#[test]
fn swap_inside_the_window() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(project.join("chapters")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("a.tex"), "SECRET").unwrap();
    let swap = || {
        std::fs::rename(project.join("chapters"), project.join("chapters.real")).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("chapters")).unwrap();
    };
    naive::write_with(&project, "chapters/a.tex", b"victim", swap).unwrap();
    let naive_escaped = std::fs::read(outside.join("a.tex")).unwrap() == b"victim";
    println!("PROBE naive check-then-use with the swap inside the window: write landed outside = {naive_escaped}");
    assert!(naive_escaped, "the naive pattern is exploitable");

    // ProjectFs: same swap, but after the parent directory handle exists it cannot matter;
    // and a swap before the call is refused as a symlink.
    std::fs::write(outside.join("a.tex"), "SECRET").unwrap();
    std::fs::remove_file(project.join("chapters")).unwrap();
    std::fs::rename(project.join("chapters.real"), project.join("chapters")).unwrap();
    let fs = ProjectFs::open(&project).unwrap();
    let dir = cap_std::fs::Dir::open_ambient_dir(project.join("chapters"), cap_std::ambient_authority()).unwrap();
    std::fs::rename(project.join("chapters"), project.join("chapters.real")).unwrap();
    std::os::unix::fs::symlink(&outside, project.join("chapters")).unwrap();
    dir.write("a.tex", b"via-handle").unwrap();
    assert_eq!(std::fs::read(project.join("chapters.real/a.tex")).unwrap(), b"via-handle", "a directory handle keeps pointing at the original directory");
    assert_eq!(fs.write_atomic("chapters/a.tex", b"victim"), Err(PathError::Symlink));
    assert_eq!(std::fs::read(outside.join("a.tex")).unwrap(), b"SECRET");
    println!("PROBE ProjectFs: handle opened before the swap still writes inside; path through the swapped symlink refused (Symlink)");
}

#[test]
fn symlink_swap_race() {
    let naive = race(false, Duration::from_secs(3));
    println!("PROBE race naive (canonicalize + prefix check + std::fs): {} swaps, {} attempts, {} reads refused, {} writes ok, {} reads escaped, {} writes escaped", naive.swaps, naive.attempts, naive.refused_reads, naive.ok, naive.escaped_reads, naive.escaped_writes);
    let guarded = race(true, Duration::from_secs(3));
    println!("PROBE race ProjectFs (cap-std handles, no-follow): {} swaps, {} attempts, {} reads refused, {} writes ok, {} reads escaped, {} writes escaped", guarded.swaps, guarded.attempts, guarded.refused_reads, guarded.ok, guarded.escaped_reads, guarded.escaped_writes);
    assert_eq!((guarded.escaped_reads, guarded.escaped_writes), (0, 0));
    assert!(guarded.ok > 0, "legitimate writes still succeed between swaps");
}
