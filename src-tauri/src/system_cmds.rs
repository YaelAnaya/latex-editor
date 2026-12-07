//! `system_open_url` (M5-02, owner decision D3): an external link of the PDF
//! the user confirmed, opened in the system's default handler. The renderer
//! already checked it, but the PDF is untrusted, so the policy is applied
//! again here and what is opened is exactly the text the user confirmed:
//!
//! 1. `domain::link`: `http`, `https` or `mailto` only, none of the forbidden
//!    (control, whitespace, invisible) characters, no `\` in `http(s)`,
//!    only `to`/`cc`/`bcc`/`subject`/`body` in `mailto`, at most 2048 bytes;
//! 2. the URL parses (WHATWG rules, the `url` crate) and its normalized
//!    serialization is byte for byte the input: the frontend sends
//!    `new URL(u).href` and shows that string in the confirmation, so an
//!    input that is not already normalized (`HTTPS://Example.com`, a
//!    Unicode host that would open as punycode) is refused, never rewritten;
//! 3. the parsed scheme is the one the policy accepted, and for `http(s)` the
//!    parsed host equals the host the policy read (ASCII case-insensitive).
//!
//! The opener is called from Rust, so no opener permission is granted to the
//! WebView (capabilities stay `core:default`).

use crate::errors;
use contract::error::{AppError, DetailValue, ErrorCode};
use contract::system::OpenUrlInput;
use domain::link;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

fn not_allowed() -> AppError {
    AppError::new(ErrorCode::InvalidArgument, "link.notAllowed")
        .detail("field", DetailValue::Text("url".into()))
}

/// The URL to open (equal to `raw`), or `link.notAllowed`.
pub(crate) fn allowed_url(raw: &str) -> Result<url::Url, AppError> {
    let checked = link::check_external_url(raw).map_err(|_| not_allowed())?;
    let url = url::Url::parse(raw).map_err(|_| not_allowed())?;
    if url.as_str() != raw || url.scheme() != checked.scheme.as_str() {
        return Err(not_allowed());
    }
    let same_host = match (checked.host, url.host_str()) {
        (None, None) => true,
        (Some(read), Some(parsed)) => !parsed.is_empty() && read.eq_ignore_ascii_case(parsed),
        _ => false,
    };
    if !same_host {
        return Err(not_allowed());
    }
    Ok(url)
}

/// Opens an `http`, `https` or `mailto` URL in the default browser or mail
/// client. The URL must be in its normalized form (`new URL(u).href`) and
/// pass the link policy; anything else is `INVALID_ARGUMENT`
/// `link.notAllowed`.
#[tauri::command]
pub async fn system_open_url(app: AppHandle, input: serde_json::Value) -> Result<(), AppError> {
    let input: OpenUrlInput = errors::parse_payload(input, "input", 4096)?;
    let url = allowed_url(&input.url)?;
    tauri::async_runtime::spawn_blocking(move || app.opener().open_url(url.as_str(), None::<&str>))
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal, "error.internal"))?
        .map_err(|e| {
            eprintln!("link: the system could not open it: {e}");
            AppError::new(ErrorCode::IoError, "error.io")
                .detail("operation", DetailValue::Text("open link".into()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(raw: &str) {
        let e = allowed_url(raw).unwrap_err();
        assert_eq!(
            (e.code, e.message_key.as_str()),
            (ErrorCode::InvalidArgument, "link.notAllowed"),
            "{raw:?}"
        );
    }

    #[test]
    fn normalized_allowlisted_urls_are_opened_as_given() {
        let punycode = url::Url::parse("https://ñandú.com/").unwrap();
        assert_eq!(punycode.as_str(), "https://xn--and-6ma2c.com/");
        for raw in [
            "https://example.com/a?b=c#d",
            "https://example.com/",
            "http://example.com:8080/x",
            "https://user@example.com/",
            "https://[::1]:8443/",
            "https://ejemplo.com/canci%C3%B3n",
            punycode.as_str(),
            "mailto:a@b.org",
            "mailto:a@b.org?subject=Hola%20mundo&body=x&cc=c@d.org&bcc=e@f.org&to=g@h.org",
        ] {
            assert_eq!(allowed_url(raw).unwrap().as_str(), raw);
        }
    }

    #[test]
    fn everything_else_is_not_allowed() {
        let long = format!("https://example.com/{}", "a".repeat(2049));
        for raw in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
            "tauri://localhost",
            "HTTP://",
            "https://exa mple.com/",
            "https://example.com/\n",
            "",
            "ftp://x/",
            "https://exa\u{202E}mple.com/",
            "https://example.com/\u{ad}",
            "https://example.com/\u{2060}",
            // `\` reads as `/`: this would open evil.com.
            "https://evil.com\\@good.com/x",
            "https://a.com\\x",
            // Not in normalized form: refused, never rewritten.
            "HTTP://Example.com",
            "HTTPS://Example.com",
            "https://Example.com/",
            "https://example.com",
            "https://ñandú.com/",
            "https://ejemplo.com/canción",
            "https://example.com:443/",
            "https://example.com/a/../b",
            // The policy passes, the parser refuses (bad port, bad host).
            "https://example.com:99999/",
            "https://exa%mple.com/",
            // The parser decodes the host the policy read as written.
            "https://exa%2Dmple.com/",
            "mailto:a@b.org?attach=/etc/passwd",
            "mailto:a@b.org?Attachment=x",
            long.as_str(),
        ] {
            refused(raw);
        }
    }

    #[test]
    fn oversized_or_unknown_input_is_refused_before_validation() {
        let big = serde_json::json!({ "url": format!("https://example.com/{}", "a".repeat(5000)) });
        assert_eq!(
            errors::parse_payload::<OpenUrlInput>(big, "input", 4096)
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
        let extra = serde_json::json!({ "url": "https://example.com/", "with": "Safari" });
        assert_eq!(
            errors::parse_payload::<OpenUrlInput>(extra, "input", 4096)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }
}
