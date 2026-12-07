//! Process supervisor (TRD §5, M0-03/M0-05): closed argv, cleared environment
//! plus an explicit allowlist, stdin closed, bounded output, timeout, and
//! cancellation that terminates the whole process tree.

mod tree;

use application::error::AppErrorKind;
use application::ports::{
    BoxFuture, Cancel, OutputChannel, OutputSink, ProcessOutcome, ProcessRunner, ProcessSpec,
};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;

/// Grace period between SIGTERM and SIGKILL.
const GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(25);
/// How long the output may keep flowing once the leader is gone: past this,
/// a descendant that kept the pipes open is killed and reading stops, so a
/// Build never outlives its process (and its timeout or cancel) that way.
const DRAIN_GRACE: Duration = Duration::from_millis(1500);

/// Whether a process with this pid exists (the cache sweep leaves another
/// live instance's temporaries alone). Without a way to tell, assume it does.
pub fn process_alive(pid: i32) -> bool {
    #[cfg(unix)]
    {
        pid > 0 && tree::alive(pid)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Supervisor;

impl ProcessRunner for Supervisor {
    fn run(
        &self,
        spec: ProcessSpec,
        cancel: Cancel,
    ) -> BoxFuture<'_, Result<ProcessOutcome, AppErrorKind>> {
        Box::pin(run(spec, cancel))
    }

    fn run_streaming(
        &self,
        spec: ProcessSpec,
        cancel: Cancel,
        sink: Arc<dyn OutputSink>,
    ) -> BoxFuture<'_, Result<ProcessOutcome, AppErrorKind>> {
        Box::pin(supervise(spec, cancel, Some(sink)))
    }
}

/// What a reader task kept of one channel; shared so a reader that has to be
/// abandoned still leaves what it read.
#[derive(Default)]
struct Drained {
    bytes: Vec<u8>,
    truncated: bool,
}

/// Reads a channel to its end, keeping at most `cap` bytes: buffered, or
/// handed to the sink chunk by chunk. Past the limit the pipe is still
/// drained (and the bytes dropped) so the child never blocks on a full pipe.
async fn drain<R: tokio::io::AsyncRead + Unpin>(
    mut r: R,
    cap: usize,
    sink: Option<(Arc<dyn OutputSink>, OutputChannel)>,
    kept: Arc<std::sync::Mutex<Drained>>,
) {
    let mut buf = [0u8; 16 * 1024];
    let mut used = 0usize;
    let mut truncated = false;
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = n.min(cap.saturating_sub(used));
                if take > 0 {
                    match &sink {
                        Some((s, channel)) => s.chunk(*channel, &buf[..take]),
                        None => kept
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .bytes
                            .extend_from_slice(&buf[..take]),
                    }
                    used += take;
                }
                if take < n && !truncated {
                    truncated = true;
                    kept.lock().unwrap_or_else(|p| p.into_inner()).truncated = true;
                    if let Some((s, channel)) = &sink {
                        s.truncated(*channel);
                    }
                }
            }
        }
    }
}

/// Waits up to `limit` for both readers to reach the end of their pipes.
async fn drained_within(readers: &[tokio::task::JoinHandle<()>], limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if readers.iter().all(tokio::task::JoinHandle::is_finished) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Runs to completion with the output buffered (toolchain detection and other probes).
pub async fn run(spec: ProcessSpec, cancel: Cancel) -> Result<ProcessOutcome, AppErrorKind> {
    supervise(spec, cancel, None).await
}

async fn supervise(
    spec: ProcessSpec,
    cancel: Cancel,
    sink: Option<Arc<dyn OutputSink>>,
) -> Result<ProcessOutcome, AppErrorKind> {
    let mut cmd = tokio::process::Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().map_err(|e| AppErrorKind::Io {
        operation: "spawn process",
        message: e.kind().to_string(),
    })?;
    let pid = child.id().map(|p| p as i32);
    let kept = [
        Arc::new(std::sync::Mutex::new(Drained::default())),
        Arc::new(std::sync::Mutex::new(Drained::default())),
    ];
    let readers = [
        tokio::spawn(drain(
            child.stdout.take().expect("piped stdout"),
            spec.max_output_bytes,
            sink.clone().map(|s| (s, OutputChannel::Stdout)),
            kept[0].clone(),
        )),
        tokio::spawn(drain(
            child.stderr.take().expect("piped stderr"),
            spec.max_output_bytes / 4,
            sink.map(|s| (s, OutputChannel::Stderr)),
            kept[1].clone(),
        )),
    ];

    let deadline = Instant::now() + spec.timeout;
    let mut outcome = ProcessOutcome::default();
    // The leader's descendants as last seen: if the leader exits while one of
    // them keeps the pipes open, they are the ones to stop.
    let mut seen: Vec<i32> = Vec::new();
    loop {
        tokio::select! {
            status = child.wait() => {
                outcome.exit_code = status.map_err(|e| AppErrorKind::Io { operation: "wait process", message: e.kind().to_string() })?.code();
                break;
            }
            () = tokio::time::sleep(POLL) => {
                if cancel.is_cancelled() { outcome.canceled = true; break; }
                if Instant::now() >= deadline { outcome.timed_out = true; break; }
                if let Some(pid) = pid { seen = tree::descendants(pid); }
            }
        }
    }
    if outcome.canceled || outcome.timed_out {
        if let Some(pid) = pid {
            let snapshot = tree::freeze_and_snapshot(pid);
            tree::signal_all(pid, &snapshot, tree::Signal::Term);
            if tokio::time::timeout(GRACE, child.wait()).await.is_err() {
                tree::signal_all(pid, &snapshot, tree::Signal::Kill);
            }
            // Descendants that ignored SIGTERM die here even if the leader exited.
            tree::signal_all(pid, &snapshot, tree::Signal::Kill);
            seen = snapshot;
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    // The leader is gone. Its pipes end when every holder is gone too; a
    // descendant still holding them is stopped (the process group and those
    // last seen), and reading is abandoned if even that doesn't end them (a
    // `setsid()` daemon that escaped before it was seen, TRD §9).
    if !drained_within(&readers, DRAIN_GRACE).await {
        if let Some(pid) = pid {
            tree::signal_all(pid, &seen, tree::Signal::Kill);
        }
        if !drained_within(&readers, Duration::from_millis(500)).await {
            for r in &readers {
                r.abort();
            }
        }
    }
    let take = |k: &Arc<std::sync::Mutex<Drained>>| {
        let mut d = k.lock().unwrap_or_else(|p| p.into_inner());
        (std::mem::take(&mut d.bytes), d.truncated)
    };
    let (o, t1) = take(&kept[0]);
    let (e, t2) = take(&kept[1]);
    outcome.stdout = String::from_utf8_lossy(&o).into_owned();
    outcome.stderr = String::from_utf8_lossy(&e).into_owned();
    outcome.truncated = t1 || t2;
    Ok(outcome)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sh(script: &str, timeout_ms: u64) -> ProcessSpec {
        ProcessSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            cwd: std::env::temp_dir(),
            timeout: Duration::from_millis(timeout_ms),
            max_output_bytes: 1024 * 1024,
        }
    }

    fn alive(pid: i32) -> bool {
        tree::alive(pid)
    }

    async fn wait_pids(file: &PathBuf, n: usize) -> Vec<i32> {
        for _ in 0..200 {
            if let Ok(s) = std::fs::read_to_string(file) {
                let v: Vec<i32> = s.lines().filter_map(|l| l.trim().parse().ok()).collect();
                if v.len() >= n {
                    return v;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("helper did not start");
    }

    #[tokio::test]
    async fn clears_the_environment_and_reports_exit_codes() {
        // SAFETY of the test: set a variable that must not reach the child.
        let o = run(
            ProcessSpec {
                program: "/usr/bin/env".into(),
                args: vec![],
                ..sh("", 5000)
            },
            Cancel::default(),
        )
        .await
        .unwrap();
        assert!(o.success());
        assert_eq!(
            o.stdout.trim(),
            "PATH=/usr/bin:/bin",
            "only the allowlisted environment"
        );
        let o = run(
            sh("echo out; echo err >&2; exit 3", 5000),
            Cancel::default(),
        )
        .await
        .unwrap();
        assert_eq!(
            (o.exit_code, o.stdout.trim(), o.stderr.trim()),
            (Some(3), "out", "err")
        );
        let missing = run(
            ProcessSpec {
                program: "/nonexistent/tool".into(),
                ..sh("", 1000)
            },
            Cancel::default(),
        )
        .await;
        assert!(matches!(
            missing,
            Err(AppErrorKind::Io {
                operation: "spawn process",
                ..
            })
        ));
    }

    #[tokio::test]
    async fn bounds_output_and_times_out() {
        let o = run(
            sh("yes 0123456789 | head -c 3000000; sleep 30", 1500),
            Cancel::default(),
        )
        .await
        .unwrap();
        assert!(o.timed_out && !o.success());
        assert!(o.truncated && o.stdout.len() <= 1024 * 1024);
    }

    #[derive(Default)]
    struct Chunks(
        std::sync::Mutex<Vec<(OutputChannel, Vec<u8>)>>,
        std::sync::Mutex<Vec<OutputChannel>>,
    );
    #[allow(clippy::unwrap_used)] // test helper
    impl OutputSink for Chunks {
        fn chunk(&self, channel: OutputChannel, bytes: &[u8]) {
            self.0.lock().unwrap().push((channel, bytes.to_vec()));
        }
        fn truncated(&self, channel: OutputChannel) {
            self.1.lock().unwrap().push(channel);
        }
    }
    #[allow(clippy::unwrap_used)] // test helper
    impl Chunks {
        fn bytes(&self, channel: OutputChannel) -> Vec<u8> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .filter(|(c, _)| *c == channel)
                .flat_map(|(_, b)| b.clone())
                .collect()
        }
    }

    #[tokio::test]
    async fn streams_bounded_raw_bytes_per_channel_to_a_sink() {
        let sink = Arc::new(Chunks::default());
        // Invalid UTF-8 and a NUL pass through untouched; stderr is capped at a quarter.
        let script = "printf 'caf\\351\\000ok'; head -c 5000 /dev/zero | tr '\\0' e >&2";
        let o = supervise(
            ProcessSpec {
                max_output_bytes: 4096,
                ..sh(script, 5000)
            },
            Cancel::default(),
            Some(sink.clone()),
        )
        .await
        .unwrap();
        assert!(o.success());
        assert!(
            o.stdout.is_empty() && o.stderr.is_empty(),
            "nothing buffered"
        );
        assert_eq!(sink.bytes(OutputChannel::Stdout), b"caf\xe9\0ok");
        assert_eq!(sink.bytes(OutputChannel::Stderr), vec![b'e'; 1024]);
        assert!(o.truncated);
        assert_eq!(*sink.1.lock().unwrap(), [OutputChannel::Stderr]);
        // The buffered path is unchanged.
        let b = run(sh("printf hi", 5000), Cancel::default()).await.unwrap();
        assert_eq!(b.stdout, "hi");
    }

    #[tokio::test]
    async fn a_descendant_holding_the_pipes_after_the_leader_exits_is_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("pids");
        // Same process group, keeps stdout open, outlives the leader.
        let script = format!("sleep 30 & echo $! >> {0}; echo done; exit 0", f.display());
        let started = Instant::now();
        let o = run(sh(&script, 60_000), Cancel::default()).await.unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!((o.exit_code, o.stdout.trim()), (Some(0), "done"));
        let pids = wait_pids(&f, 1).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!alive(pids[0]), "the straggler was killed");
    }

    #[tokio::test]
    async fn an_escaped_setsid_daemon_holding_the_pipes_never_blocks_the_supervisor() {
        // The reviewer's case: the subshell exits at once, so the daemon is
        // reparented before it can be seen; it holds the pipes for 8 s.
        let started = Instant::now();
        let o = run(
            sh(
                "(/usr/bin/perl -e 'use POSIX; setsid(); sleep 8' &); echo hi; exit 0",
                2_000,
            ),
            Cancel::default(),
        )
        .await
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "returned after {:?}",
            started.elapsed()
        );
        assert_eq!((o.exit_code, o.stdout.trim()), (Some(0), "hi"));
        // And after a cancel, the same bound applies.
        let cancel = Cancel::default();
        let c = cancel.clone();
        let started = Instant::now();
        let task = tokio::spawn(run(
            sh(
                "(/usr/bin/perl -e 'use POSIX; setsid(); sleep 8' &); sleep 30",
                60_000,
            ),
            c,
        ));
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel.cancel();
        assert!(task.await.unwrap().unwrap().canceled);
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn cancel_kills_a_grandchild_that_ignores_sigterm() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("pids");
        let script = format!(
            "sh -c 'trap \"\" TERM; echo $$ >> {0}; sleep 60' & wait",
            f.display()
        );
        let cancel = Cancel::default();
        let task = tokio::spawn(run(sh(&script, 30_000), cancel.clone()));
        let pids = wait_pids(&f, 1).await;
        assert!(alive(pids[0]));
        cancel.cancel();
        let o = task.await.unwrap().unwrap();
        assert!(o.canceled);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!alive(pids[0]), "grandchild survived");
    }

    #[tokio::test]
    async fn cancel_kills_a_setsid_grandchild_outside_the_group() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("pids");
        let script = format!(
            "/usr/bin/perl -e 'use POSIX; setsid(); $SIG{{TERM}}=\"IGNORE\"; open F, \">>{0}\"; print F \"$$\\n\"; close F; sleep 60' & wait",
            f.display()
        );
        let cancel = Cancel::default();
        let task = tokio::spawn(run(sh(&script, 30_000), cancel.clone()));
        let pids = wait_pids(&f, 1).await;
        cancel.cancel();
        assert!(task.await.unwrap().unwrap().canceled);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let survived = alive(pids[0]);
        if survived {
            tree::signal_all(pids[0], &[], tree::Signal::Kill);
        }
        assert!(
            !survived,
            "setsid grandchild survived (group-only kill would miss it)"
        );
    }
}
