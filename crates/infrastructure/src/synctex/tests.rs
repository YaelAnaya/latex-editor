use super::*;
use crate::process::Supervisor;
use std::time::{Duration, Instant};

/// A PDF from object bodies (object `i + 1` is `objects[i]`), root `1 0 R`.
fn pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn obj(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

#[test]
fn page_boxes_from_small_hand_built_pdfs() {
    // 2: the root Pages node (MediaBox and /Rotate 90 inherited by every page);
    // 3: a nested Pages node (inherits too, overrides nothing);
    // 4: a page with nothing of its own;
    // 5: a page with its own MediaBox (reals), CropBox and /Rotate -90;
    // 6: a page whose CropBox is an indirect object (7), in another corner order;
    // 8: a page whose CropBox lies outside its MediaBox.
    let doc = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(
            "<< /Type /Pages /Kids [3 0 R 5 0 R 6 0 R 8 0 R] /Count 4 /MediaBox [0 0 612 792] /Rotate 90 >>",
        ),
        obj("<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 >>"),
        obj("<< /Type /Page /Parent 3 0 R >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595.276 841.89] /CropBox [40 60 530 800] /Rotate -90 >>",
        ),
        obj("<< /Type /Page /Parent 2 0 R /CropBox 7 0 R /Rotate 0 >>"),
        obj("[500 700 10.5 20.25]"),
        obj("<< /Type /Page /Parent 2 0 R /CropBox [700 800 900 1000] >>"),
    ]);
    let b = LopdfPageBoxes.read(&doc).unwrap();
    assert_eq!(b.len(), 4);
    let letter = [0.0, 0.0, 612.0, 792.0];
    // Inherited through two /Parent levels; no CropBox: the MediaBox.
    assert_eq!((b[0].media, b[0].crop, b[0].rotate), (letter, letter, 90));
    // Its own boxes; reals read at their written decimals; -90 is 270.
    assert_eq!(
        (b[1].media, b[1].crop, b[1].rotate),
        ([0.0, 0.0, 595.276, 841.89], [40.0, 60.0, 530.0, 800.0], 270)
    );
    // An indirect CropBox, normalized; its own /Rotate 0 wins over the inherited 90.
    assert_eq!((b[2].crop, b[2].rotate), ([10.5, 20.25, 500.0, 700.0], 0));
    // A CropBox outside the MediaBox is ignored (PDF.js shows the MediaBox).
    assert_eq!((b[3].media, b[3].crop), (letter, letter));

    // No MediaBox anywhere: Letter, as PDF.js.
    let bare = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj("<< /Type /Page /Parent 2 0 R >>"),
    ]);
    assert_eq!(LopdfPageBoxes.read(&bare).unwrap()[0].media, letter);
    // Not a PDF, or one without pages.
    assert!(
        LopdfPageBoxes
            .read(b"%PDF-1.5\nnot really\n%%EOF\n")
            .is_err()
    );
    let empty = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [] /Count 0 >>"),
    ]);
    assert!(LopdfPageBoxes.read(&empty).is_err());
}

/// The NFR-03 document size: 100 pages, about 20 MB (incompressible content
/// streams), built in memory.
fn large_pdf() -> Vec<u8> {
    const PAGES: usize = 100;
    const STREAM: usize = 200 * 1024;
    let mut objects = vec![obj("<< /Type /Catalog /Pages 2 0 R >>")];
    let kids: Vec<String> = (0..PAGES).map(|i| format!("{} 0 R", 3 + 2 * i)).collect();
    objects.push(obj(&format!(
        "<< /Type /Pages /Kids [{}] /Count {PAGES} /MediaBox [0 0 595.276 841.89] >>",
        kids.join(" ")
    )));
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for i in 0..PAGES {
        objects.push(obj(&format!(
            "<< /Type /Page /Parent 2 0 R /Contents {} 0 R >>",
            4 + 2 * i
        )));
        let mut s = format!("<< /Length {STREAM} >>\nstream\n").into_bytes();
        for _ in 0..STREAM {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s.push((seed >> 24) as u8);
        }
        s.extend_from_slice(b"\nendstream");
        objects.push(s);
    }
    pdf(&objects)
}

#[test]
fn page_boxes_of_a_100_page_20_mb_pdf() {
    let doc = large_pdf();
    assert!(doc.len() > 20_000_000, "{}", doc.len());
    let t = Instant::now();
    let b = LopdfPageBoxes.read(&doc).unwrap();
    let took = t.elapsed();
    println!(
        "PROBE page boxes of a {}-page {:.1} MB PDF: {took:?} ({} build)",
        b.len(),
        doc.len() as f64 / 1e6,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    assert_eq!(b.len(), 100);
    assert!(b.iter().all(|p| p.media == [0.0, 0.0, 595.276, 841.89]));
}

/// A fake `synctex` (a `/bin/sh` script) in a temp dir.
fn fake(dir: &Path, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("synctex");
    std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn alive(pid: i32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success())
}

async fn pid_in(f: &Path) -> i32 {
    for _ in 0..200 {
        if let Some(p) = std::fs::read_to_string(f)
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            return p;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the fake synctex did not start");
}

fn cli() -> SyncTexCli {
    SyncTexCli::new(Arc::new(Supervisor))
}

#[tokio::test]
async fn a_hanging_synctex_times_out_and_its_process_is_gone() {
    let tmp = tempfile::tempdir().unwrap();
    let pidfile = tmp.path().join("pid");
    let tool = fake(
        tmp.path(),
        &format!("echo $$ > '{}'; exec /bin/sleep 30", pidfile.display()),
    );
    let spec = ProcessSpec {
        timeout: Duration::from_millis(400),
        ..uc::spec(&tool, vec!["edit".into()], tmp.path())
    };
    let started = Instant::now();
    let r = cli().run(spec).await;
    assert_eq!(r, Err(SyncError::Timeout));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    let pid = pid_in(&pidfile).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!alive(pid), "the timed-out synctex is gone");
}

#[tokio::test]
async fn oversized_output_is_cut_at_the_cap_and_the_process_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let pidfile = tmp.path().join("pid");
    let tool = fake(
        tmp.path(),
        &format!(
            "echo $$ > '{}'; echo 'SyncTeX result begin'; exec /usr/bin/yes 'Page:1'",
            pidfile.display()
        ),
    );
    let spec = ProcessSpec {
        max_output_bytes: 64 * 1024,
        timeout: Duration::from_secs(30),
        ..uc::spec(&tool, vec!["view".into()], tmp.path())
    };
    let started = Instant::now();
    let out = cli().run(spec).await.unwrap();
    assert!(out.truncated);
    assert!(
        out.stdout.len() <= 64 * 1024,
        "not buffered past the cap: {}",
        out.stdout.len()
    );
    assert!(out.stdout.starts_with("SyncTeX result begin\nPage:1\n"));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "stopped, not left to its timeout: {:?}",
        started.elapsed()
    );
    let pid = pid_in(&pidfile).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!alive(pid), "the process was stopped at the cap");
    // Only whole lines count: nothing malformed comes out of the cut.
    let whole = domain::synctex::whole_lines(&out.stdout, true);
    assert!(whole.ends_with("Page:1\n"));
}

#[tokio::test]
async fn the_cli_gets_no_environment_and_runs_in_the_artifact_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let artifact = tmp.path().join("artifact dir ñ");
    std::fs::create_dir_all(&artifact).unwrap();
    let tool = fake(
        tmp.path(),
        "/usr/bin/env | /usr/bin/grep -v -E '^(PWD|SHLVL|_|OLDPWD)=' ; /bin/pwd -P; echo \"$@\"",
    );
    // `SYNCTEX_VIEWER`/`SYNCTEX_EDITOR` would make the CLI run a command:
    // nothing of this process's environment may reach it.
    let args = uc::view_args(
        3,
        Path::new("/s/src/./a b.tex"),
        Path::new("/c/artifacts/b/main.pdf"),
    )
    .unwrap();
    let out = cli().run(uc::spec(&tool, args, &artifact)).await.unwrap();
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(
        lines,
        [
            artifact.canonicalize().unwrap().to_str().unwrap(),
            "view -i 3:0:/s/src/./a b.tex -o /c/artifacts/b/main.pdf",
        ],
        "no variable besides the shell's own, cwd = the Artifact directory"
    );
}

#[tokio::test]
async fn a_missing_or_failing_tool_is_typed() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("nope/synctex");
    assert_eq!(
        cli().run(uc::spec(&missing, vec![], tmp.path())).await,
        Err(SyncError::ToolMissing)
    );
    let texbin =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/missing-tool/texbin");
    assert_eq!(
        cli()
            .run(uc::spec(&texbin.join("synctex"), vec![], tmp.path()))
            .await,
        Err(SyncError::ToolMissing),
        "the missing-tool fixture has no synctex"
    );
    let failing = fake(
        tmp.path(),
        "echo 'SyncTeX ERROR: No SyncTeX available' >&2; exit 255",
    );
    assert_eq!(
        cli().run(uc::spec(&failing, vec![], tmp.path())).await,
        Err(SyncError::ToolFailed)
    );
}

#[test]
fn the_recent_cache_keeps_the_most_recently_used() {
    let r: Recent<u32> = Recent::default();
    for i in 0..(CACHED as u32 + 2) {
        r.put(format!("k{i}"), Arc::new(i));
    }
    assert!(r.get("k0").is_none() && r.get("k1").is_none());
    assert_eq!(r.get("k2").as_deref(), Some(&2));
    r.put("new".into(), Arc::new(99));
    assert_eq!(r.get("k2").as_deref(), Some(&2), "k2 was used, k3 went");
    assert!(r.get("k3").is_none());
}

#[tokio::test]
async fn error_output_over_its_cap_is_a_failing_tool() {
    let tmp = tempfile::tempdir().unwrap();
    let pidfile = tmp.path().join("pid");
    let tool = fake(
        tmp.path(),
        &format!(
            "echo $$ > '{}'; echo 'SyncTeX result begin'; exec /usr/bin/yes 'SyncTeX ERROR' >&2",
            pidfile.display()
        ),
    );
    let spec = ProcessSpec {
        max_output_bytes: 64 * 1024,
        timeout: Duration::from_secs(30),
        ..uc::spec(&tool, vec!["view".into()], tmp.path())
    };
    let started = Instant::now();
    assert_eq!(cli().run(spec).await, Err(SyncError::ToolFailed));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    let pid = pid_in(&pidfile).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!alive(pid), "stopped at the stderr cap");
}

/// A PDF whose cross-reference section is a stream (PDF 1.5, as pdfTeX
/// writes): objects `1..=n` at their offsets, except those listed in
/// `compressed` as `(object, container)`, which live in an object stream.
fn pdf_xref_stream(objects: &[Vec<u8>], compressed: &[(usize, usize)]) -> Vec<u8> {
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut offsets = vec![0usize; objects.len() + 1];
    for (i, o) in objects.iter().enumerate() {
        if compressed.iter().any(|(n, _)| *n == i + 1) {
            continue;
        }
        offsets[i + 1] = out.len();
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_obj = objects.len() + 1;
    let xref_at = out.len();
    let mut data = Vec::new();
    for n in 0..=xref_obj {
        let (t, f2, f3): (u8, u32, u16) = if n == 0 {
            (0, 0, 65535)
        } else if n == xref_obj {
            (1, xref_at as u32, 0)
        } else if let Some((_, c)) = compressed.iter().find(|(o, _)| *o == n) {
            (2, *c as u32, 0)
        } else {
            (1, offsets.get(n).copied().unwrap_or(0) as u32, 0)
        };
        data.push(t);
        data.extend_from_slice(&f2.to_be_bytes());
        data.extend_from_slice(&f3.to_be_bytes());
    }
    out.extend_from_slice(
        format!(
            "{xref_obj} 0 obj\n<< /Type /XRef /Size {} /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            xref_obj + 1,
            data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&data);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
    out
}

#[test]
fn a_flate_bomb_in_an_object_stream_is_refused_at_the_limit() {
    use std::io::Write as _;
    // 24 MiB of zeros (over the 16 MiB limit) compress to a few KiB.
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let zeros = vec![0u8; 1024 * 1024];
    for _ in 0..24 {
        z.write_all(&zeros).unwrap();
    }
    let bomb = z.finish().unwrap();
    let mut objstm = format!(
        "<< /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode /Length {} >>\nstream\n",
        bomb.len()
    )
    .into_bytes();
    objstm.extend_from_slice(&bomb);
    objstm.extend_from_slice(b"\nendstream");
    let doc = pdf_xref_stream(
        &[
            obj("<< /Type /Catalog /Pages 2 0 R >>"),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>"),
            objstm,
            obj("<< /Hidden true >>"),
        ],
        &[(5, 4)],
    );
    assert!(doc.len() < 200 * 1024, "{}", doc.len());
    let t = Instant::now();
    let r = LopdfPageBoxes.read(&doc);
    println!(
        "PROBE flate bomb: {:?} in {:?}",
        r.as_ref().map(Vec::len),
        t.elapsed()
    );
    assert!(
        r.is_err(),
        "decompression stops at {MAX_DECOMPRESSED} bytes"
    );
    // The same document without the bomb reads.
    let fine = pdf_xref_stream(
        &[
            obj("<< /Type /Catalog /Pages 2 0 R >>"),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>"),
        ],
        &[],
    );
    assert_eq!(
        LopdfPageBoxes.read(&fine).unwrap()[0].media,
        [0.0, 0.0, 595.0, 842.0]
    );
}

#[test]
fn hostile_page_trees_end_and_fall_back_to_default_pages() {
    let letter = [0.0, 0.0, 612.0, 792.0];
    // A kid that is not a dictionary; a /Parent cycle between a page and a
    // node; a Kids array naming its own node.
    let doc = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [5 0 R 3 0 R 2 0 R] /Count 2 >>"),
        obj("<< /Type /Page /Parent 4 0 R >>"),
        obj("<< /Type /Pages /Parent 3 0 R >>"),
        obj("[1 2 3]"),
    ]);
    let t = Instant::now();
    let b = LopdfPageBoxes.read(&doc).unwrap();
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert!(!b.is_empty());
    let default = domain::synctex::page_boxes(None, None, None);
    assert_eq!(
        b[0], default,
        "the non-page kid keeps its slot as a default page"
    );
    assert!(
        b.iter().all(|p| *p == default),
        "cycles end in defaults: {b:?}"
    );
    // Huge and overflowing numbers (a real past f32 reads as infinity).
    let huge = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99999999 99999999] /CropBox [0 0 999999999999999999999999999999999999999999.0 1] /Rotate 450 >>",
        ),
    ]);
    let h = LopdfPageBoxes.read(&huge).unwrap();
    assert_eq!(
        (h[0].media, h[0].crop, h[0].rotate),
        (letter, letter, 90),
        "huge boxes: defaults"
    );

    // A page tree deeper than anything real: the walk is bounded.
    for depth in [50usize, 400] {
        let mut objects = vec![obj("<< /Type /Catalog /Pages 2 0 R >>")];
        for i in 0..depth {
            let me = 2 + i;
            let parent = if i == 0 {
                String::new()
            } else {
                format!("/Parent {} 0 R ", me - 1)
            };
            let media = if i == 0 {
                "/MediaBox [0 0 500 700] "
            } else {
                ""
            };
            objects.push(obj(&format!(
                "<< /Type /Pages {parent}{media}/Kids [{} 0 R] /Count 1 >>",
                me + 1
            )));
        }
        objects.push(obj(&format!("<< /Type /Page /Parent {} 0 R >>", depth + 1)));
        let t = Instant::now();
        let r = LopdfPageBoxes.read(&pdf(&objects));
        println!(
            "PROBE page tree depth {depth}: {:?} in {:?}",
            r.as_ref().map(Vec::len),
            t.elapsed()
        );
        assert!(t.elapsed() < Duration::from_secs(5));
        if depth == 50 {
            assert_eq!(
                r.unwrap()[0].media,
                [0.0, 0.0, 500.0, 700.0],
                "inherited through 50 levels"
            );
        }
    }
}
