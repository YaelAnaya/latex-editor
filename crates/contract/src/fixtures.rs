//! Contract fixtures: Rust serializes one value of each DTO; the TypeScript tests
//! parse the same JSON with the frontend validators. Written next to the generated types.

use crate::COMMANDS;
use crate::artifact::{
    ARTIFACT_CANDIDATE_EVENT, ARTIFACT_READY_EVENT, Artifact, ArtifactAck, ArtifactGetInput,
    ArtifactReadInput, ArtifactStatus, ArtifactStatusInput, ArtifactVerdict, ExportResult,
};
use crate::build::{
    ActiveBuild, BuildCancelInput, BuildDisposition, BuildRequest, BuildRequestOutcome,
    BuildResult, BuildResultStatus, BuildStateKind, BuildStatus, BuildTrigger, Engine,
    ProjectSettings, ProjectSettingsPatch, ProjectUpdateSettings,
};
use crate::diagnostics::{
    BuildDiagnostics, CompiledFile, Diagnostic, DiagnosticSeverity, DiagnosticSource,
    LocationAccuracy, SourceLocation, TextRange,
};
use crate::documents::{
    ConvertUtf8Input, DocumentSnapshot, DocumentVersion, Eol, ReadOnlyReason, SaveInput,
    SaveOutcome, SaveResult,
};
use crate::error::{AppError, DetailValue, ErrorCode};
use crate::event::{BuildLogsInput, EventEnvelope, LogChunk, LogCursor, LogStream};
use crate::files::{
    DeletePreview, FileEntry, FileKind, FsChange, FsChangeKind, FsChanged, FsCreateInput,
    FsDeleteInput, FsPathInput, FsRenameInput, NewEntryKind,
};
use crate::lsp::{LspConnection, LspStateKind, LspStatus};
use crate::session::{
    Activity, DraftAck, DraftDiscard, DraftPut, FitMode, Position, RecoveryDraft, SessionLayout,
    SessionState, SessionTab, ViewerPosition, ViewerState, ViewerStatePut, ViewerZoom,
};
use crate::settings::{LanguagePreference, Settings, SettingsPatch, ThemePreference};
use crate::sync::{PageBoxes, SyncBox, SyncForwardInput, SyncInverseInput, SyncLocation};
use crate::system::{AppInfo, CspViolation, OpenUrlInput};
use crate::toolchain::{
    TexbinSource, ToolStateKind, ToolStatus, ToolchainReport, ToolchainSetPath,
};
use crate::trust::{Capabilities, ProjectSetTrust, ShellEscapeMode, TrustChange};
use crate::workspace::{
    CreateProjectInput, ProjectSummary, SetMainDocumentInput, TemplateLanguage, WorkspaceState,
};
use std::path::PathBuf;

fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src/shared/ipc/generated")
}

#[test]
fn round_trips_and_writes_fixtures() {
    let error = AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
        .detail("field", DetailValue::Text("editorFontSize".into()))
        .detail("max", DetailValue::Number(24.0))
        .detail("clamped", DetailValue::Flag(false));
    let settings = Settings {
        theme: ThemePreference::Dark,
        language: LanguagePreference::Es,
        editor_font_size: 16,
    };
    let patch = SettingsPatch {
        theme: Some(ThemePreference::Light),
        ..Default::default()
    };
    let info = AppInfo {
        name: "LaTeX Editor".into(),
        identifier: "io.github.yaelanaya.latex-editor".into(),
        version: "0.1.0".into(),
    };
    let event = EventEnvelope {
        project_id: Some("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into()),
        workspace_generation: 1,
        sequence: 7,
        emitted_at: "2026-12-05T10:00:00Z".into(),
        payload: LogChunk {
            stream: LogStream::Stdout,
            offset: 0,
            end: 14,
            text: "This is pdfTeX".into(),
            truncated: false,
        },
    };

    let building = BuildStatus {
        state: BuildStateKind::Running,
        active: Some(ActiveBuild {
            build_id: "8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f".into(),
            trigger: BuildTrigger::Manual,
            main_document: "tesis.tex".into(),
            engine: Engine::Xelatex,
        }),
        pending: Some(BuildTrigger::Auto),
        last: Some(BuildResult {
            build_id: "11111111-1b2a-4c5d-8e9f-0a1b2c3d4e5f".into(),
            trigger: BuildTrigger::Auto,
            main_document: "tesis.tex".into(),
            engine: Engine::Pdflatex,
            status: BuildResultStatus::Failed,
            error_code: Some("TOOL_FAILED".into()),
            failed_tool: Some("biber".into()),
        }),
        available: true,
    };
    assert!(
        serde_json::from_str::<ProjectSettingsPatch>(r#"{"engine": "tectonic"}"#).is_err(),
        "the engine allowlist is closed"
    );
    assert!(
        serde_json::from_str::<ProjectSettingsPatch>(r#"{"shellEscape": "restricted"}"#).is_err(),
        "shell-escape goes through project_set_trust"
    );
    assert!(
        serde_json::from_str::<ProjectSettingsPatch>(r#"{"debounceMs": -1}"#).is_err(),
        "negative numbers are rejected"
    );

    let last_good = Artifact {
        id: "a1".into(),
        build_id: "11111111-1b2a-4c5d-8e9f-0a1b2c3d4e5f".into(),
        main_document: "tesis.tex".into(),
        byte_length: 48_213,
        has_sync_tex: true,
        viewer_validated: true,
        stale: true,
        built_at: "2026-12-06T09:58:00Z".into(),
    };
    let candidate = Artifact {
        id: "a2".into(),
        build_id: "8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f".into(),
        byte_length: 48_377,
        has_sync_tex: false,
        viewer_validated: false,
        stale: false,
        built_at: "2026-12-06T10:00:00Z".into(),
        ..last_good.clone()
    };
    assert!(
        serde_json::from_str::<ArtifactAck>(
            r#"{"projectId": "p", "artifactId": "a", "verdict": "promote"}"#
        )
        .is_err(),
        "the verdict is valid or invalid"
    );
    assert!(
        serde_json::from_str::<SyncForwardInput>(
            r#"{"projectId": "p", "artifactId": "a", "path": "a.tex", "line": 1, "hash": "ab"}"#
        )
        .is_err(),
        "no buffer or file hash crosses IPC"
    );
    assert!(
        serde_json::from_str::<SyncForwardInput>(
            r#"{"projectId": "p", "artifactId": "a", "path": "a.tex", "line": -1}"#
        )
        .is_err(),
        "lines are unsigned"
    );
    assert_eq!(
        serde_json::to_value(SyncForwardInput {
            project_id: "p".into(),
            artifact_id: "a".into(),
            path: "a.tex".into(),
            line: 1,
            column: None,
        })
        .unwrap(),
        serde_json::json!({ "projectId": "p", "artifactId": "a", "path": "a.tex", "line": 1 }),
        "an absent column is omitted"
    );
    assert!(
        serde_json::from_str::<SyncInverseInput>(
            r#"{"projectId": "p", "artifactId": "a", "page": 1, "x": 1, "y": 2, "buffers": {}}"#
        )
        .is_err()
    );

    // Round trips: what Rust writes, Rust reads back unchanged.
    let json = serde_json::to_value(&error).unwrap();
    assert_eq!(
        serde_json::from_value::<AppError>(json.clone()).unwrap(),
        error
    );
    assert_eq!(json["code"], "INVALID_ARGUMENT");
    assert_eq!(json["messageKey"], "error.invalidArgument");
    assert_eq!(
        serde_json::to_value(patch).unwrap(),
        serde_json::json!({ "theme": "light" }),
        "absent fields are omitted"
    );
    assert!(
        serde_json::from_str::<SettingsPatch>(r#"{"fontSize": 12}"#).is_err(),
        "unknown fields are rejected"
    );
    assert!(
        serde_json::from_str::<SettingsPatch>(r#"{"theme": "neon"}"#).is_err(),
        "enums are closed"
    );

    // M5-02: the viewer state per Main Document; zoom is a fit mode or a scale.
    let viewer = ViewerState {
        viewers: [
            (
                "capítulos/tesis.tex".to_owned(),
                ViewerPosition {
                    page: 3,
                    offset: 0.4,
                    zoom: ViewerZoom::Fit(FitMode::FitWidth),
                },
            ),
            (
                "main.tex".to_owned(),
                ViewerPosition {
                    page: 1,
                    offset: 0.0,
                    zoom: ViewerZoom::Scale(1.5),
                },
            ),
        ]
        .into_iter()
        .collect(),
    };
    let viewer_json = serde_json::to_value(&viewer).unwrap();
    assert_eq!(
        serde_json::from_value::<ViewerState>(viewer_json.clone()).unwrap(),
        viewer
    );
    assert_eq!(
        viewer_json["viewers"]["capítulos/tesis.tex"]["zoom"],
        "fitWidth"
    );
    assert_eq!(viewer_json["viewers"]["main.tex"]["zoom"], 1.5);
    assert_eq!(
        serde_json::from_str::<ViewerZoom>(r#""fitPage""#).unwrap(),
        ViewerZoom::Fit(FitMode::FitPage)
    );
    for bad in [
        r#"{"page": 1, "offset": 0, "zoom": "fitHeight"}"#,
        r#"{"page": 1, "offset": 0, "zoom": null}"#,
        r#"{"page": -1, "offset": 0, "zoom": 1}"#,
        r#"{"page": 1, "offset": 0, "zoom": 1, "rotation": 90}"#,
    ] {
        assert!(
            serde_json::from_str::<ViewerPosition>(bad).is_err(),
            "{bad}"
        );
    }
    let viewer_put = ViewerStatePut {
        project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(),
        viewers: viewer.viewers.clone(),
    };
    assert_eq!(
        serde_json::from_value::<ViewerStatePut>(serde_json::to_value(&viewer_put).unwrap())
            .unwrap(),
        viewer_put
    );
    let export = ExportResult {
        path: "/Users/me/Documents/Reporte ñ 2026.pdf".into(),
    };
    assert_eq!(
        serde_json::from_value::<ExportResult>(serde_json::to_value(&export).unwrap()).unwrap(),
        export
    );
    assert!(
        serde_json::from_str::<ArtifactGetInput>(
            r#"{"projectId": "p", "artifactId": "a", "path": "/tmp/x.pdf"}"#
        )
        .is_err(),
        "the export destination never comes from the renderer"
    );
    let open_url = OpenUrlInput {
        url: "https://example.com/a?b=c#d".into(),
    };
    assert_eq!(
        serde_json::from_value::<OpenUrlInput>(serde_json::to_value(&open_url).unwrap()).unwrap(),
        open_url
    );

    let fixtures = serde_json::json!({
        "commands": COMMANDS,
        "events": { "fsChanged": crate::files::FS_CHANGED_EVENT, "closeRequested": crate::session::CLOSE_REQUESTED_EVENT, "lspState": crate::lsp::LSP_STATE_EVENT, "buildState": crate::build::BUILD_STATE_EVENT },
        "appError": error,
        "appInfo": info,
        "settings": settings,
        "settingsPatch": patch,
        "logEvent": event,
        // M4-04: Build diagnostics (located and unlocated) and the log cursor.
        "diagnosticsEventName": crate::diagnostics::DIAGNOSTICS_EVENT,
        "buildDiagnosticsEvent": EventEnvelope {
            project_id: Some("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into()),
            workspace_generation: 2,
            sequence: 0,
            emitted_at: "2026-12-06T10:00:00Z".into(),
            payload: BuildDiagnostics {
                build_id: "8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f".into(),
                status: BuildResultStatus::Failed,
                error_code: Some("TOOL_FAILED".into()),
                failed_tool: None,
                diagnostics: vec![
                    Diagnostic {
                        id: "build-8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f-0".into(),
                        source: DiagnosticSource::Build,
                        severity: DiagnosticSeverity::Error,
                        message: "Undefined control sequence.\nl.3 \\foo".into(),
                        code: None,
                        location: Some(SourceLocation { path: "capítulos/roto.tex".into(), range: TextRange { start: Position { line: 2, character: 0 }, end: Position { line: 2, character: 0 } } }),
                        build_id: Some("8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f".into()),
                        accuracy: Some(LocationAccuracy::Exact),
                        stale: false,
                    },
                    Diagnostic {
                        id: "build-8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f-1".into(),
                        source: DiagnosticSource::Build,
                        severity: DiagnosticSeverity::Error,
                        message: "LaTeX Error: File `x.tex' not found.".into(),
                        code: None,
                        location: None,
                        build_id: Some("8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f".into()),
                        accuracy: None,
                        stale: false,
                    },
                ],
                compiled: vec![CompiledFile { path: "capítulos/roto.tex".into(), sha256: "ab".repeat(32) }],
            },
        },
        "buildLogsInput": BuildLogsInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), build_id: "8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f".into(), cursor: Some(LogCursor { stdout: 4096, stderr: 12 }) },
        "toolchainReport": ToolchainReport {
            texbin_dir: Some("/Library/TeX/texbin".into()),
            source: TexbinSource::Default,
            tools: vec![
                ToolStatus { name: "pdflatex".into(), state: ToolStateKind::Ready, version: Some("pdfTeX 3.14".into()), reason: None },
                ToolStatus { name: "xelatex".into(), state: ToolStateKind::Missing, version: None, reason: None },
                ToolStatus { name: "biber".into(), state: ToolStateKind::Invalid, version: None, reason: Some("exit 255".into()) },
            ],
        },
        "capabilities": Capabilities { build: true, git: true, shell_escape: Some(ShellEscapeMode::Restricted), texlab_path: true },
        // M4-05: Artifact candidate, Last Good Artifact and the PDF commands.
        "artifact": {
            "events": { "candidate": ARTIFACT_CANDIDATE_EVENT, "ready": ARTIFACT_READY_EVENT },
            "candidateEvent": EventEnvelope {
                project_id: Some("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into()),
                workspace_generation: 2,
                sequence: 0,
                emitted_at: "2026-12-06T10:00:00Z".into(),
                payload: candidate.clone(),
            },
            "status": ArtifactStatus { main_document: Some("tesis.tex".into()), last_good: Some(last_good), candidate: Some(candidate) },
            "statusEmpty": ArtifactStatus { main_document: None, last_good: None, candidate: None },
            "statusInput": ArtifactStatusInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), main_document: None },
            "getInput": ArtifactGetInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), artifact_id: "a2".into() },
            "readInput": ArtifactReadInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), artifact_id: "a2".into(), begin: 0, end: 65536 },
            "ack": ArtifactAck { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), artifact_id: "a2".into(), verdict: ArtifactVerdict::Invalid },
        },
        // M5-03: SyncTeX forward/inverse and page boxes (SyncTeX space, D6).
        "sync": {
            "forwardInput": SyncForwardInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), artifact_id: "a2".into(), path: "capítulos/sección.tex".into(), line: 4, column: None },
            "forwardInputColumn": SyncForwardInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), artifact_id: "a2".into(), path: "main.tex".into(), line: 8, column: Some(3) },
            "boxes": [
                SyncBox { page: 1, x: 70.866135, y: 763.962316, width: 453.543304, height: 8.855677 },
                SyncBox { page: 2, x: 70.866135, y: 73.910276, width: 453.543304, height: 0.0 },
            ],
            "inverseInput": SyncInverseInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), artifact_id: "a2".into(), page: 1, x: 297.637, y: 362.856 },
            "locations": [
                SyncLocation { path: "capítulos/sección.tex".into(), line: 4, column: None },
                SyncLocation { path: "main.tex".into(), line: 12, column: Some(7) },
            ],
            "pageBoxesInput": ArtifactGetInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), artifact_id: "a2".into() },
            "pageBoxes": [
                PageBoxes { media: [0.0, 0.0, 595.276, 841.89], crop: [40.0, 60.0, 530.0, 800.0], rotate: 90 },
                PageBoxes { media: [0.0, 0.0, 612.0, 792.0], crop: [0.0, 0.0, 612.0, 792.0], rotate: 0 },
            ],
            "staleError": AppError::new(ErrorCode::StaleVersion, "sync.stale")
                .detail("path", DetailValue::Text("chapters/method.tex".into()))
                .detail("reason", DetailValue::Text("diskChanged".into())),
            "notInBuildError": AppError::new(ErrorCode::StaleVersion, "sync.notInBuild")
                .detail("path", DetailValue::Text("chapters/new.tex".into()))
                .detail("reason", DetailValue::Text("notInBuild".into())),
            "unavailableError": AppError::new(ErrorCode::SyncUnavailable, "sync.noFile"),
            "toolMissingError": AppError::new(ErrorCode::ToolMissing, "sync.toolMissing")
                .detail("tool", DetailValue::Text("synctex".into())),
        },
        // M5-02: export, the persisted viewer state and external links.
        "export": {
            "input": ArtifactGetInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), artifact_id: "a1".into() },
            "result": export,
            "notLastGoodError": AppError::new(ErrorCode::Conflict, "artifact.notLastGood"),
            "extensionError": AppError::new(ErrorCode::InvalidArgument, "artifact.exportExtension"),
            "deniedError": AppError::new(ErrorCode::PathDenied, "artifact.exportDenied"),
            "failedError": AppError::new(ErrorCode::IoError, "artifact.exportFailed")
                .detail("reason", DetailValue::Text("hashMismatch".into())),
        },
        "viewer": {
            "state": viewer,
            "stateEmpty": ViewerState::default(),
            "put": viewer_put,
        },
        "openUrl": {
            "input": open_url,
            "notAllowedError": AppError::new(ErrorCode::InvalidArgument, "link.notAllowed"),
        },
        "workspaceState": WorkspaceState {
            project: ProjectSummary { id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), display_name: "Tésis".into(), root_path: "/Users/me/Tésis".into(), last_opened_at: "2026-12-05T10:00:00Z".into(), trusted: false, missing: false, recovery_drafts: 2 },
            main_document: None,
            candidates: vec!["slides.tex".into(), "thesis.tex".into()],
            trust_prompt: true,
            capabilities: Capabilities { build: false, git: false, shell_escape: None, texlab_path: false },
            settings: ProjectSettings { engine: Engine::Pdflatex, auto_build: true, auto_save: false, debounce_ms: 800, timeout_seconds: 120 },
        },
        "fileEntries": [
            FileEntry { name: "capítulos".into(), path: "capítulos".into(), kind: FileKind::Dir },
            FileEntry { name: "main.tex".into(), path: "main.tex".into(), kind: FileKind::File },
            FileEntry { name: "link".into(), path: "link".into(), kind: FileKind::Symlink },
        ],
        "deletePreview": DeletePreview { paths: vec!["capítulos".into(), "capítulos/intro.tex".into()], total: 2 },
        "documentSnapshots": [
            DocumentSnapshot { path: "main.tex".into(), text: "\\documentclass{article}\r\n".into(), disk_hash: "ab".repeat(32), eol: Eol::Crlf, bom: true, encoding: "UTF-8".into(), read_only: None },
            DocumentSnapshot { path: "old.tex".into(), text: "Canción\n".into(), disk_hash: "cd".repeat(32), eol: Eol::Lf, bom: false, encoding: "windows-1252".into(), read_only: Some(ReadOnlyReason::NonUtf8) },
        ],
        "saveOutcomes": [
            SaveOutcome { path: "main.tex".into(), result: Some(SaveResult { path: "main.tex".into(), disk_hash: "ef".repeat(32), buffer: DocumentVersion { generation: "g1".into(), version: 3 }, eol: Eol::Crlf, eol_normalized: true }), error: None },
            SaveOutcome { path: "intro.tex".into(), result: None, error: Some(AppError::new(ErrorCode::Conflict, "error.fileChanged")) },
        ],
        "fsChangedEvent": EventEnvelope {
            project_id: Some("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into()),
            workspace_generation: 2,
            sequence: 0,
            emitted_at: "2026-12-05T10:00:00Z".into(),
            payload: FsChanged {
                rescan: false,
                changes: vec![
                    FsChange { path: "capítulos/intro.tex".into(), kind: FsChangeKind::File, disk_hash: Some("ab".repeat(32)) },
                    FsChange { path: "old.tex".into(), kind: FsChangeKind::Removed, disk_hash: None },
                    FsChange { path: "figuras".into(), kind: FsChangeKind::Dir, disk_hash: None },
                ],
            },
        },
        "sessionState": SessionState {
            project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(),
            active_path: Some("capítulos/intro.tex".into()),
            layout: SessionLayout { sidebar_visible: true, pdf_visible: false, bottom_visible: true, activity: Activity::Outline },
            tabs: vec![
                SessionTab { path: "main.tex".into(), cursor: Position { line: 3, character: 7 }, anchor: None, scroll_top: 0.0 },
                SessionTab { path: "capítulos/intro.tex".into(), cursor: Position { line: 10, character: 0 }, anchor: Some(Position { line: 8, character: 2 }), scroll_top: 412.5 },
            ],
        },
        "draftPut": DraftPut { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), path: "main.tex".into(), text: "\\section{Intro}\n".into(), base_hash: Some("ab".repeat(32)), buffer: DocumentVersion { generation: "g1".into(), version: 4 }, eol: Eol::Lf, bom: false },
        "draftAck": DraftAck { path: "main.tex".into(), buffer: DocumentVersion { generation: "g1".into(), version: 4 }, stored: true },
        "draftDiscard": DraftDiscard { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), path: "main.tex".into(), saved: Some(DocumentVersion { generation: "g1".into(), version: 4 }) },
        "recoveryDrafts": [
            RecoveryDraft { path: "main.tex".into(), text: "edited\n".into(), base_hash: Some("ab".repeat(32)), eol: Eol::Crlf, bom: true, updated_at: "2026-12-05T10:00:00Z".into() },
            RecoveryDraft { path: "nuevo.tex".into(), text: "".into(), base_hash: None, eol: Eol::Lf, bom: false, updated_at: "2026-12-05T10:00:01Z".into() },
        ],
        "lspStateEvent": EventEnvelope {
            project_id: Some("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into()),
            workspace_generation: 2,
            sequence: 3,
            emitted_at: "2026-12-05T10:00:00Z".into(),
            payload: LspStatus { state: LspStateKind::Failed, reason: Some("lsp.missing".into()) },
        },
        "lspStatus": LspStatus { state: LspStateKind::Ready, reason: None },
        "lspConnection": LspConnection { root_uri: "file:///Users/me/T%C3%A9sis/".into() },
        "createProjectInput": CreateProjectInput { title: "Mi tesis".into(), language: TemplateLanguage::Es, bibliography: true, git: false },
        "buildRequest": BuildRequest { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), trigger: BuildTrigger::Manual, request_id: "r1".into(), active_path: Some("capítulos/intro.tex".into()), clean: Some(true) },
        "buildRequestOutcome": BuildRequestOutcome {
            request_id: "r1".into(),
            disposition: BuildDisposition::Queued,
            main_document: Some("tesis.tex".into()),
            main_document_changed: true,
            engine: Some(Engine::Xelatex),
            rejected_program: Some("sh -c x".into()),
            status: building.clone(),
        },
        "buildStateEvent": EventEnvelope {
            project_id: Some("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into()),
            workspace_generation: 2,
            sequence: 5,
            emitted_at: "2026-12-06T10:00:00Z".into(),
            payload: building,
        },
        "buildStatusIdle": BuildStatus { state: BuildStateKind::Idle, active: None, pending: None, last: None, available: false },
        "buildCancelInput": BuildCancelInput { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), build_id: None },
        "projectSettings": ProjectSettings { engine: Engine::Lualatex, auto_build: false, auto_save: true, debounce_ms: 3000, timeout_seconds: 30 },
        "projectUpdateSettings": ProjectUpdateSettings { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), patch: ProjectSettingsPatch { debounce_ms: Some(10), ..Default::default() } },
        "projectSetTrust": ProjectSetTrust { project_id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), change: TrustChange::EnableRestrictedShellEscape, confirmed: true },
    });
    let dir = out_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("fixtures.json"),
        serde_json::to_string_pretty(&fixtures).unwrap() + "\n",
    )
    .unwrap();
}

/// TRD §9: no command input may carry a free-form program, argument list,
/// environment or working directory. Checked on every command input DTO.
#[test]
fn command_inputs_have_no_process_fields() {
    let inputs = [
        serde_json::to_value(SettingsPatch {
            theme: Some(ThemePreference::Dark),
            language: Some(LanguagePreference::En),
            editor_font_size: Some(12),
        })
        .unwrap(),
        serde_json::to_value(CspViolation {
            directive: "d".into(),
            blocked: "b".into(),
            source: "s".into(),
        })
        .unwrap(),
        serde_json::to_value(ToolchainSetPath {
            path: Some("/x".into()),
        })
        .unwrap(),
        serde_json::to_value(ProjectSetTrust {
            project_id: "p".into(),
            change: TrustChange::Grant,
            confirmed: false,
        })
        .unwrap(),
        serde_json::to_value(CreateProjectInput {
            title: "t".into(),
            language: TemplateLanguage::En,
            bibliography: false,
            git: true,
        })
        .unwrap(),
        serde_json::to_value(SetMainDocumentInput {
            project_id: "p".into(),
            path: "main.tex".into(),
        })
        .unwrap(),
        serde_json::to_value(FsPathInput {
            project_id: "p".into(),
            path: "a.tex".into(),
        })
        .unwrap(),
        serde_json::to_value(FsCreateInput {
            project_id: "p".into(),
            path: "a.tex".into(),
            kind: NewEntryKind::File,
        })
        .unwrap(),
        serde_json::to_value(FsRenameInput {
            project_id: "p".into(),
            from: "a".into(),
            to: "b".into(),
        })
        .unwrap(),
        serde_json::to_value(FsDeleteInput {
            project_id: "p".into(),
            path: "a".into(),
            expected_entries: 1,
        })
        .unwrap(),
        serde_json::to_value(ConvertUtf8Input {
            project_id: "p".into(),
            path: "a".into(),
            expected_disk_hash: "h".into(),
        })
        .unwrap(),
        serde_json::to_value(SaveInput {
            project_id: "p".into(),
            path: "a".into(),
            text: "t".into(),
            expected_disk_hash: None,
            buffer: DocumentVersion {
                generation: "g".into(),
                version: 1,
            },
            eol: Eol::Lf,
            bom: false,
        })
        .unwrap(),
        serde_json::to_value(DraftPut {
            project_id: "p".into(),
            path: "a.tex".into(),
            text: String::new(),
            base_hash: None,
            buffer: DocumentVersion {
                generation: "g".into(),
                version: 1,
            },
            eol: Eol::Lf,
            bom: false,
        })
        .unwrap(),
        serde_json::to_value(DraftDiscard {
            project_id: "p".into(),
            path: "a.tex".into(),
            saved: None,
        })
        .unwrap(),
        serde_json::to_value(BuildRequest {
            project_id: "p".into(),
            trigger: BuildTrigger::Auto,
            request_id: "r".into(),
            active_path: Some("a.tex".into()),
            clean: None,
        })
        .unwrap(),
        serde_json::to_value(BuildLogsInput {
            project_id: "p".into(),
            build_id: "b".into(),
            cursor: Some(LogCursor::default()),
        })
        .unwrap(),
        serde_json::to_value(BuildCancelInput {
            project_id: "p".into(),
            build_id: Some("b".into()),
        })
        .unwrap(),
        serde_json::to_value(ProjectUpdateSettings {
            project_id: "p".into(),
            patch: ProjectSettingsPatch::default(),
        })
        .unwrap(),
        serde_json::to_value(ProjectSettingsPatch {
            engine: Some(Engine::Xelatex),
            auto_build: Some(true),
            auto_save: Some(true),
            debounce_ms: Some(800),
            timeout_seconds: Some(120),
        })
        .unwrap(),
        serde_json::to_value(ArtifactStatusInput {
            project_id: "p".into(),
            main_document: Some("main.tex".into()),
        })
        .unwrap(),
        serde_json::to_value(ArtifactGetInput {
            project_id: "p".into(),
            artifact_id: "a".into(),
        })
        .unwrap(),
        serde_json::to_value(ArtifactReadInput {
            project_id: "p".into(),
            artifact_id: "a".into(),
            begin: 0,
            end: 1,
        })
        .unwrap(),
        serde_json::to_value(ArtifactAck {
            project_id: "p".into(),
            artifact_id: "a".into(),
            verdict: ArtifactVerdict::Valid,
        })
        .unwrap(),
        serde_json::to_value(SyncForwardInput {
            project_id: "p".into(),
            artifact_id: "a".into(),
            path: "a.tex".into(),
            line: 1,
            column: Some(1),
        })
        .unwrap(),
        serde_json::to_value(SyncInverseInput {
            project_id: "p".into(),
            artifact_id: "a".into(),
            page: 1,
            x: 0.0,
            y: 0.0,
        })
        .unwrap(),
        serde_json::to_value(ViewerStatePut {
            project_id: "p".into(),
            viewers: std::collections::BTreeMap::new(),
        })
        .unwrap(),
        serde_json::to_value(OpenUrlInput {
            url: "https://example.com".into(),
        })
        .unwrap(),
        serde_json::to_value(SessionState {
            project_id: "p".into(),
            active_path: None,
            layout: SessionLayout {
                sidebar_visible: true,
                pdf_visible: true,
                bottom_visible: true,
                activity: Activity::Explorer,
            },
            tabs: vec![],
        })
        .unwrap(),
    ];
    let forbidden = [
        "program",
        "command",
        "cmd",
        "args",
        "argv",
        "env",
        "environment",
        "cwd",
        "shell",
    ];
    for input in inputs {
        for key in input.as_object().unwrap().keys() {
            assert!(
                !forbidden.iter().any(|f| key.eq_ignore_ascii_case(f)),
                "command input exposes `{key}`"
            );
        }
    }
}
