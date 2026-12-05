//! Process supervisor (TRD §5, M0-03/M0-05): closed argv, cleared environment
//! plus an explicit allowlist, stdin closed, bounded output, timeout, and
//! cancellation that terminates the whole process tree.

mod tree;

use application::error::AppErrorKind;
use application::ports::{BoxFuture, Cancel, ProcessOutcome, ProcessRunner, ProcessSpec};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;

/// Grace period between SIGTERM and SIGKILL.
const GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(25);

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
                truncated |= room < n;
                out.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
    (out, truncated)
}

pub async fn run(spec: ProcessSpec, cancel: Cancel) -> Result<ProcessOutcome, AppErrorKind> {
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
    let out = tokio::spawn(drain(
        child.stdout.take().expect("piped stdout"),
        spec.max_output_bytes,
    ));
    let err = tokio::spawn(drain(
        child.stderr.take().expect("piped stderr"),
        spec.max_output_bytes / 4,
    ));

    let deadline = Instant::now() + spec.timeout;
    let mut outcome = ProcessOutcome::default();
    loop {
        tokio::select! {
            status = child.wait() => {
                outcome.exit_code = status.map_err(|e| AppErrorKind::Io { operation: "wait process", message: e.kind().to_string() })?.code();
                break;
            }
            () = tokio::time::sleep(POLL) => {
                if cancel.is_cancelled() { outcome.canceled = true; break; }
                if Instant::now() >= deadline { outcome.timed_out = true; break; }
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
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    let (o, t1) = out.await.unwrap_or_default();
    let (e, t2) = err.await.unwrap_or_default();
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
