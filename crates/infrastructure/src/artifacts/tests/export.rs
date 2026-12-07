//! `artifact_export` (M5-02) on Artifacts promoted through the real
//! lifecycle (fake latexmk), with a fake save dialog.

use super::*;
use crate::artifacts::export::{destination, safe_write};
use application::artifact::ExportError;
use application::ports::SaveDestination;

type Meanwhile = Box<dyn Fn() + Send + Sync>;

/// The save dialog: answers `answer` and records what it was asked; runs
/// `meanwhile` while it is "open" (what happens while the user chooses).
struct FakeDialog {
    answer: Option<PathBuf>,
    asked: Mutex<Vec<String>>,
    meanwhile: Option<Meanwhile>,
}

impl FakeDialog {
    fn answering(answer: Option<PathBuf>) -> Self {
        Self {
            answer,
            asked: Mutex::default(),
            meanwhile: None,
        }
    }
    fn meanwhile(mut self, f: Meanwhile) -> Self {
        self.meanwhile = Some(f);
        self
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl SaveDestination for FakeDialog {
    fn choose(&self, suggested_name: &str) -> Option<PathBuf> {
        self.asked.lock().unwrap().push(suggested_name.to_owned());
        if let Some(f) = &self.meanwhile {
            f();
        }
        self.answer.clone()
    }
}

/// Fails after handing out `ok` bytes (a disk that fills up mid-copy).
struct FailingReader {
    ok: usize,
}

impl Read for FailingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.ok == 0 {
            return Err(std::io::Error::other("disk full"));
        }
        let n = buf.len().min(self.ok);
        buf[..n].fill(b'%');
        self.ok -= n;
        Ok(n)
    }
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

impl H {
    fn export(
        &self,
        artifact_id: &str,
        dialog: &FakeDialog,
    ) -> Result<Option<PathBuf>, ExportError> {
        self.artifacts.export(&self.project, artifact_id, dialog)
    }

    fn pdf_bytes(&self, a: &ArtifactRecord) -> Vec<u8> {
        std::fs::read(
            self.tmp
                .path()
                .join("cache/projects")
                .join(self.project.as_str())
                .join(&a.pdf_key),
        )
        .unwrap()
    }

    /// A destination folder named with spaces and accents.
    fn out_dir(&self) -> PathBuf {
        let d = self.tmp.path().join("Mis documentos/Año 2026");
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn exports_the_last_good_pdf_byte_for_byte_to_a_unicode_path() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let before = h.files("b1");
    let dest = h.out_dir().join("Reporte ñ 2026.pdf");
    let dialog = FakeDialog::answering(Some(dest.clone()));
    assert_eq!(h.export(&a.id, &dialog), Ok(Some(dest.clone())));
    assert_eq!(
        dialog.asked(),
        ["main.pdf"],
        "proposes <Main Document stem>.pdf"
    );
    let out = std::fs::read(&dest).unwrap();
    assert_eq!(out, h.pdf_bytes(&a));
    assert_eq!(sha256_hex(&out), a.pdf_sha256);
    assert_eq!(out.len() as u64, a.byte_length);
    assert_eq!(
        listing(&h.out_dir()),
        ["Reporte ñ 2026.pdf"],
        "no temp file left"
    );
    assert_eq!(h.files("b1"), before, "the Artifact is untouched");
    assert!(h.artifacts.files().verify(&a));

    // Exporting over an existing file replaces it; an upper-case extension is a PDF too.
    let existing = h.out_dir().join("viejo.PDF");
    std::fs::write(&existing, "an older export").unwrap();
    let dialog = FakeDialog::answering(Some(existing.clone()));
    assert_eq!(h.export(&a.id, &dialog), Ok(Some(existing.clone())));
    assert_eq!(std::fs::read(&existing).unwrap(), out);
    assert_eq!(listing(&h.out_dir()), ["Reporte ñ 2026.pdf", "viejo.PDF"]);

    // Inside the Project Folder is allowed (owner decision D4).
    let inside = h.root().join("main.pdf");
    let dialog = FakeDialog::answering(Some(inside.clone()));
    assert_eq!(h.export(&a.id, &dialog), Ok(Some(inside.clone())));
    assert_eq!(std::fs::read(&inside).unwrap(), out);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_canceled_dialog_writes_nothing() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let dir = h.out_dir();
    std::fs::write(dir.join("main.pdf"), "keep").unwrap();
    let before = listing(&dir);
    let dialog = FakeDialog::answering(None);
    assert_eq!(h.export(&a.id, &dialog), Ok(None));
    assert_eq!(dialog.asked().len(), 1);
    assert_eq!(listing(&dir), before);
    assert_eq!(std::fs::read(dir.join("main.pdf")).unwrap(), b"keep");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_current_last_good_artifact_is_exported() {
    let h = H::new();
    let dest = h.out_dir().join("x.pdf");
    let dialog = FakeDialog::answering(Some(dest.clone()));
    let older = h.good("main.tex").await;
    let newer = h.good("main.tex").await;
    // An older Artifact a newer Last Good Artifact replaced.
    assert_eq!(h.export(&older.id, &dialog), Err(ExportError::NotLastGood));
    // A candidate the viewer has not validated.
    h.build("main.tex", Run::Pdf).await;
    let candidate = h.candidate("main.tex").unwrap();
    assert_eq!(
        h.export(&candidate.id, &dialog),
        Err(ExportError::NotLastGood)
    );
    // Unknown here, or another Project's.
    assert_eq!(h.export("nope", &dialog), Err(ExportError::Unknown));
    let elsewhere = ProjectId::parse("00000000-0000-4000-8000-000000000099").unwrap();
    assert_eq!(
        h.artifacts.export(&elsewhere, &newer.id, &dialog),
        Err(ExportError::Unknown)
    );
    assert!(
        dialog.asked().is_empty(),
        "refused before the dialog is shown"
    );
    assert!(!dest.exists());
    // Each Main Document's own Last Good Artifact is exportable.
    let other = h.good("other.tex").await;
    assert_eq!(h.export(&newer.id, &dialog), Ok(Some(dest.clone())));
    let dialog = FakeDialog::answering(Some(h.out_dir().join("y.pdf")));
    assert!(h.export(&other.id, &dialog).unwrap().is_some());
    assert_eq!(dialog.asked(), ["other.pdf"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn destinations_in_the_app_cache_are_refused() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let cache = h.tmp.path().join("cache");
    let project_cache = cache.join("projects").join(h.project.as_str());
    let refused = |p: PathBuf| {
        let before = std::fs::read(&p).ok();
        let dialog = FakeDialog::answering(Some(p.clone()));
        assert_eq!(
            h.export(&a.id, &dialog),
            Err(ExportError::Denied("appCache")),
            "{p:?}"
        );
        assert_eq!(std::fs::read(&p).ok(), before, "{p:?} was written");
    };
    refused(cache.join("x.pdf"));
    refused(project_cache.join("artifacts/b1/main.pdf"));
    refused(project_cache.join("artifacts/x.pdf"));
    // Reached through a symlinked folder, or with different letter case.
    let link = h.tmp.path().join("Atajo");
    std::os::unix::fs::symlink(project_cache.join("artifacts"), &link).unwrap();
    refused(link.join("x.pdf"));
    let nested = h.out_dir().join("deep");
    std::os::unix::fs::symlink(&cache, &nested).unwrap();
    refused(nested.join("projects/x.pdf"));
    let upper = PathBuf::from(cache.to_string_lossy().to_uppercase()).join("x.pdf");
    assert!(matches!(
        destination(&upper, &cache),
        Err(ExportError::Denied(_) | ExportError::InvalidPath(_))
    ));
    assert!(h.artifacts.files().verify(&a), "the Artifact is untouched");
    assert_eq!(
        listing(&project_cache.join("artifacts/b1")),
        ["main.pdf", "main.synctex.gz", "manifest.json"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_symlink_at_the_destination_is_replaced_not_written_through() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let outside = h.tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let target = outside.join("target.pdf");
    std::fs::write(&target, "not yours").unwrap();
    let dest = h.out_dir().join("link.pdf");
    std::os::unix::fs::symlink(&target, &dest).unwrap();
    let dialog = FakeDialog::answering(Some(dest.clone()));
    assert_eq!(h.export(&a.id, &dialog), Ok(Some(dest.clone())));
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"not yours",
        "the link's target is untouched"
    );
    let m = std::fs::symlink_metadata(&dest).unwrap();
    assert!(
        m.file_type().is_file(),
        "the link itself was replaced by a regular file"
    );
    assert_eq!(std::fs::read(&dest).unwrap(), h.pdf_bytes(&a));
    // A dangling link is replaced the same way.
    let dangling = h.out_dir().join("dangling.pdf");
    std::os::unix::fs::symlink(outside.join("missing.pdf"), &dangling).unwrap();
    let dialog = FakeDialog::answering(Some(dangling.clone()));
    assert!(h.export(&a.id, &dialog).unwrap().is_some());
    assert!(!outside.join("missing.pdf").exists());
    assert!(
        std::fs::symlink_metadata(&dangling)
            .unwrap()
            .file_type()
            .is_file()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_destinations_are_refused_and_never_fixed_up() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let dir = h.out_dir();
    std::fs::create_dir(dir.join("carpeta.pdf")).unwrap();
    let cases: Vec<(PathBuf, ExportError)> = vec![
        (dir.join("main.txt"), ExportError::Extension),
        (dir.join("main"), ExportError::Extension),
        (dir.join("main.pdf.exe"), ExportError::Extension),
        (dir.join(".pdf"), ExportError::Extension),
        (
            PathBuf::from("relative/main.pdf"),
            ExportError::InvalidPath("the path is not absolute"),
        ),
        (
            PathBuf::from(format!("{}/.", dir.display())),
            ExportError::InvalidPath("no file name"),
        ),
        (
            PathBuf::from(format!("{}/..", dir.display())),
            ExportError::InvalidPath("no file name"),
        ),
        (
            dir.join("missing/main.pdf"),
            ExportError::InvalidPath("the folder does not exist"),
        ),
        (dir.join("carpeta.pdf"), ExportError::Denied("directory")),
    ];
    for (p, e) in cases {
        let dialog = FakeDialog::answering(Some(p.clone()));
        assert_eq!(h.export(&a.id, &dialog), Err(e), "{p:?}");
    }
    use std::os::unix::ffi::OsStrExt;
    let not_utf8 = dir.join(std::ffi::OsStr::from_bytes(b"\xff.pdf"));
    let dialog = FakeDialog::answering(Some(not_utf8));
    assert_eq!(
        h.export(&a.id, &dialog),
        Err(ExportError::InvalidPath("the path is not UTF-8"))
    );
    assert_eq!(
        listing(&dir),
        ["carpeta.pdf"],
        "nothing written, nothing appended"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_write_leaves_the_existing_destination_and_no_temp_file() {
    let h = H::new();
    let a = h.good("main.tex").await;
    let dir_path = h.out_dir();
    std::fs::write(dir_path.join("informe.pdf"), "precious").unwrap();
    let dir = Dir::open_ambient_dir(&dir_path, cap_std::ambient_authority()).unwrap();
    let survives = |what: &str| {
        assert_eq!(
            std::fs::read(dir_path.join("informe.pdf")).unwrap(),
            b"precious",
            "{what}"
        );
        assert_eq!(
            listing(&dir_path),
            ["informe.pdf"],
            "{what}: a temp file remains"
        );
    };

    // The copy fails mid-way.
    let half = usize::try_from(a.byte_length / 2).unwrap();
    let r = safe_write(
        &dir,
        "informe.pdf",
        &mut FailingReader { ok: half },
        &a.pdf_sha256,
        a.byte_length,
    );
    assert!(matches!(r, Err(ExportError::Failed(_))), "{r:?}");
    survives("a write failure");

    // What was written doesn't hash to the Artifact's `pdf_sha256`.
    let mut other = pdf("someone else");
    other.resize(usize::try_from(a.byte_length).unwrap(), b'\n');
    let r = safe_write(
        &dir,
        "informe.pdf",
        &mut other.as_slice(),
        &a.pdf_sha256,
        a.byte_length,
    );
    assert_eq!(r, Err(ExportError::HashMismatch));
    survives("a hash mismatch");
    // Or is shorter / longer than recorded.
    let bytes = h.pdf_bytes(&a);
    let r = safe_write(
        &dir,
        "informe.pdf",
        &mut &bytes[..10],
        &a.pdf_sha256,
        a.byte_length,
    );
    assert_eq!(r, Err(ExportError::HashMismatch));
    let mut longer = bytes.clone();
    longer.push(b'\n');
    let r = safe_write(
        &dir,
        "informe.pdf",
        &mut longer.as_slice(),
        &a.pdf_sha256,
        a.byte_length,
    );
    assert_eq!(r, Err(ExportError::HashMismatch));
    survives("a length mismatch");

    // End to end: the Artifact's PDF changed on disk (same length) after it was promoted.
    let pdf_path = h.artifact_dir("b1").join("main.pdf");
    let mut changed = bytes.clone();
    changed[12] ^= 0x20;
    std::fs::write(&pdf_path, &changed).unwrap();
    let dialog = FakeDialog::answering(Some(dir_path.join("informe.pdf")));
    assert_eq!(h.export(&a.id, &dialog), Err(ExportError::HashMismatch));
    survives("a changed Artifact");
    assert_eq!(
        std::fs::read(&pdf_path).unwrap(),
        changed,
        "the source is never modified"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_promoted_while_the_dialog_is_open_makes_the_export_a_conflict() {
    let h = H::new();
    let shown = h.good("main.tex").await;
    h.build("main.tex", Run::Pdf).await;
    let candidate = h.candidate("main.tex").unwrap();
    let dest = h.out_dir().join("informe.pdf");
    let (artifacts, project) = (h.artifacts.clone(), h.project.clone());
    let dialog = FakeDialog::answering(Some(dest)).meanwhile(Box::new(move || {
        let promoted = artifacts.ack(&project, &candidate.id, Verdict::Valid);
        assert!(
            matches!(promoted, Ok(AckOutcome::Promoted(_))),
            "{promoted:?}"
        );
    }));
    assert_eq!(h.export(&shown.id, &dialog), Err(ExportError::NotLastGood));
    assert_eq!(dialog.asked().len(), 1);
    assert!(
        listing(&h.out_dir()).is_empty(),
        "nothing written, no temp file"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_artifact_swept_or_dropped_while_the_dialog_is_open_writes_nothing() {
    let h = H::new();
    let shown = h.good("main.tex").await;
    let dir = h.out_dir();
    std::fs::write(dir.join("informe.pdf"), "precious").unwrap();
    let untouched = |what: &str| {
        assert_eq!(
            listing(&dir),
            ["informe.pdf"],
            "{what}: something was written"
        );
        assert_eq!(
            std::fs::read(dir.join("informe.pdf")).unwrap(),
            b"precious",
            "{what}"
        );
    };
    let dialog = |f: Meanwhile| FakeDialog::answering(Some(dir.join("informe.pdf"))).meanwhile(f);

    // A newer Build is promoted, the Workspace closes and a sweep that keeps
    // only what is protected runs: the shown Artifact's files are gone. The
    // export is refused cleanly.
    h.build("main.tex", Run::Pdf).await;
    let newer = h.candidate("main.tex").unwrap();
    let sweeper = Arc::new(
        Artifacts::new(
            h.tmp.path().join("cache"),
            Arc::new(SqliteArtifacts::new(h.db.clone())),
            h.store.clone(),
            Arc::new(FixedClock(NOW.into())),
            Arc::new(UuidV4),
        )
        .with_locks(h.store.locks().clone())
        .with_policy(SweepPolicy {
            keep_recent: 0,
            quota_bytes: u64::MAX,
        }),
    );
    let (project, shown_dir) = (h.project.clone(), h.artifact_dir(&shown.build_id));
    let d = dialog(Box::new(move || {
        assert!(sweeper.ack(&project, &newer.id, Verdict::Valid).is_ok());
        sweeper.discard_candidates(&project).unwrap();
        sweeper.close(&project, &HashSet::new()).unwrap();
        assert!(!shown_dir.exists(), "the sweep removed the shown Artifact");
    }));
    assert_eq!(h.export(&shown.id, &d), Err(ExportError::NotLastGood));
    untouched("after a sweep");

    // The Artifact is dropped (its files went, as startup recovery finds).
    let current = h.last_good("main.tex").unwrap();
    let (artifacts, project, a) = (h.artifacts.clone(), h.project.clone(), current.clone());
    let d = dialog(Box::new(move || {
        artifacts.files().remove(&project, &a.build_id);
        artifacts.repo().drop_artifact(&project, &a.id).unwrap();
    }));
    assert_eq!(h.export(&current.id, &d), Err(ExportError::Unknown));
    untouched("after the Artifact was dropped");

    // Its files vanish while it is still recorded as the Last Good Artifact.
    let third = h.good("main.tex").await;
    let (artifacts, project, a) = (h.artifacts.clone(), h.project.clone(), third.clone());
    let d = dialog(Box::new(move || {
        artifacts.files().remove(&project, &a.build_id)
    }));
    assert!(matches!(
        h.export(&third.id, &d),
        Err(ExportError::Failed(_))
    ));
    untouched("after the files vanished");
}
