//! Process-tree termination on macOS. `PROBE` lines are evidence.
#![cfg(target_os = "macos")]

use security_guard::procs::{alive, terminate, Strategy};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Spawns `/bin/sh -c script` as a process-group leader and waits until it
/// has written the pids in `pidfile` (one per line, `count` of them).
fn spawn(script: &str, pidfile: &Path, count: usize) -> (std::process::Child, Vec<i32>) {
    let child = Command::new("/bin/sh").arg("-c").arg(script).process_group(0).spawn().unwrap();
    for _ in 0..200 {
        if let Ok(s) = std::fs::read_to_string(pidfile) {
            let pids: Vec<i32> = s.lines().filter_map(|l| l.trim().parse().ok()).collect();
            if pids.len() >= count {
                std::thread::sleep(Duration::from_millis(100));
                return (child, pids);
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("helper did not start: {script}");
}

fn cleanup(pids: &[i32]) {
    for &p in pids {
        // SAFETY: plain syscall on pids this test created.
        unsafe { libc::kill(p, libc::SIGKILL) };
    }
}

fn case(name: &str, script_body: &str, count: usize, strategy: Strategy) -> Vec<bool> {
    let tmp = tempfile::tempdir().unwrap();
    let pidfile = tmp.path().join("pids");
    let script = script_body.replace("PIDFILE", &pidfile.display().to_string());
    let (mut child, pids) = spawn(&script, &pidfile, count);
    assert!(pids.iter().all(|&p| alive(p)));
    let signalled = terminate(child.id() as i32, strategy, Duration::from_millis(500));
    let _ = child.wait();
    std::thread::sleep(Duration::from_millis(200));
    let survivors: Vec<bool> = pids.iter().map(|&p| alive(p)).collect();
    println!("PROBE {name} with {strategy:?}: descendants signalled individually={} survivors={:?}", signalled.len(),
        pids.iter().zip(&survivors).filter(|(_, s)| **s).map(|(p, _)| *p).collect::<Vec<_>>());
    cleanup(&pids);
    survivors
}

const PERL: &str = "/usr/bin/perl";

/// child → grandchild → great-grandchild that ignores SIGTERM, all in the group.
const DEEP: &str = "sh -c 'sh -c \"trap \\\"\\\" TERM; echo \\$\\$ >> PIDFILE; sleep 60\" & echo $! >> PIDFILE; wait' & wait";

/// A grandchild that leaves the process group with setsid() and ignores SIGTERM.
fn setsid_script() -> String {
    format!("{PERL} -e 'use POSIX; setsid(); $SIG{{TERM}}=\"IGNORE\"; open F, \">>PIDFILE\"; print F \"$$\\n\"; close F; sleep 60' & wait")
}

/// A double-forked daemon: the intermediate exits at once, so the daemon is
/// reparented to launchd before anyone can see it in our tree.
fn daemon_script() -> String {
    format!("{PERL} -e 'use POSIX; if (fork()==0) {{ setsid(); if (fork()==0) {{ open F, \">>PIDFILE\"; print F \"$$\\n\"; close F; sleep 60; exit }} exit }} sleep 60' & wait")
}

#[test]
fn deep_tree_in_the_group_is_killed_by_both_strategies() {
    for s in [Strategy::GroupOnly, Strategy::GroupAndTree] {
        let survivors = case("deep tree (TERM ignored)", DEEP, 2, s);
        assert!(survivors.iter().all(|a| !a), "{s:?}: survivor");
    }
}

#[test]
fn setsid_grandchild_escapes_the_group_but_not_the_tree_snapshot() {
    let group = case("setsid grandchild", &setsid_script(), 1, Strategy::GroupOnly);
    assert_eq!(group, vec![true], "documented limit of process groups");
    let tree = case("setsid grandchild", &setsid_script(), 1, Strategy::GroupAndTree);
    assert_eq!(tree, vec![false], "the tree snapshot catches it");
}

#[test]
fn double_forked_daemon_is_out_of_reach() {
    let tree = case("double-forked daemon", &daemon_script(), 1, Strategy::GroupAndTree);
    println!("PROBE double-forked daemon survives tree termination: {}", tree[0]);
}
