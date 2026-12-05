//! Project Folder lock across processes, and toolchain detection.
use security_guard::lock::{LockError, ProjectLock};
use security_guard::toolchain::{detect, probe, ToolState};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn holder(lock_dir: &Path, project: &Path) -> (std::process::Child, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lockholder")).arg(lock_dir).arg(project).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(c.stdout.take().unwrap()).read_line(&mut line).unwrap();
    (c, line.trim().to_owned())
}

#[test]
fn lock_is_exclusive_across_processes_and_never_stale() {
    let tmp = tempfile::tempdir().unwrap();
    let (locks, project, other) = (tmp.path().join("locks"), tmp.path().join("Tésis"), tmp.path().join("other"));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink(&project, tmp.path().join("alias")).unwrap();

    let (mut first, state) = holder(&locks, &project);
    assert_eq!(state, "LOCKED");
    let (_, second) = holder(&locks, &project);
    assert!(second.starts_with("NOT-LOCKED"), "second process: {second}");
    assert!(matches!(ProjectLock::acquire(&locks, &project), Err(LockError::Held)), "same folder from this process");
    assert!(matches!(ProjectLock::acquire(&locks, &tmp.path().join("alias")), Err(LockError::Held)), "same folder through a symlinked path");
    assert!(ProjectLock::acquire(&locks, &other).is_ok(), "another folder is independent");
    assert!(!std::fs::read_dir(&project).unwrap().any(|_| true), "nothing written into the Project Folder");

    first.kill().unwrap(); // SIGKILL: no cleanup code runs
    first.wait().unwrap();
    let l = ProjectLock::acquire(&locks, &project);
    println!("PROBE lock: second process refused; after SIGKILL of the holder the lock is free again = {}", l.is_ok());
    assert!(l.is_ok(), "no stale lock after a crash");
}

fn fixture_texbin() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/missing-tool/texbin")
}

#[test]
fn detects_ready_missing_and_invalid_tools() {
    let r = detect(&fixture_texbin());
    for (t, s) in &r {
        println!("PROBE missing-tool fixture {t}: {s:?}");
    }
    let get = |t: &str| r.iter().find(|(n, _)| *n == t).unwrap().1.clone();
    assert!(matches!(get("latexmk"), ToolState::Ready { .. }));
    assert!(matches!(get("pdflatex"), ToolState::Ready { .. }));
    assert_eq!(get("xelatex"), ToolState::Missing);
    assert!(matches!(get("biber"), ToolState::Invalid { reason } if reason.contains("lipo")), "present but broken");
    assert!(matches!(get("bibtex"), ToolState::Invalid { .. }), "not executable");
    let slow = probe(&fixture_texbin(), "slowtex", "--version", Duration::from_secs(1));
    println!("PROBE hanging tool: {slow:?}");
    assert!(matches!(slow, ToolState::Invalid { reason } if reason.contains("no answer")));
}

#[test]
fn real_tex_live() {
    let dir = Path::new("/Library/TeX/texbin");
    if !dir.exists() {
        return;
    }
    for (t, s) in detect(dir) {
        println!("PROBE TeX Live {t}: {s:?}");
    }
}
