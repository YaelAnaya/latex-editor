//! Builds the `synctex-geometry` fixture with the M0-03 runner (cwd = Main
//! Document dir, ADR/TRD §5) and checks the SyncTeX CLI round trip.
//! Lines starting with `PROBE` are evidence for FINDINGS.md.

use build_runner::{build, BuildRequest, Engine, ShellEscape, Toolchain};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use synctex_sync::*;

const TEXBIN: &str = "/Library/TeX/texbin";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/synctex-geometry")
}

/// (file, marker, one-based line) for every MARK* word in a source file.
fn markers(project: &Path, rel: &str) -> Vec<(String, String, u32)> {
    std::fs::read_to_string(project.join(rel)).unwrap().lines().enumerate()
        .filter_map(|(i, l)| l.split_whitespace().find(|w| w.starts_with("MARK")).map(|w| (rel.to_owned(), w.to_owned(), i as u32 + 1)))
        .collect()
}

struct Built { pdf: PathBuf, snapshot_root: PathBuf, manifest: Manifest }

async fn build_main(tmp: &Path, project: &Path, main: &str, engine: Engine) -> Built {
    let tc = Toolchain { texbin: TEXBIN.into(), perl_dir: "/usr/bin".into(), extra_path: vec![] };
    let key = main.replace(['/', '.'], "_");
    let req = BuildRequest {
        project: project.to_path_buf(),
        build_dir: tmp.join(format!("cache/main/{key}-{}", engine.as_str())),
        artifacts_dir: tmp.join("cache/artifacts"),
        build_id: format!("{key}-{}", engine.as_str()),
        main: main.into(),
        engine,
        shell_escape: ShellEscape::Off,
        timeout: Duration::from_secs(120),
        cd_to_main: true,
    };
    let (_tx, rx) = tokio::sync::oneshot::channel();
    let r = build(&tc, &req, rx).await.unwrap();
    assert_eq!(r.status, "succeeded", "{main}: {}", r.output);
    let a = r.artifact.unwrap();
    assert!(a.synctex.is_some());
    Built { manifest: Manifest::load(&a.dir).unwrap(), pdf: a.pdf, snapshot_root: req.build_dir.join("src").canonicalize().unwrap() }
}

#[tokio::test]
async fn page_boxes_of_the_fixture() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    copy(&fixture(), &project);
    let main = build_main(tmp.path(), &project, "main.tex", Engine::Pdflatex).await;
    let cropped = build_main(tmp.path(), &project, "cropped.tex", Engine::Pdflatex).await;
    let rotated = build_main(tmp.path(), &project, "rotated.tex", Engine::Pdflatex).await;
    let b = page_boxes(&main.pdf).unwrap();
    assert_eq!(b.len(), 2);
    assert_eq!((b[0].crop, b[0].rotate), (b[0].media, 0));
    let c = page_boxes(&cropped.pdf).unwrap();
    assert_eq!((c[0].crop, c[0].rotate), ([40.0, 60.0, 530.0, 800.0], 0));
    let r = page_boxes(&rotated.pdf).unwrap();
    assert_eq!((r[0].crop, r[0].rotate), ([30.0, 50.0, 560.0, 800.0], 90));
    println!("PROBE page boxes: main media={:?}; cropped crop={:?}; rotated crop={:?} rotate={}", b[0].media, c[0].crop, r[0].crop, r[0].rotate);
}

#[tokio::test]
async fn forward_then_inverse_returns_the_marker_line() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    copy(&fixture(), &project);
    let synctex = Path::new(TEXBIN).join("synctex");
    for engine in [Engine::Pdflatex, Engine::Xelatex, Engine::Lualatex] {
        for main in ["main.tex", "cropped.tex", "rotated.tex"] {
            if engine != Engine::Pdflatex && main != "main.tex" {
                continue; // \pdfpageattr is pdfTeX-only
            }
            let built = build_main(tmp.path(), &project, main, engine).await;
            let mut files = vec![main.to_owned()];
            if main == "main.tex" {
                files.push("capítulos/sección.tex".into());
            }
            for f in &files {
                for (rel, marker, line) in markers(&project, f) {
                    let input = built.snapshot_root.join(&rel);
                    let t = Instant::now();
                    let hits = view(&synctex, &built.pdf, &input, line, 0).unwrap();
                    let view_ms = t.elapsed().as_millis();
                    assert!(!hits.is_empty(), "{marker}: no view result");
                    let h = &hits[0];
                    let t = Instant::now();
                    let back = edit(&synctex, &built.pdf, h.page, h.x, h.y).unwrap().expect("edit result");
                    let edit_ms = t.elapsed().as_millis();
                    let mapped = to_project_path(&built.snapshot_root, &back.input, &built.manifest);
                    println!("PROBE {} {main} {marker} ({rel}:{line}): view hits={} page={} x={:.1} y={:.1} box=[h {:.1}, v {:.1}, W {:.1}, H {:.1}] → edit {}:{} col={} ({view_ms}/{edit_ms} ms)",
                        engine.as_str(), hits.len(), h.page, h.x, h.y, h.h, h.v, h.w, h.height, mapped.as_deref().unwrap_or("?"), back.line, back.column);
                    assert_eq!(mapped.as_deref(), Some(rel.as_str()), "{marker}: wrong file {}", back.input);
                    assert!(back.line.abs_diff(line) <= 1, "{marker}: line {} vs {line}", back.line);
                }
            }
        }
    }
}

#[tokio::test]
async fn freshness_against_the_artifact_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    copy(&fixture(), &project);
    let built = build_main(tmp.path(), &project, "main.tex", Engine::Pdflatex).await;
    let rel = "capítulos/sección.tex";
    let text = std::fs::read_to_string(project.join(rel)).unwrap();
    assert_eq!(freshness(&project, &built.manifest, rel, Some(&text)), Freshness::Fresh);
    assert_eq!(freshness(&project, &built.manifest, rel, Some(&(text.clone() + "x"))), Freshness::BufferModified);
    std::fs::write(project.join(rel), text + "\nEdited on disk.\n").unwrap();
    assert_eq!(freshness(&project, &built.manifest, rel, None), Freshness::DiskChanged);
    println!("PROBE freshness: fresh / buffer-modified / disk-changed detected against manifest {}", built.manifest.build_id);
}

fn copy(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy(&e.path(), &to) } else { std::fs::copy(e.path(), to).unwrap(); }
    }
}
