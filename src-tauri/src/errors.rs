//! The single mapping from application failures to the IPC `AppError` taxonomy.
//! Messages are keys for the frontend catalogue; internals stay in the log.

use application::error::AppErrorKind;
use contract::error::{AppError, DetailValue, ErrorCode};

pub fn to_app_error(e: AppErrorKind) -> AppError {
    match e {
        AppErrorKind::InvalidArgument { field, reason } => {
            AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
                .detail("field", DetailValue::Text(field.into()))
                .detail("reason", DetailValue::Text(reason))
        }
        AppErrorKind::NotFound { what } => AppError::new(ErrorCode::NotFound, "error.notFound")
            .detail("what", DetailValue::Text(what.into())),
        AppErrorKind::Io { operation, message } => {
            eprintln!("io-error operation={operation} {message}");
            AppError::new(ErrorCode::IoError, "error.io")
                .retryable()
                .detail("operation", DetailValue::Text(operation.into()))
        }
        AppErrorKind::Internal { message } => {
            eprintln!("internal-error {message}");
            AppError::new(ErrorCode::Internal, "error.internal")
        }
    }
}

pub fn trust_error(e: application::trust::TrustError) -> AppError {
    use application::trust::TrustError;
    use domain::trust::TrustDenied;
    match e {
        TrustError::NotFound => AppError::new(ErrorCode::NotFound, "error.notFound")
            .detail("what", DetailValue::Text("project".into())),
        TrustError::Denied(TrustDenied::NeedsTrust) => {
            AppError::new(ErrorCode::NotTrusted, "error.notTrusted")
        }
        TrustError::Denied(TrustDenied::NeedsConfirmation) => {
            AppError::new(ErrorCode::InvalidArgument, "error.needsConfirmation")
        }
        TrustError::Storage(k) => to_app_error(k),
    }
}

pub fn invalid_project_id() -> AppError {
    AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
        .detail("field", DetailValue::Text("projectId".into()))
}

/// Deserializes a command payload ourselves so malformed input is an `AppError`
/// (Tauri's own argument errors are plain strings) and oversized input is refused.
pub fn parse_payload<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
    field: &'static str,
    max_bytes: usize,
) -> Result<T, AppError> {
    let size = serde_json::to_vec(&value)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if size > max_bytes {
        return Err(
            AppError::new(ErrorCode::LimitExceeded, "error.limitExceeded")
                .detail("field", DetailValue::Text(field.into()))
                .detail("maxBytes", DetailValue::Number(max_bytes as f64)),
        );
    }
    serde_json::from_value(value).map_err(|e| {
        AppError::new(ErrorCode::InvalidArgument, "error.invalidArgument")
            .detail("field", DetailValue::Text(field.into()))
            .detail(
                "reason",
                DetailValue::Text(e.to_string().chars().take(200).collect()),
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use contract::settings::SettingsPatch;
    use serde_json::json;

    #[test]
    fn payload_validation() {
        let ok: SettingsPatch = parse_payload(json!({ "theme": "dark" }), "patch", 4096).unwrap();
        assert!(ok.theme.is_some());
        for bad in [
            json!({ "theme": "neon" }),
            json!({ "fontSize": 3 }),
            json!({ "editorFontSize": -1 }),
            json!({ "editorFontSize": 300 }),
            json!("x"),
        ] {
            let e = parse_payload::<SettingsPatch>(bad.clone(), "patch", 4096).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidArgument, "{bad}");
        }
        let big = json!({ "theme": "x".repeat(5000) });
        assert_eq!(
            parse_payload::<SettingsPatch>(big, "patch", 4096)
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
    }

    #[test]
    fn io_errors_are_retryable_and_hide_internals() {
        let e = to_app_error(AppErrorKind::Io {
            operation: "write settings",
            message: "/Users/someone/secret path".into(),
        });
        assert_eq!((e.code, e.retryable), (ErrorCode::IoError, true));
        assert!(
            !serde_json::to_string(&e).unwrap().contains("secret"),
            "OS messages and paths stay out of the payload"
        );
    }
}
