//! Runs a tool in its own process group with bounded output, a timeout and
//! cancellation that terminates the whole tree (POSIX). Windows Job Objects
//! are out of scope for this macOS spike.

use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::oneshot;

pub const MAX_LOG_BYTES: usize = 20 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Outcome {
    pub exit_code: Option<i32>,
    pub canceled: bool,
    pub timed_out: bool,
    pub output: String,
    pub truncated: bool,
    pub duration: Duration,
}

impl Outcome {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0) && !self.canceled && !self.timed_out
    }
}

async fn drain<R: tokio::io::AsyncRead + Unpin>(mut r: R, cap: usize) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let mut truncated = false;
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = cap.saturating_sub(out.len());
                if room < n {
                    truncated = true;
                }
                out.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
    (out, truncated)
}

#[cfg(unix)]
fn signal_group(pgid: i32, sig: i32) {
    // SAFETY: plain syscall; a negative pid addresses the process group.
    unsafe {
        libc::kill(-pgid, sig);
    }
}

/// Spawns `cmd` (stdout+stderr captured) and waits for exit, timeout or cancel.
pub async fn run(mut cmd: Command, timeout: Duration, cancel: oneshot::Receiver<()>) -> std::io::Result<Outcome> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let start = Instant::now();
    let mut child = cmd.spawn()?;
    let pid = child.id().map(|p| p as i32);
    let out = tokio::spawn(drain(child.stdout.take().unwrap(), MAX_LOG_BYTES));
    let err = tokio::spawn(drain(child.stderr.take().unwrap(), MAX_LOG_BYTES / 4));

    let mut outcome = Outcome::default();
    tokio::select! {
        status = child.wait() => outcome.exit_code = status?.code(),
        _ = tokio::time::sleep(timeout) => outcome.timed_out = true,
        _ = cancel => outcome.canceled = true,
    }
    if outcome.timed_out || outcome.canceled {
        #[cfg(unix)]
        if let Some(pgid) = pid {
            signal_group(pgid, libc::SIGTERM);
            if tokio::time::timeout(Duration::from_secs(2), child.wait()).await.is_err() {
                signal_group(pgid, libc::SIGKILL);
            }
            // Children that ignored SIGTERM die here as well.
            signal_group(pgid, libc::SIGKILL);
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    let (o, t1) = out.await.unwrap_or_default();
    let (e, t2) = err.await.unwrap_or_default();
    outcome.output = String::from_utf8_lossy(&o).into_owned();
    if !e.is_empty() {
        outcome.output.push_str("\n[stderr]\n");
        outcome.output.push_str(&String::from_utf8_lossy(&e));
    }
    outcome.truncated = t1 || t2;
    outcome.duration = start.elapsed();
    Ok(outcome)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks for existence.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[tokio::test]
    async fn cancel_kills_grandchildren() {
        let tmp = tempfile::tempdir().unwrap();
        let pidfile = tmp.path().join("grandchild.pid");
        // A child that spawns a grandchild ignoring SIGTERM, then waits.
        let script = format!("sh -c 'trap \"\" TERM; sleep 60' & echo $! > '{}'; wait", pidfile.display());
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(script);
        let (tx, rx) = oneshot::channel();
        let task = tokio::spawn(run(cmd, Duration::from_secs(30), rx));
        for _ in 0..50 {
            if pidfile.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let gc: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        assert!(alive(gc));
        tx.send(()).unwrap();
        let o = task.await.unwrap().unwrap();
        assert!(o.canceled && !o.success());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!alive(gc), "grandchild {gc} survived cancellation");
    }

    #[tokio::test]
    async fn timeout_and_bounded_output() {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg("yes 0123456789 | head -c 30000000; sleep 60");
        let (_tx, rx) = oneshot::channel();
        let o = run(cmd, Duration::from_secs(2), rx).await.unwrap();
        assert!(o.timed_out);
        assert!(o.truncated && o.output.len() <= MAX_LOG_BYTES + 64);
    }
}
