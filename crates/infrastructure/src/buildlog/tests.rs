use super::*;
use application::ports::{BuildManifest, BuildRecord, ManifestEntry, SyncStats, ToolVersions};
use domain::build::Status;
use domain::ids::ProjectId;
use domain::logparse::{Accuracy, Location, Severity};

fn read_all(log: &BuildLog, mut cursor: Cursor) -> (Vec<LogText>, Cursor, usize) {
    let mut texts = Vec::new();
    let mut reads = 0;
    loop {
        let r = log.read(cursor);
        reads += 1;
        let progressed = r.cursor != cursor;
        cursor = r.cursor;
        texts.extend(r.texts);
        if r.done || !progressed {
            return (texts, cursor, reads);
        }
    }
}

#[test]
fn a_character_split_between_writes_is_never_corrupted() {
    let log = BuildLog::default();
    log.chunk(OutputChannel::Stdout, b"canci\xC3");
    let r = log.read(Cursor::default());
    assert_eq!(r.texts.len(), 1);
    assert_eq!((r.texts[0].text.as_str(), r.cursor.stdout), ("canci", 5));
    assert!(!r.done);
    log.chunk(OutputChannel::Stdout, b"\xB3n \xE2\x80");
    log.chunk(OutputChannel::Stdout, b"\x94 fin\n");
    let r = log.read(r.cursor);
    assert_eq!(
        r.texts,
        vec![LogText {
            channel: OutputChannel::Stdout,
            offset: 5,
            end: 17,
            text: "ón — fin\n".into(),
            truncated: false
        }]
    );
    // Invalid bytes are replaced; an incomplete sequence at the very end is
    // replaced only once nothing more can come.
    log.chunk(OutputChannel::Stdout, b"\xFFok\xC3");
    let r2 = log.read(r.cursor);
    assert_eq!(r2.texts[0].text, "\u{FFFD}ok");
    log.finish();
    let r3 = log.read(r2.cursor);
    assert_eq!(r3.texts[0].text, "\u{FFFD}");
    assert!(r3.done);
}

/// Review finding: U+FFFD is 3 bytes of text for 1 byte of source, so the
/// cursor must come from the source bytes (`end`), never from the text.
#[test]
fn invalid_bytes_never_shift_the_cursor() {
    let log = BuildLog::default();
    log.chunk(OutputChannel::Stdout, b"a\xE9b\n");
    let r = log.read(Cursor::default());
    let t = &r.texts[0];
    assert_eq!((t.offset, t.end, t.text.as_str()), (0, 4, "a\u{FFFD}b\n"));
    assert_eq!(t.text.len(), 6, "the text is longer than its source");
    assert_eq!(r.cursor.stdout, t.end);
    log.chunk(OutputChannel::Stdout, b"next\n");
    // Following, and reconnecting from the `end` a client received, both
    // continue exactly after the invalid byte.
    for from in [
        r.cursor,
        Cursor {
            stdout: t.end,
            stderr: 0,
        },
    ] {
        let next = log.read(from);
        assert_eq!(
            next.texts
                .iter()
                .map(|t| (t.offset, t.end, t.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(4, 9, "next\n")]
        );
    }
    // Two runs of the same channel merge on source offsets too.
    let log = BuildLog::default();
    log.chunk(OutputChannel::Stdout, b"\xFF\xFE");
    log.chunk(OutputChannel::Stdout, b"x");
    let r = log.read(Cursor::default());
    assert_eq!(
        r.texts
            .iter()
            .map(|t| (t.offset, t.end, t.text.as_str()))
            .collect::<Vec<_>>(),
        vec![(0, 3, "\u{FFFD}\u{FFFD}x")]
    );
}

#[test]
fn reads_follow_arrival_order_and_resume_from_any_cursor() {
    let log = BuildLog::default();
    log.chunk(OutputChannel::Stdout, b"one\n");
    log.chunk(OutputChannel::Stdout, b"two\n");
    log.chunk(OutputChannel::Stderr, b"warn\n");
    log.chunk(OutputChannel::Stdout, b"three\n");
    log.finish();
    let r = log.read(Cursor::default());
    let shown: Vec<(OutputChannel, u64, &str)> = r
        .texts
        .iter()
        .map(|t| (t.channel, t.offset, t.text.as_str()))
        .collect();
    assert_eq!(
        shown,
        vec![
            (OutputChannel::Stdout, 0, "one\ntwo\n"),
            (OutputChannel::Stderr, 0, "warn\n"),
            (OutputChannel::Stdout, 8, "three\n"),
        ]
    );
    assert!(r.done);
    // A reconnect resumes where the client was.
    let r = log.read(Cursor {
        stdout: 4,
        stderr: 5,
    });
    let shown: Vec<&str> = r.texts.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(
        shown,
        vec!["two\nthree\n"],
        "contiguous once stderr is read"
    );
    // A cursor past the end reads nothing and is done.
    let r = log.read(Cursor {
        stdout: 999,
        stderr: 999,
    });
    assert!(r.texts.is_empty() && r.done);
}

/// The Done-when case: a 20 MiB log (16 MiB stdout + 4 MiB stderr caps)
/// streams incrementally while the process runs, each read bounded, ends
/// with the truncation indicator, and a reader that reconnects mid-way gets
/// exactly the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_twenty_mib_log_streams_in_bounded_reads_and_truncates_with_the_indicator() {
    use application::ports::{Cancel, ProcessRunner, ProcessSpec};
    let log = Arc::new(BuildLog::default());
    let spec = ProcessSpec {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            // 24 MiB of numbered lines on stdout, 6 MiB on stderr.
            "seq 1 4000000 | head -c 25165824; seq 1 1000000 | head -c 6291456 >&2".into(),
        ],
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        cwd: std::env::temp_dir(),
        timeout: std::time::Duration::from_secs(60),
        max_output_bytes: application::latexmk::MAX_STDOUT_BYTES,
    };
    let sink: Arc<dyn OutputSink> = log.clone();
    let follower = {
        let log = log.clone();
        tokio::spawn(async move {
            let mut cursor = Cursor::default();
            let mut texts: Vec<LogText> = Vec::new();
            let mut reads_while_running = 0usize;
            loop {
                let changed = log.changed();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let r = log.read(cursor);
                for t in &r.texts {
                    assert!(t.text.len() <= READ_BUDGET + 3, "bounded read");
                }
                if !r.texts.is_empty() && !log.is_finished() {
                    reads_while_running += 1;
                }
                let progressed = r.cursor != cursor;
                cursor = r.cursor;
                texts.extend(r.texts);
                if r.done {
                    return (texts, cursor, reads_while_running);
                }
                if !progressed {
                    let _ =
                        tokio::time::timeout(std::time::Duration::from_millis(200), changed).await;
                }
            }
        })
    };
    let o = crate::process::Supervisor
        .run_streaming(spec, Cancel::default(), sink)
        .await
        .unwrap();
    assert!(o.truncated, "a channel hit its cap");
    log.finish();
    let (texts, cursor, reads_while_running) = follower.await.unwrap();
    assert!(
        reads_while_running > 1,
        "the log was read while it was being written"
    );
    assert_eq!(
        (cursor.stdout, cursor.stderr),
        (16 * 1024 * 1024, 4 * 1024 * 1024),
        "20 MiB in all"
    );
    let stdout: String = texts
        .iter()
        .filter(|t| t.channel == OutputChannel::Stdout)
        .map(|t| t.text.as_str())
        .collect();
    assert_eq!(
        stdout.as_bytes(),
        log.bytes(OutputChannel::Stdout).as_slice()
    );
    let last_out = texts
        .iter()
        .rfind(|t| t.channel == OutputChannel::Stdout)
        .unwrap();
    assert!(last_out.truncated, "the truncation indicator");
    let cap = 16 * 1024 * 1024u64;
    assert!(
        texts
            .iter()
            .filter(|t| t.truncated)
            .all(|t| t.channel == OutputChannel::Stderr || t.offset + t.text.len() as u64 == cap),
        "only what reaches the cap carries it"
    );
    // Reconnecting halfway gets exactly the rest.
    let half = Cursor {
        stdout: 8 * 1024 * 1024,
        stderr: 0,
    };
    let (rest, _, reads) = read_all(&log, half);
    let rest_out: String = rest
        .iter()
        .filter(|t| t.channel == OutputChannel::Stdout)
        .map(|t| t.text.as_str())
        .collect();
    assert_eq!(
        rest_out.as_bytes(),
        &log.bytes(OutputChannel::Stdout)[8 * 1024 * 1024..]
    );
    assert!(reads > 100, "in bounded pieces ({reads} reads)");
}

#[derive(Default)]
struct Repo(Mutex<Vec<(String, String, bool)>>);
impl BuildRepository for Repo {
    fn insert(&self, _: &BuildRecord) -> Result<(), AppErrorKind> {
        Ok(())
    }
    fn update(
        &self,
        _: &str,
        _: Status,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<(), AppErrorKind> {
        Ok(())
    }
    fn set_manifest_key(&self, _: &str, _: Option<&str>) -> Result<(), AppErrorKind> {
        Ok(())
    }
    fn clear_log(&self, id: &str) -> Result<(), AppErrorKind> {
        self.0
            .lock()
            .unwrap()
            .push((id.into(), String::new(), false));
        Ok(())
    }
    fn set_log(&self, id: &str, key: &str, truncated: bool) -> Result<(), AppErrorKind> {
        self.0
            .lock()
            .unwrap()
            .push((id.into(), key.into(), truncated));
        Ok(())
    }
}

const PROJECT: &str = "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d";

#[test]
fn finished_logs_are_kept_on_disk_recorded_and_read_back() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Arc::new(Repo::default());
    let logs = BuildLogs::persistent(tmp.path().to_path_buf(), repo.clone());
    let id = "8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f";
    let log = logs.start_in(PROJECT, id);
    log.chunk(OutputChannel::Stdout, "Transcript … ñ\n".as_bytes());
    log.chunk(OutputChannel::Stderr, b"Latexmk: oops\n");
    OutputSink::truncated(log.as_ref(), OutputChannel::Stderr);
    logs.finish(PROJECT, id, &log);
    let dir = tmp
        .path()
        .join("projects")
        .join(PROJECT)
        .join("logs")
        .join(id);
    assert_eq!(
        std::fs::read(dir.join("stdout.log")).unwrap(),
        "Transcript … ñ\n".as_bytes()
    );
    assert_eq!(
        *repo.0.lock().unwrap(),
        vec![(id.to_owned(), format!("logs/{id}"), true)]
    );
    // Gone from memory (more recent Builds), still readable from disk.
    for i in 0..KEEP_LOGS {
        logs.start(&format!("other-{i}"));
    }
    assert!(logs.get(id).is_none());
    let back = logs.get_or_load(PROJECT, id).unwrap();
    assert!(back.is_finished() && back.truncated());
    let (texts, _, _) = read_all(&back, Cursor::default());
    let all: Vec<(OutputChannel, &str, bool)> = texts
        .iter()
        .map(|t| (t.channel, t.text.as_str(), t.truncated))
        .collect();
    assert_eq!(
        all,
        vec![
            (OutputChannel::Stdout, "Transcript … ñ\n", false),
            (OutputChannel::Stderr, "Latexmk: oops\n", true),
        ]
    );
    // Ids that would leave the logs directory are never used as paths.
    assert!(logs.get_or_load(PROJECT, "../../etc").is_none());
    assert!(logs.get_or_load("..", id).is_none());
    // Only the most recent logs are kept.
    for i in 0..(KEEP_PERSISTED_LOGS + 3) {
        let id = format!("b-{i:02}");
        let l = logs.start_in(PROJECT, &id);
        l.chunk(OutputChannel::Stdout, b"x");
        logs.finish(PROJECT, &id, &l);
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    let kept = std::fs::read_dir(dir.parent().unwrap()).unwrap().count();
    assert_eq!(kept, KEEP_PERSISTED_LOGS);
    assert!(
        repo.0
            .lock()
            .unwrap()
            .contains(&(id.to_owned(), String::new(), false)),
        "a pruned log no longer has a log_key"
    );
    assert!(logs.get_or_load(PROJECT, id).is_none());
    assert!(
        logs.get_or_load(PROJECT, &format!("b-{:02}", KEEP_PERSISTED_LOGS + 2))
            .is_some()
    );
}

/// A prepared snapshot of the `build-error` fixture's shape, with its engine log.
fn snapshot(
    tmp: &Path,
    main: &str,
    entries: &[&str],
    engine_log: Option<&[u8]>,
) -> PreparedSnapshot {
    let src = tmp.join("main/k/src");
    let main_dir = main.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let cwd = if main_dir.is_empty() {
        src.clone()
    } else {
        src.join(main_dir)
    };
    let out = cwd.join("_latex-editor-out");
    std::fs::create_dir_all(&out).unwrap();
    let file = main.rsplit('/').next().unwrap();
    if let Some(bytes) = engine_log {
        let stem = file.trim_end_matches(".tex");
        std::fs::write(out.join(format!("{stem}.log")), bytes).unwrap();
    }
    PreparedSnapshot {
        src_dir: src,
        cwd,
        root_rel: file.into(),
        out_dir: out,
        out_dir_rel: "_latex-editor-out".into(),
        manifest: BuildManifest {
            build_id: "b".into(),
            project_id: ProjectId::parse(PROJECT).unwrap(),
            root_tex: main.into(),
            engine: domain::magic::Engine::Pdflatex,
            shell_escape: domain::trust::ShellEscape::Off,
            entries: entries
                .iter()
                .map(|p| ManifestEntry {
                    path: (*p).into(),
                    sha256: "0".repeat(64),
                })
                .collect(),
            main_key: "k".into(),
            snapshot_root_key: "main/k/src".into(),
            output_root_key: "main/k/src/_latex-editor-out".into(),
            tools: ToolVersions::default(),
        },
        manifest_key: "artifacts/b/manifest.json".into(),
        stats: SyncStats::default(),
    }
}

fn recorded(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/logs")
            .join(name),
    )
    .unwrap()
}

#[test]
fn diagnostics_come_from_the_engine_log_through_the_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let s = snapshot(
        tmp.path(),
        "main.tex",
        &["main.tex", "chapters/broken.tex"],
        Some(&recorded("file-line-error.log")),
    );
    // The captured output is ignored when the engine log exists.
    let log = BuildLog::default();
    log.chunk(
        OutputChannel::Stdout,
        b"./main.tex:1: Not from the engine log.\n",
    );
    let before_write = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
    record_diagnostics(&s, &log, Some(before_write));
    assert_eq!(
        log.compiled(),
        vec![("chapters/broken.tex".to_owned(), "0".repeat(64))],
        "the manifest hash of each file a diagnostic points at"
    );
    let d = log.diagnostics().unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].severity, Severity::Error);
    assert_eq!(d[0].message, "Undefined control sequence.");
    assert_eq!(
        d[0].location,
        Some(Location {
            path: "chapters/broken.tex".into(),
            line: 3,
            accuracy: Accuracy::Exact
        })
    );
    // Without an engine log, the captured output is parsed instead.
    let tmp = tempfile::tempdir().unwrap();
    let s = snapshot(tmp.path(), "thesis/main.tex", &["thesis/main.tex"], None);
    let d = diagnose(&s, &log, None);
    assert_eq!(
        d[0].location.as_ref().map(|l| (l.path.as_str(), l.line)),
        Some(("thesis/main.tex", 1))
    );
}

/// Review finding: the output directory persists, so a failed run that never
/// reached the engine leaves the previous Build's `.log`. It is not this
/// Build's: the captured output is used. A succeeded Build may use it.
#[test]
fn an_engine_log_older_than_a_failed_run_is_not_used() {
    let tmp = tempfile::tempdir().unwrap();
    let s = snapshot(
        tmp.path(),
        "main.tex",
        &["main.tex", "chapters/broken.tex"],
        Some(&recorded("file-line-error.log")),
    );
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(s.out_dir.join("main.log"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let log = BuildLog::default();
    log.chunk(
        OutputChannel::Stdout,
        b"Latexmk: Error return from 'biber main'\n./main.tex:1: Only in this run.\n",
    );
    let started = std::time::SystemTime::now();
    let d = diagnose(&s, &log, Some(started));
    assert_eq!(
        d.iter()
            .map(|d| (d.message.as_str(), d.location.as_ref().map(|l| l.line)))
            .collect::<Vec<_>>(),
        vec![("Only in this run.", Some(1))],
        "{d:#?}"
    );
    // A succeeded Build (latexmk skipped an unchanged engine run) trusts it.
    let d = diagnose(&s, &log, None);
    assert_eq!(d[0].message, "Undefined control sequence.");
}
