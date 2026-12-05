//! Terminating a process tree on macOS (POSIX).
//!
//! M0-03 kills the child's process group. A descendant that calls `setsid()`
//! leaves the group and survives that. Here we also snapshot the descendant
//! tree (proc_listchildpids, repeated to catch forks in flight) before
//! signalling, then signal every pid in the snapshot plus the group.
//! A double-forked daemon whose intermediate parent already exited is
//! reparented to launchd and is not reachable by either method (documented limit).

#[cfg(target_os = "macos")]
pub fn children(pid: i32) -> Vec<i32> {
    let mut buf = vec![0i32; 512];
    // SAFETY: buffer is valid for `buf.len() * 4` bytes; the call fills pids.
    let n = unsafe { libc::proc_listchildpids(pid, buf.as_mut_ptr().cast(), (buf.len() * 4) as i32) };
    if n <= 0 {
        return Vec::new();
    }
    // Returns a count of pids on current macOS (not bytes); guard both readings.
    let count = if n as usize > buf.len() { n as usize / 4 } else { n as usize };
    buf.truncate(count.min(512));
    buf.retain(|&p| p > 0);
    buf
}

#[cfg(target_os = "macos")]
pub fn descendants(root: i32) -> Vec<i32> {
    let mut seen = Vec::new();
    let mut stack = vec![root];
    while let Some(p) = stack.pop() {
        for c in children(p) {
            if !seen.contains(&c) {
                seen.push(c);
                stack.push(c);
            }
        }
    }
    seen
}

pub fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks for existence/permission.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn signal(pid: i32, sig: i32) {
    // SAFETY: plain syscall.
    unsafe {
        libc::kill(pid, sig);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    /// M0-03 behaviour: SIGTERM/SIGKILL to the process group only.
    GroupOnly,
    /// Group plus a snapshot of every descendant pid.
    GroupAndTree,
}

/// Terminates `pid` (a process-group leader) and, depending on `strategy`,
/// its descendants. Returns the pids that were signalled individually.
#[cfg(target_os = "macos")]
pub fn terminate(pid: i32, strategy: Strategy, grace: std::time::Duration) -> Vec<i32> {
    let mut snapshot = Vec::new();
    if strategy == Strategy::GroupAndTree {
        // Repeat: a process may fork between two listings.
        for _ in 0..3 {
            for d in descendants(pid) {
                if !snapshot.contains(&d) {
                    snapshot.push(d);
                }
            }
        }
        // Freeze the tree first so nothing forks or reparents while we work.
        for &d in &snapshot {
            signal(d, libc::SIGSTOP);
        }
    }
    signal(-pid, libc::SIGTERM);
    for &d in &snapshot {
        signal(d, libc::SIGTERM);
        signal(d, libc::SIGCONT);
    }
    let end = std::time::Instant::now() + grace;
    while std::time::Instant::now() < end && (alive(pid) || snapshot.iter().any(|&d| alive(d))) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    signal(-pid, libc::SIGKILL);
    for &d in &snapshot {
        signal(d, libc::SIGKILL);
    }
    snapshot
}
