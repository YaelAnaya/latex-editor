//! Process-tree termination. A `setsid()` descendant leaves the process group,
//! so the tree is frozen (SIGSTOP) and snapshotted before signalling the group
//! and every snapshot pid (M0-05). A double-forked daemon that already left the
//! tree cannot be reached (documented limit, TRD §9).
#![allow(unsafe_code)] // libc process APIs; each call is a plain syscall on pids we own.

#[derive(Clone, Copy)]
pub enum Signal {
    Term,
    Kill,
}

#[cfg(unix)]
fn raw(pid: i32, sig: i32) {
    // SAFETY: kill(2) has no memory-safety preconditions.
    unsafe {
        libc::kill(pid, sig);
    }
}

#[cfg(unix)]
#[cfg_attr(not(test), allow(dead_code))] // used by tests and by callers that check pids
pub fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks existence/permission.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[cfg(target_os = "macos")]
fn children(pid: i32) -> Vec<i32> {
    let mut buf = vec![0i32; 1024];
    // SAFETY: the buffer is valid for its full byte length; the call writes at most that many bytes.
    let n =
        unsafe { libc::proc_listchildpids(pid, buf.as_mut_ptr().cast(), (buf.len() * 4) as i32) };
    if n <= 0 {
        return Vec::new();
    }
    // Returns a pid count on current macOS; tolerate a byte count too.
    let count = if n as usize > buf.len() {
        n as usize / 4
    } else {
        n as usize
    };
    buf.truncate(count.min(1024));
    buf.retain(|&p| p > 0);
    buf
}

#[cfg(target_os = "linux")]
fn children(pid: i32) -> Vec<i32> {
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|p| {
            std::fs::read_to_string(format!("/proc/{p}/stat"))
                .ok()
                .and_then(|s| {
                    s.rsplit_once(')').map(|(_, rest)| {
                        rest.split_whitespace()
                            .nth(1)
                            .and_then(|x| x.parse::<i32>().ok())
                            == Some(pid)
                    })
                })
                .unwrap_or(false)
        })
        .collect()
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn children(_pid: i32) -> Vec<i32> {
    Vec::new()
}

/// Every live descendant of `root` (a moment's listing; nothing is stopped).
#[cfg(unix)]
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

/// Freezes every descendant of `leader` and returns their pids.
#[cfg(unix)]
pub fn freeze_and_snapshot(leader: i32) -> Vec<i32> {
    let mut snapshot = Vec::new();
    for _ in 0..3 {
        // A process may fork between two listings.
        for d in descendants(leader) {
            if !snapshot.contains(&d) {
                raw(d, libc::SIGSTOP);
                snapshot.push(d);
            }
        }
    }
    snapshot
}

/// Signals the process group of `leader` and every snapshot pid (resuming them so SIGTERM is handled).
#[cfg(unix)]
pub fn signal_all(leader: i32, snapshot: &[i32], sig: Signal) {
    let s = match sig {
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    raw(-leader, s);
    raw(leader, s);
    for &p in snapshot {
        raw(p, s);
        raw(p, libc::SIGCONT);
    }
}

// Windows: Job Objects with kill-on-close (#12). Until then the leader is killed through tokio.
#[cfg(not(unix))]
pub fn alive(_pid: i32) -> bool {
    false
}
#[cfg(not(unix))]
pub fn descendants(_root: i32) -> Vec<i32> {
    Vec::new()
}
#[cfg(not(unix))]
pub fn freeze_and_snapshot(_leader: i32) -> Vec<i32> {
    Vec::new()
}
#[cfg(not(unix))]
pub fn signal_all(_leader: i32, _snapshot: &[i32], _sig: Signal) {}
