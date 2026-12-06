//! Contract fixtures: Rust serializes one value of each DTO; the TypeScript tests
//! parse the same JSON with the frontend validators. Written next to the generated types.

use crate::COMMANDS;
use crate::documents::{
    ConvertUtf8Input, DocumentSnapshot, DocumentVersion, Eol, ReadOnlyReason, SaveInput,
    SaveOutcome, SaveResult,
};
use crate::error::{AppError, DetailValue, ErrorCode};
use crate::event::{EventEnvelope, LogChunk, LogStream};
use crate::files::{
    DeletePreview, FileEntry, FileKind, FsChange, FsChangeKind, FsChanged, FsCreateInput,
    FsDeleteInput, FsPathInput, FsRenameInput, NewEntryKind,
};
use crate::lsp::{LspConnection, LspStateKind, LspStatus};
use crate::session::{
    Activity, DraftAck, DraftDiscard, DraftPut, Position, RecoveryDraft, SessionLayout,
    SessionState, SessionTab,
};
use crate::settings::{LanguagePreference, Settings, SettingsPatch, ThemePreference};
use crate::system::{AppInfo, CspViolation};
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
            text: "This is pdfTeX".into(),
            truncated: false,
        },
    };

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

    let fixtures = serde_json::json!({
        "commands": COMMANDS,
        "events": { "fsChanged": crate::files::FS_CHANGED_EVENT, "closeRequested": crate::session::CLOSE_REQUESTED_EVENT, "lspState": crate::lsp::LSP_STATE_EVENT },
        "appError": error,
        "appInfo": info,
        "settings": settings,
        "settingsPatch": patch,
        "logEvent": event,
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
        "workspaceState": WorkspaceState {
            project: ProjectSummary { id: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d".into(), display_name: "Tésis".into(), root_path: "/Users/me/Tésis".into(), last_opened_at: "2026-12-05T10:00:00Z".into(), trusted: false, missing: false, recovery_drafts: 2 },
            main_document: None,
            candidates: vec!["slides.tex".into(), "thesis.tex".into()],
            trust_prompt: true,
            capabilities: Capabilities { build: false, git: false, shell_escape: None, texlab_path: false },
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
