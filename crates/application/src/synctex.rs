//! SyncTeX navigation (FR-08, TRD §6, M5-03): forward (source line → boxes
//! in the PDF) and inverse (PDF point → source lines) through the pinned
//! `synctex` CLI, on one Artifact, mapped to Project paths only through that
//! Artifact's manifest, and refused for a file that no longer matches what
//! was compiled.
//!
//! The invocation is closed and defined only here (TRD §9, like
//! [`crate::latexmk`]): `synctex view -i <line>:0:<input> -o <pdf>` and
//! `synctex edit -o <page>:<x>:<y>:<pdf>`, by absolute path from the TeX bin
//! directory the toolchain detection judged, with an empty environment (the
//! CLI would run `SYNCTEX_VIEWER`/`SYNCTEX_EDITOR` from it), `stdin` closed,
//! `cwd` = the Artifact's directory, a short timeout and an output cap. The
//! renderer's values reach argv only as numbers inside a token that starts
//! with a digit; file names come from the backend (the Artifact's recorded
//! key, the names TeX wrote in the SyncTeX file) and are checked anyway.
//!
//! Trust is not required (owner decision D5, ADR-0011): `synctex` is a fixed
//! read-only TeX Live tool run on Artifacts, which exist only because a
//! trusted Build ran; it executes no document code.

use crate::artifact::{ArtifactFiles, ArtifactRecord, ProjectScanner};
use crate::error::AppErrorKind;
use crate::ports::{BoxFuture, BuildManifest, ProcessSpec};
use domain::synctex::{Freshness, PageBoxes, ProjectPaths};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long one CLI call may take (the spike measured ~6 ms; M0-04 finding 10).
pub const TIMEOUT: Duration = Duration::from_secs(5);
/// stdout kept per call (stderr: a quarter of it). Past it the process is
/// stopped and only the whole lines read so far count.
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// SyncTeX file names of one Project file tried by one forward search (the
/// same file `\input` under two spellings).
pub const MAX_SPELLINGS: usize = 4;
/// Largest line or page number accepted from the renderer.
pub const MAX_INDEX: u32 = 10_000_000;
/// Largest absolute coordinate accepted from the renderer, in big points
/// (PDF pages are at most 14 400 units; `/UserUnit` aside).
pub const MAX_COORDINATE: f64 = 1_000_000.0;

/// Why a SyncTeX request was refused or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    /// No such Artifact in this Project (`NOT_FOUND`).
    UnknownArtifact,
    /// The Artifact has no SyncTeX file (`hasSyncTex: false`): `SYNC_UNAVAILABLE`.
    NoSyncTex,
    /// `synctex` is missing or invalid in the toolchain detection: `TOOL_MISSING`.
    ToolMissing,
    /// `synctex` ran and failed (exit status, spawn error): `TOOL_FAILED`.
    ToolFailed,
    /// The CLI did not answer within [`TIMEOUT`]; its process tree was stopped.
    Timeout,
    /// The file differs from what the Artifact compiled: `STALE_VERSION`
    /// with the Project path and why; no geometry is returned.
    Stale {
        path: String,
        reason: Freshness,
    },
    /// A renderer value out of range (`INVALID_ARGUMENT`).
    InvalidArgument {
        field: &'static str,
        reason: &'static str,
    },
    /// A Project file name that can't be handed to the CLI safely (a
    /// shell-active or control character in it). Nothing ran.
    UnsafePath(UnsafePath),
    /// The app's cache directory (where Artifacts and snapshots live) has a
    /// path the CLI can't be given safely. Nothing ran. (POSIX rule; Windows
    /// paths need their own rule, #12.)
    UnsafeCachePath(UnsafePath),
    Storage(AppErrorKind),
}

impl From<AppErrorKind> for SyncError {
    /// An Artifact whose files vanished (swept, removed) is unknown.
    fn from(e: AppErrorKind) -> Self {
        match e {
            AppErrorKind::NotFound { what: "artifact" } => Self::UnknownArtifact,
            e => Self::Storage(e),
        }
    }
}

/// Why a path is refused as a CLI argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafePath {
    /// Not absolute (it would also be read relative to `cwd`).
    Relative,
    /// Not valid UTF-8.
    NotUtf8,
    /// A control character, or one a shell would act on (`` ` $ " \ ``).
    Character(char),
}

/// A path the closed argv may carry: absolute, UTF-8, no control or
/// shell-active characters (TRD §9; the same rule as the folders of a Main
/// Document handed to latexmk, M4-03). Being absolute, it never starts with `-`.
pub fn check_path(p: &Path) -> Result<&str, UnsafePath> {
    let s = p.to_str().ok_or(UnsafePath::NotUtf8)?;
    if !s.starts_with('/') {
        return Err(UnsafePath::Relative);
    }
    if let Some(c) = s
        .chars()
        .find(|c| c.is_control() || matches!(c, '`' | '$' | '"' | '\\'))
    {
        return Err(UnsafePath::Character(c));
    }
    Ok(s)
}

/// A one-based line or page from the renderer.
pub fn check_index(field: &'static str, n: u32) -> Result<u32, SyncError> {
    if n == 0 || n > MAX_INDEX {
        return Err(SyncError::InvalidArgument {
            field,
            reason: "must be between 1 and 10000000",
        });
    }
    Ok(n)
}

/// A coordinate from the renderer (SyncTeX space, big points).
pub fn check_coordinate(field: &'static str, v: f64) -> Result<f64, SyncError> {
    if !v.is_finite() || v.abs() > MAX_COORDINATE {
        return Err(SyncError::InvalidArgument {
            field,
            reason: "must be a finite number of points",
        });
    }
    Ok(v)
}

/// `synctex view -i <line>:0:<input> -o <pdf>`. The token after `-i` starts
/// with the line number, so it is never read as an option, and the column is
/// always the documented "not relevant" value. The PDF (in the cache) is
/// checked first: a refused cache path is reported as such
/// ([`SyncError::UnsafeCachePath`]), not as the Project file's name.
pub fn view_args(line: u32, input: &Path, pdf: &Path) -> Result<Vec<OsString>, SyncError> {
    let pdf = check_path(pdf).map_err(SyncError::UnsafeCachePath)?;
    let input = check_path(input).map_err(SyncError::UnsafePath)?;
    Ok(vec![
        "view".into(),
        "-i".into(),
        format!("{line}:{}:{input}", domain::synctex::COLUMN_FALLBACK).into(),
        "-o".into(),
        pdf.into(),
    ])
}

/// `synctex edit -o <page>:<x>:<y>:<pdf>` (coordinates with three decimals,
/// SyncTeX space). The token starts with the page number.
pub fn edit_args(page: u32, x: f64, y: f64, pdf: &Path) -> Result<Vec<OsString>, SyncError> {
    let pdf = check_path(pdf).map_err(SyncError::UnsafeCachePath)?;
    Ok(vec![
        "edit".into(),
        "-o".into(),
        format!("{page}:{x:.3}:{y:.3}:{pdf}").into(),
    ])
}

/// The whole invocation: absolute tool, no environment at all, the
/// Artifact's directory as `cwd`, [`TIMEOUT`] and [`MAX_OUTPUT_BYTES`].
pub fn spec(tool: &Path, args: Vec<OsString>, cwd: &Path) -> ProcessSpec {
    ProcessSpec {
        program: tool.to_path_buf(),
        args,
        env: Vec::new(),
        cwd: cwd.to_path_buf(),
        timeout: TIMEOUT,
        max_output_bytes: MAX_OUTPUT_BYTES,
    }
}

/// What a CLI call printed (whole, or cut at the cap).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncTexOutput {
    pub stdout: String,
    /// The output reached the cap: the process was stopped there.
    pub truncated: bool,
}

/// Port: runs one closed `synctex` invocation through the process supervisor.
pub trait SyncTexRunner: Send + Sync {
    fn run(&self, spec: ProcessSpec) -> BoxFuture<'_, Result<SyncTexOutput, SyncError>>;
}

/// The files of an Artifact as the CLI is given them: absolute paths inside
/// `artifacts/<buildId>/`, reached without links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedArtifact {
    /// The Artifact's directory (the CLI's `cwd`).
    pub dir: PathBuf,
    /// The PDF; its SyncTeX file sits next to it with the same stem.
    pub pdf: PathBuf,
}

/// Port: the Artifact files SyncTeX needs. Blocking.
pub trait SyncTexFiles: Send + Sync {
    /// The PDF and directory of an Artifact, through its recorded key only
    /// (`artifacts/<buildId>/<name>`), checked to be regular files and not
    /// links; `NotFound` (`what = "synctex"`) when its SyncTeX file is gone.
    fn locate(&self, a: &ArtifactRecord) -> Result<LocatedArtifact, AppErrorKind>;
    /// The snapshot root of a manifest as absolute paths
    /// (`<cache>/projects/<projectId>/<snapshotRootKey>`, as built and
    /// resolved), the prefixes TeX's recorded names start with.
    fn snapshot_roots(&self, m: &BuildManifest) -> Result<Vec<PathBuf>, AppErrorKind>;
    /// The file names TeX recorded in the Artifact's SyncTeX file (`Input:` lines).
    fn inputs(&self, a: &ArtifactRecord) -> Result<Vec<String>, AppErrorKind>;
}

/// Port: page boxes of a PDF (lopdf). Blocking.
pub trait PageBoxReader: Send + Sync {
    fn read(&self, pdf: &[u8]) -> Result<Vec<PageBoxes>, String>;
}

/// What an Artifact compiled and how SyncTeX names map to it. An Artifact
/// is immutable, so this is read once and kept with it.
#[derive(Debug, Clone)]
pub struct Mapping {
    pub manifest: BuildManifest,
    /// The snapshot root's spellings (as built, then as the system resolves it).
    pub roots: Vec<PathBuf>,
    pub paths: ProjectPaths,
}

/// Reads an Artifact's manifest and snapshot roots. Blocking.
pub fn mapping(
    artifacts: &dyn ArtifactFiles,
    files: &dyn SyncTexFiles,
    a: &ArtifactRecord,
) -> Result<Mapping, SyncError> {
    let manifest = artifacts.manifest(a)?;
    let roots = files.snapshot_roots(&manifest)?;
    let paths = ProjectPaths::new(
        roots
            .iter()
            .map(|r| r.to_string_lossy().into_owned())
            .collect(),
        manifest.entries.iter().map(|e| e.path.clone()),
    );
    Ok(Mapping {
        manifest,
        roots,
        paths,
    })
}

/// One Artifact ready for the CLI: the tool, its files (checked now) and
/// its mapping.
#[derive(Debug, Clone)]
pub struct Target {
    pub tool: PathBuf,
    pub files: LocatedArtifact,
    pub mapping: std::sync::Arc<Mapping>,
}

impl Mapping {
    /// The name to give `synctex view` for a Project path when the names
    /// TeX recorded can't be read: the snapshot path as the system resolves
    /// it (what TeX records for a file below the Main Document's directory).
    pub fn fallback_input(&self, path: &str) -> Option<PathBuf> {
        self.roots.last().map(|r| r.join(path))
    }
}

/// Checks that SyncTeX can answer for the Artifact: it has a SyncTeX file,
/// `tool` is the absolute `synctex` the toolchain detection judged ready
/// (None: missing or invalid), and its files are there now (a PDF gone is an
/// unknown Artifact). `mapping` loads the manifest when it is not cached.
/// Blocking.
pub fn target(
    files: &dyn SyncTexFiles,
    a: &ArtifactRecord,
    tool: Option<PathBuf>,
    mapping: impl FnOnce() -> Result<std::sync::Arc<Mapping>, SyncError>,
) -> Result<Target, SyncError> {
    if a.synctex_key.is_none() {
        return Err(SyncError::NoSyncTex);
    }
    let tool = tool
        .filter(|t| t.is_absolute())
        .ok_or(SyncError::ToolMissing)?;
    let located = files.locate(a).map_err(|e| match e {
        AppErrorKind::NotFound { what: "synctex" } => SyncError::NoSyncTex,
        e => SyncError::from(e),
    })?;
    Ok(Target {
        tool,
        files: located,
        mapping: mapping()?,
    })
}

/// The stale guard for one Project path: its disk hash now (the Stale
/// scanner: same exclusions, limits and size + mtime trust) against the
/// manifest's. Blocking.
pub fn check_fresh(
    scanner: &dyn ProjectScanner,
    a: &ArtifactRecord,
    root: &Path,
    manifest: &BuildManifest,
    path: &str,
) -> Result<(), SyncError> {
    match freshness_of(scanner, a, root, manifest, &[path])?[0] {
        Freshness::Fresh => Ok(()),
        reason => Err(SyncError::Stale {
            path: path.to_owned(),
            reason,
        }),
    }
}

/// The freshness of several Project paths with one scan of the Project
/// Folder (none when no path is in the manifest). Blocking.
pub fn freshness_of(
    scanner: &dyn ProjectScanner,
    a: &ArtifactRecord,
    root: &Path,
    manifest: &BuildManifest,
    paths: &[&str],
) -> Result<Vec<Freshness>, SyncError> {
    let compiled = |p: &str| {
        manifest
            .entries
            .iter()
            .find(|e| e.path == p)
            .map(|e| e.sha256.clone())
    };
    let compiled: Vec<Option<String>> = paths.iter().map(|p| compiled(p)).collect();
    let now = if compiled.iter().any(Option::is_some) {
        scanner.entries(&a.project_id, root)?
    } else {
        Vec::new()
    };
    Ok(paths
        .iter()
        .zip(&compiled)
        .map(|(p, c)| {
            let disk = now.iter().find(|e| e.path == *p).map(|e| e.sha256.as_str());
            domain::synctex::freshness(c.as_deref(), disk)
        })
        .collect())
}

/// Inverse locations checked by a forward round trip at most (the CLI
/// usually answers one or two; the rest are dropped unchecked).
pub const MAX_ROUND_TRIPS: usize = 4;

/// The inverse round trip (M5-04, [`domain::synctex::holds_point`]): each
/// candidate of `synctex edit` at `page`:`x`:`y` is kept only if `synctex
/// view` of its line (under the name TeX recorded) gives a box on that page
/// holding the point; at most [`MAX_ROUND_TRIPS`] are checked, in order. A
/// name that can't be given to the CLI drops its candidate; a failing CLI
/// fails the request. None kept: an empty list (no jump).
pub async fn confirm_inverse(
    runner: &dyn SyncTexRunner,
    tool: &Path,
    files: &LocatedArtifact,
    candidates: Vec<(domain::synctex::SyncLocation, String)>,
    page: u32,
    x: f64,
    y: f64,
) -> Result<Vec<domain::synctex::SyncLocation>, SyncError> {
    let mut kept = Vec::new();
    for (location, input) in candidates.into_iter().take(MAX_ROUND_TRIPS) {
        let args = match view_args(location.line, Path::new(&input), &files.pdf) {
            Ok(a) => a,
            Err(SyncError::UnsafePath(_)) => continue,
            Err(e) => return Err(e),
        };
        let out = runner.run(spec(tool, args, &files.dir)).await?;
        let text = domain::synctex::whole_lines(&out.stdout, out.truncated);
        let boxes = domain::synctex::forward_boxes(&domain::synctex::parse_view(text).records);
        if domain::synctex::holds_point(&boxes, page, x, y) {
            kept.push(location);
        }
    }
    Ok(kept)
}

/// The names TeX recorded for one Project path (usually one; two when the
/// file was `\input` under two spellings), at most [`MAX_SPELLINGS`]. Empty:
/// TeX never read that file, so there is nothing to find.
pub fn spellings(inputs: &[String], paths: &ProjectPaths, path: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for i in inputs {
        if !out.contains(i) && paths.project_path(i).as_deref() == Some(path) {
            out.push(i.clone());
            if out.len() == MAX_SPELLINGS {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers `synctex view` per `-i` token with canned output; counts calls.
    struct FakeView {
        answers: Vec<(&'static str, String)>,
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl SyncTexRunner for FakeView {
        fn run(&self, spec: ProcessSpec) -> BoxFuture<'_, Result<SyncTexOutput, SyncError>> {
            let token = spec.args[2].to_string_lossy().into_owned();
            self.calls.lock().unwrap().push(token.clone());
            let out = self
                .answers
                .iter()
                .find(|(t, _)| token == *t)
                .map(|(_, o)| o.clone())
                .unwrap_or_else(|| "SyncTeX result begin\nSyncTeX result end\n".into());
            Box::pin(async move {
                Ok(SyncTexOutput {
                    stdout: out,
                    truncated: false,
                })
            })
        }
    }

    /// The fake's futures are ready at once: poll once.
    fn ready<T>(f: impl std::future::Future<Output = T>) -> T {
        let mut f = std::pin::pin!(f);
        match f
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(v) => v,
            std::task::Poll::Pending => panic!("the fake runner never waits"),
        }
    }

    fn view(page: u32, h: f64, v: f64, w: f64, hh: f64) -> String {
        format!(
            "SyncTeX result begin\nOutput:/a/main.pdf\nPage:{page}\nx:{h}\ny:{v}\nh:{h}\nv:{v}\nW:{w}\nH:{hh}\nbefore:\noffset:0\nmiddle:\nafter:\nSyncTeX result end\n"
        )
    }

    fn loc(path: &str, line: u32) -> domain::synctex::SyncLocation {
        domain::synctex::SyncLocation {
            path: path.into(),
            line,
            column: None,
        }
    }

    #[test]
    fn the_inverse_round_trip_keeps_only_lines_whose_box_holds_the_point() {
        let files = LocatedArtifact {
            dir: "/c/projects/p/artifacts/b".into(),
            pdf: "/c/projects/p/artifacts/b/main.pdf".into(),
        };
        // multi-file: a point on "Equation" of method.tex line 9 (page 1, y 448)
        // answered main.tex line 9 (`\title`, typeset at the top of page 1).
        let runner = FakeView {
            answers: vec![
                ("9:0:/s/src/main.tex", view(1, 210.0, 118.0, 175.0, 17.2)),
                (
                    "9:0:/s/src/./chapters/method.tex",
                    view(1, 133.8, 453.0, 343.7, 10.0),
                ),
                (
                    "4:0:/s/src/./chapters/intro.tex",
                    view(2, 133.8, 453.0, 343.7, 10.0),
                ),
            ],
            calls: Default::default(),
        };
        let tool = Path::new("/tex/synctex");
        let c = |p: &str, l: u32, input: &str| (loc(p, l), input.to_owned());
        // The wrong answer alone: nothing (no jump).
        let kept = ready(confirm_inverse(
            &runner,
            tool,
            &files,
            vec![c("main.tex", 9, "/s/src/main.tex")],
            1,
            140.0,
            448.0,
        ))
        .unwrap();
        assert_eq!(kept, vec![]);
        // With the right one too: only it; a box on another page doesn't hold the point.
        let kept = ready(confirm_inverse(
            &runner,
            tool,
            &files,
            vec![
                c("main.tex", 9, "/s/src/main.tex"),
                c("chapters/method.tex", 9, "/s/src/./chapters/method.tex"),
                c("chapters/intro.tex", 4, "/s/src/./chapters/intro.tex"),
            ],
            1,
            140.0,
            448.0,
        ))
        .unwrap();
        assert_eq!(kept, vec![loc("chapters/method.tex", 9)]);
        // Tolerance: 2 pt left/right/above (box x 133.8..477.5, y 443..453); below the
        // baseline max(4 pt, H/2 = 5 pt) for descenders.
        for (x, y, ok) in [
            (131.9, 448.0, true),
            (131.7, 448.0, false),
            (479.4, 448.0, true),
            (479.6, 448.0, false),
            (140.0, 441.1, true),
            (140.0, 440.9, false),
            (140.0, 457.9, true),
            (140.0, 458.1, false),
        ] {
            let kept = ready(confirm_inverse(
                &runner,
                tool,
                &files,
                vec![c("chapters/method.tex", 9, "/s/src/./chapters/method.tex")],
                1,
                x,
                y,
            ))
            .unwrap();
            assert_eq!(kept.len() == 1, ok, "({x}, {y})");
        }
        // Bounded: at most MAX_ROUND_TRIPS calls; an unsafe name is dropped without a call.
        runner.calls.lock().unwrap().clear();
        let many: Vec<_> = (1..=10)
            .map(|l| c("chapters/method.tex", l, "/s/src/./chapters/method.tex"))
            .chain([c("x.tex", 1, "/s/src/$x.tex")])
            .collect();
        let _ = ready(confirm_inverse(
            &runner, tool, &files, many, 1, 140.0, 448.0,
        ))
        .unwrap();
        assert_eq!(runner.calls.lock().unwrap().len(), MAX_ROUND_TRIPS);
        runner.calls.lock().unwrap().clear();
        let kept = ready(confirm_inverse(
            &runner,
            tool,
            &files,
            vec![c("x.tex", 1, "/s/src/$x.tex")],
            1,
            140.0,
            448.0,
        ))
        .unwrap();
        assert!(kept.is_empty());
        assert!(runner.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_argv_shape_is_fixed_and_no_token_is_an_option() {
        let pdf = Path::new("/c/projects/p/artifacts/b/main.pdf");
        let a = view_args(12, Path::new("/c/main/k/src/./cap/x y.tex"), pdf).unwrap();
        assert_eq!(
            a,
            [
                "view",
                "-i",
                "12:0:/c/main/k/src/./cap/x y.tex",
                "-o",
                pdf.to_str().unwrap()
            ]
            .map(OsString::from)
        );
        let e = edit_args(2, -3.25, 100.0, pdf).unwrap();
        assert_eq!(
            e,
            [
                "edit",
                "-o",
                "2:-3.250:100.000:/c/projects/p/artifacts/b/main.pdf"
            ]
            .map(OsString::from)
        );
        // Only the subcommand and the two fixed flags start with `-`; the
        // values carried from the renderer sit inside a token starting with a digit.
        for args in [&a, &e] {
            let dashed: Vec<_> = args
                .iter()
                .filter(|t| t.to_string_lossy().starts_with('-'))
                .collect();
            assert!(dashed.iter().all(|t| *t == "-i" || *t == "-o"), "{args:?}");
        }
        assert!(
            a[2].to_string_lossy()
                .starts_with(|c: char| c.is_ascii_digit())
        );
        assert!(
            e[2].to_string_lossy()
                .starts_with(|c: char| c.is_ascii_digit())
        );
    }

    #[test]
    fn unsafe_paths_never_reach_the_cli() {
        let pdf = Path::new("/a/main.pdf");
        assert_eq!(
            view_args(1, Path::new("-x/a.tex"), pdf),
            Err(SyncError::UnsafePath(UnsafePath::Relative))
        );
        assert_eq!(
            view_args(1, Path::new("a.tex"), pdf),
            Err(SyncError::UnsafePath(UnsafePath::Relative))
        );
        for (p, c) in [
            ("/a/`touch x`.tex", '`'),
            ("/a/$HOME.tex", '$'),
            ("/a/q\".tex", '"'),
            ("/a/b\\c.tex", '\\'),
            ("/a/new\nline.tex", '\n'),
        ] {
            assert_eq!(
                view_args(1, Path::new(p), pdf),
                Err(SyncError::UnsafePath(UnsafePath::Character(c))),
                "{p}"
            );
            // The PDF lives in the app cache: a refused cache path says so.
            assert_eq!(
                edit_args(1, 0.0, 0.0, Path::new(p)),
                Err(SyncError::UnsafeCachePath(UnsafePath::Character(c)))
            );
            assert_eq!(
                view_args(1, Path::new(p), Path::new(p)),
                Err(SyncError::UnsafeCachePath(UnsafePath::Character(c))),
                "the cache is reported before the Project file name"
            );
        }
        assert!(view_args(1, Path::new("/Mi Proyecto ñ/capítulos/sección.tex"), pdf).is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bad = Path::new(std::ffi::OsStr::from_bytes(b"/a/\xff.tex"));
            assert_eq!(
                view_args(1, bad, pdf),
                Err(SyncError::UnsafePath(UnsafePath::NotUtf8))
            );
        }
    }

    #[test]
    fn the_spec_has_no_environment_and_bounded_limits() {
        let s = spec(
            Path::new("/Library/TeX/texbin/synctex"),
            vec!["edit".into()],
            Path::new("/c/artifacts/b"),
        );
        assert!(s.env.is_empty(), "nothing inherited, not even PATH");
        assert_eq!(s.cwd, Path::new("/c/artifacts/b"));
        assert_eq!(s.timeout, TIMEOUT);
        assert_eq!(s.max_output_bytes, MAX_OUTPUT_BYTES);
    }

    #[test]
    fn renderer_numbers_are_range_checked() {
        assert!(check_index("line", 0).is_err());
        assert!(check_index("line", MAX_INDEX + 1).is_err());
        assert_eq!(check_index("page", 1), Ok(1));
        for bad in [f64::NAN, f64::INFINITY, -f64::INFINITY, 2e6, -2e6] {
            assert!(check_coordinate("x", bad).is_err(), "{bad}");
        }
        assert_eq!(check_coordinate("y", -12.5), Ok(-12.5));
    }

    struct Disk(
        Vec<crate::ports::ManifestEntry>,
        std::sync::atomic::AtomicUsize,
    );
    impl ProjectScanner for Disk {
        fn entries(
            &self,
            _: &domain::ids::ProjectId,
            _: &Path,
        ) -> Result<Vec<crate::ports::ManifestEntry>, AppErrorKind> {
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.0.clone())
        }
    }

    fn entry(path: &str, sha: &str) -> crate::ports::ManifestEntry {
        crate::ports::ManifestEntry {
            path: path.into(),
            sha256: sha.into(),
        }
    }

    #[test]
    fn the_stale_guard_compares_each_file_with_one_scan() {
        let project =
            domain::ids::ProjectId::parse("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d").unwrap();
        let manifest = BuildManifest {
            build_id: "b".into(),
            project_id: project.clone(),
            root_tex: "main.tex".into(),
            engine: domain::magic::Engine::Pdflatex,
            shell_escape: domain::trust::ShellEscape::Off,
            entries: vec![
                entry("main.tex", "a"),
                entry("ch/1.tex", "b"),
                entry("ch/2.tex", "c"),
                entry("capi\u{301}tulos/3.tex", "d"),
            ],
            main_key: "k".into(),
            snapshot_root_key: "main/k/src".into(),
            output_root_key: "main/k/src/_latex-editor-out".into(),
            tools: crate::ports::ToolVersions::default(),
        };
        let a = ArtifactRecord {
            id: "a".into(),
            project_id: project,
            build_id: "b".into(),
            root_tex: "main.tex".into(),
            pdf_key: "artifacts/b/main.pdf".into(),
            synctex_key: Some("artifacts/b/main.synctex.gz".into()),
            pdf_sha256: "p".into(),
            byte_length: 1,
            viewer_validated: true,
            created_at: "t".into(),
            build_status: domain::build::Status::Succeeded,
        };
        // main.tex unchanged, ch/1.tex changed, ch/2.tex deleted, new.tex
        // added, the NFD folder renamed to its NFC spelling (same bytes).
        let disk = Disk(
            vec![
                entry("main.tex", "a"),
                entry("ch/1.tex", "x"),
                entry("new.tex", "n"),
                entry("cap\u{ed}tulos/3.tex", "d"),
            ],
            Default::default(),
        );
        let root = Path::new("/p");
        let v = freshness_of(
            &disk,
            &a,
            root,
            &manifest,
            &[
                "main.tex",
                "ch/1.tex",
                "ch/2.tex",
                "new.tex",
                "capi\u{301}tulos/3.tex",
            ],
        )
        .unwrap();
        assert_eq!(
            v,
            [
                Freshness::Fresh,
                Freshness::DiskChanged,
                Freshness::Deleted,
                Freshness::NotInBuild,
                // Renamed: the compiled name is gone, never Fresh.
                Freshness::Deleted,
            ]
        );
        assert_eq!(
            disk.1.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one scan"
        );
        assert_eq!(check_fresh(&disk, &a, root, &manifest, "main.tex"), Ok(()));
        assert_eq!(
            check_fresh(&disk, &a, root, &manifest, "ch/1.tex"),
            Err(SyncError::Stale {
                path: "ch/1.tex".into(),
                reason: Freshness::DiskChanged
            })
        );
        // Not in the Build: refused without scanning the Project Folder.
        let before = disk.1.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            check_fresh(&disk, &a, root, &manifest, "new.tex"),
            Err(SyncError::Stale {
                path: "new.tex".into(),
                reason: Freshness::NotInBuild
            })
        );
        assert_eq!(disk.1.load(std::sync::atomic::Ordering::SeqCst), before);
    }

    #[test]
    fn spellings_are_the_recorded_names_of_one_file() {
        let paths = ProjectPaths::new(
            vec!["/s/src".into()],
            ["thesis/main.tex", "shared/m.tex", "thesis/ch/a.tex"].map(String::from),
        );
        let inputs: Vec<String> = [
            "/s/src/thesis/./main.tex",
            "/usr/local/texlive/2026/texmf-dist/tex/latex/base/article.cls",
            "/s/src/thesis/../shared/m.tex",
            "/s/src/thesis/_latex-editor-out/main.aux",
            "/s/src/thesis/./ch/a.tex",
            "/s/src/thesis/../shared/m.tex",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            spellings(&inputs, &paths, "shared/m.tex"),
            ["/s/src/thesis/../shared/m.tex"]
        );
        assert_eq!(
            spellings(&inputs, &paths, "thesis/main.tex"),
            ["/s/src/thesis/./main.tex"]
        );
        assert!(spellings(&inputs, &paths, "refs.bib").is_empty());
    }
}
