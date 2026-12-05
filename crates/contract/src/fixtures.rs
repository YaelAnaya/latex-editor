//! Contract fixtures: Rust serializes one value of each DTO; the TypeScript tests
//! parse the same JSON with the frontend validators. Written next to the generated types.

use crate::COMMANDS;
use crate::error::{AppError, DetailValue, ErrorCode};
use crate::event::{EventEnvelope, LogChunk, LogStream};
use crate::settings::{LanguagePreference, Settings, SettingsPatch, ThemePreference};
use crate::system::AppInfo;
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
        "appError": error,
        "appInfo": info,
        "settings": settings,
        "settingsPatch": patch,
        "logEvent": event,
    });
    let dir = out_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("fixtures.json"),
        serde_json::to_string_pretty(&fixtures).unwrap() + "\n",
    )
    .unwrap();
}
