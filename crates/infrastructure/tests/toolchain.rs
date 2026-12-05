//! Toolchain detection through the real supervisor against the `missing-tool`
//! fixture (and the installed TeX Live when present).

use application::toolchain::{detect, probe};
use domain::toolchain::ToolState;
use infrastructure::process::Supervisor;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/missing-tool/texbin")
}

#[tokio::test]
async fn ready_missing_and_invalid() {
    let r = detect(&Supervisor, &fixture()).await;
    let get = |t: &str| r.iter().find(|(n, _)| *n == t).unwrap().1.clone();
    assert!(matches!(get("latexmk"), ToolState::Ready { .. }));
    assert!(matches!(get("pdflatex"), ToolState::Ready { .. }));
    assert_eq!(get("xelatex"), ToolState::Missing);
    assert!(
        matches!(get("biber"), ToolState::Invalid { reason } if reason.contains("lipo")),
        "present but failing"
    );
    assert!(
        matches!(get("bibtex"), ToolState::Invalid { reason } if reason.contains("cannot run")),
        "not executable"
    );
    let slow = probe(
        &Supervisor,
        &fixture(),
        "slowtex",
        "--version",
        Duration::from_secs(1),
    )
    .await;
    assert!(
        matches!(&slow, ToolState::Invalid { reason } if reason.contains("no answer")),
        "{slow:?}"
    );
}

#[tokio::test]
async fn installed_tex_live() {
    let dir = Path::new("/Library/TeX/texbin");
    if !dir.exists() {
        return;
    }
    for (tool, state) in detect(&Supervisor, dir).await {
        println!("PROBE {tool}: {state:?}");
        if tool == "pdflatex" || tool == "latexmk" {
            assert!(matches!(state, ToolState::Ready { .. }));
        }
    }
}
