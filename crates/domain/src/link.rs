//! External links of a PDF (M5-02, owner decision D3): which URLs the app
//! hands to the system's default handler once the user confirmed them. A PDF
//! is untrusted input, so the policy is a closed allowlist of schemes that
//! open a browser or a mail client (`http`, `https`, `mailto`); `file:`,
//! `javascript:`, `data:`, the app's own `tauri:` and anything else are
//! refused. The text is refused outright, never cleaned up, when it holds
//! characters that would make what the user confirmed differ from what is
//! opened: whitespace, control characters, the invisible Unicode format and
//! bidirectional controls that can disguise a URL, and, in `http(s)` URLs,
//! `\`, which URL parsers read as `/` (`https://evil.com\@good.com/` looks
//! like a link to good.com and opens evil.com).
//!
//! The frontend applies the identical character set (`FORBIDDEN` below);
//! the shell additionally requires the URL to be exactly the parsed,
//! normalized form, so what was confirmed is byte for byte what is opened.

/// The longest URL opened, in bytes.
pub const MAX_URL_BYTES: usize = 2048;

/// Characters refused anywhere in a URL, as inclusive ranges: ASCII
/// controls U+0000–U+001F, space U+0020, DEL through no-break space
/// U+007F–U+00A0 (C1 controls), soft hyphen U+00AD, Arabic letter mark
/// U+061C, Ogham space U+1680, Mongolian vowel separator U+180E, the
/// U+2000–U+200F spaces and zero-width/direction marks, U+2028–U+202F (line
/// and paragraph separators, bidi embeddings and overrides, narrow no-break
/// space), U+205F–U+206F (medium math space, word joiner, invisible
/// operators, bidi isolates, deprecated format controls), ideographic space
/// U+3000 and the byte order mark U+FEFF. The frontend uses the same set.
pub const FORBIDDEN: &[(char, char)] = &[
    ('\u{0000}', '\u{0020}'),
    ('\u{007F}', '\u{00A0}'),
    ('\u{00AD}', '\u{00AD}'),
    ('\u{061C}', '\u{061C}'),
    ('\u{1680}', '\u{1680}'),
    ('\u{180E}', '\u{180E}'),
    ('\u{2000}', '\u{200F}'),
    ('\u{2028}', '\u{202F}'),
    ('\u{205F}', '\u{206F}'),
    ('\u{3000}', '\u{3000}'),
    ('\u{FEFF}', '\u{FEFF}'),
];

/// The only `mailto:` header fields passed on (case-insensitive names):
/// nothing that attaches files or sets other headers.
pub const MAILTO_FIELDS: &[&str] = &["to", "cc", "bcc", "subject", "body"];

/// The schemes that are opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkScheme {
    Http,
    Https,
    Mailto,
}

impl LinkScheme {
    /// The scheme as a URL parser reports it (lowercase).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Mailto => "mailto",
        }
    }
}

/// A URL that passed the policy: its scheme and, for `http(s)`, the host as
/// written (what the user reads as the destination).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalLink<'a> {
    pub scheme: LinkScheme,
    pub host: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkRejection {
    Empty,
    TooLong,
    /// A character of [`FORBIDDEN`], or `\` in an `http(s)` URL.
    ForbiddenCharacter,
    /// No scheme, or one outside the allowlist.
    Scheme,
    /// `http`/`https` without `//` and a host.
    NoHost,
    /// `mailto:` with nothing after it.
    NoAddress,
    /// A `mailto:` header field outside [`MAILTO_FIELDS`].
    MailtoField,
}

fn forbidden(c: char) -> bool {
    FORBIDDEN.iter().any(|(lo, hi)| (*lo..=*hi).contains(&c))
}

/// Whether `url` may be opened, with its scheme (ASCII case-insensitive) and
/// host.
pub fn check_external_url(url: &str) -> Result<ExternalLink<'_>, LinkRejection> {
    if url.is_empty() {
        return Err(LinkRejection::Empty);
    }
    if url.len() > MAX_URL_BYTES {
        return Err(LinkRejection::TooLong);
    }
    if url.chars().any(forbidden) {
        return Err(LinkRejection::ForbiddenCharacter);
    }
    let (scheme, rest) = url.split_once(':').ok_or(LinkRejection::Scheme)?;
    let scheme = [LinkScheme::Http, LinkScheme::Https, LinkScheme::Mailto]
        .into_iter()
        .find(|s| scheme.eq_ignore_ascii_case(s.as_str()))
        .ok_or(LinkRejection::Scheme)?;
    match scheme {
        LinkScheme::Mailto => {
            if rest.is_empty() {
                return Err(LinkRejection::NoAddress);
            }
            if let Some((_, query)) = rest.split_once('?') {
                let allowed = query.split('&').all(|field| {
                    let name = field.split('=').next().unwrap_or_default();
                    MAILTO_FIELDS.iter().any(|f| name.eq_ignore_ascii_case(f))
                });
                if !allowed {
                    return Err(LinkRejection::MailtoField);
                }
            }
            Ok(ExternalLink { scheme, host: None })
        }
        LinkScheme::Http | LinkScheme::Https => {
            if rest.contains('\\') {
                return Err(LinkRejection::ForbiddenCharacter);
            }
            let authority = rest
                .strip_prefix("//")
                .ok_or(LinkRejection::NoHost)?
                .split(['/', '?', '#'])
                .next()
                .unwrap_or_default();
            // `user@host:port`: the host is what is left of the userinfo and port.
            let host = authority.rsplit('@').next().unwrap_or_default();
            let host = if host.starts_with('[') {
                // An IPv6 literal keeps its colons: up to the closing bracket.
                host.find(']').map_or(host, |i| &host[..=i])
            } else {
                host.split(':').next().unwrap_or_default()
            };
            if host.is_empty() {
                return Err(LinkRejection::NoHost);
            }
            Ok(ExternalLink {
                scheme,
                host: Some(host),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_http_https_and_mailto() {
        for (url, scheme, host) in [
            (
                "https://example.com/a?b=c#d",
                LinkScheme::Https,
                Some("example.com"),
            ),
            ("HTTP://Example.com", LinkScheme::Http, Some("Example.com")),
            (
                "http://example.com:8080/x",
                LinkScheme::Http,
                Some("example.com"),
            ),
            (
                "https://user@example.com",
                LinkScheme::Https,
                Some("example.com"),
            ),
            ("https://[::1]:8443/", LinkScheme::Https, Some("[::1]")),
            (
                "https://ejemplo.com/canci%C3%B3n",
                LinkScheme::Https,
                Some("ejemplo.com"),
            ),
            (
                "https://xn--and-6ma2c.com/",
                LinkScheme::Https,
                Some("xn--and-6ma2c.com"),
            ),
            ("mailto:a@b.org", LinkScheme::Mailto, None),
            (
                "MailTo:a@b.org?Subject=x&body=y&CC=c@d.org&bcc=e@f.org&to=g@h.org",
                LinkScheme::Mailto,
                None,
            ),
        ] {
            assert_eq!(
                check_external_url(url),
                Ok(ExternalLink { scheme, host }),
                "{url}"
            );
        }
    }

    #[test]
    fn refuses_other_schemes_and_disguised_urls() {
        let at_cap = format!(
            "https://example.com/{}",
            "a".repeat(MAX_URL_BYTES - "https://example.com/".len())
        );
        assert_eq!(at_cap.len(), MAX_URL_BYTES);
        assert!(check_external_url(&at_cap).is_ok());
        let long = format!("{at_cap}a");
        assert_eq!(long.len(), 2049);
        use LinkRejection::*;
        for (url, why) in [
            ("file:///etc/passwd", Scheme),
            ("javascript:alert(1)", Scheme),
            ("JavaScript:alert(1)", Scheme),
            ("data:text/html,x", Scheme),
            ("tauri://localhost", Scheme),
            ("ftp://x", Scheme),
            ("example.com", Scheme),
            ("//example.com", Scheme),
            ("HTTP://", NoHost),
            ("https:example.com", NoHost),
            ("https:///path", NoHost),
            ("https://user@/x", NoHost),
            ("https://:443/x", NoHost),
            ("mailto:", NoAddress),
            ("https://evil.com\\@good.com/x", ForbiddenCharacter),
            ("https://a.com\\x", ForbiddenCharacter),
            ("http:\\\\evil.com", ForbiddenCharacter),
            ("mailto:a@b.org?attach=/etc/passwd", MailtoField),
            ("mailto:a@b.org?subject=x&ATTACHMENT=y", MailtoField),
            ("mailto:a@b.org?%61ttach=y", MailtoField),
            ("mailto:a@b.org?subject=x&", MailtoField),
            ("mailto:a@b.org?from=x@y.org", MailtoField),
            ("", Empty),
            (long.as_str(), TooLong),
        ] {
            assert_eq!(check_external_url(url), Err(why), "{url:?}");
        }
    }

    #[test]
    fn refuses_every_character_of_the_forbidden_set() {
        let mut chars: Vec<char> = Vec::new();
        for (lo, hi) in FORBIDDEN {
            chars.extend(*lo..=*hi);
        }
        // Spot checks of what the set must hold.
        for c in [
            '\0', '\t', '\n', '\r', ' ', '\u{7f}', '\u{85}', '\u{a0}', '\u{ad}', '\u{61c}',
            '\u{1680}', '\u{180e}', '\u{2000}', '\u{200b}', '\u{200f}', '\u{2028}', '\u{202e}',
            '\u{202f}', '\u{205f}', '\u{2060}', '\u{2066}', '\u{2069}', '\u{206f}', '\u{3000}',
            '\u{feff}',
        ] {
            assert!(chars.contains(&c), "{c:?} missing from the set");
        }
        for c in chars {
            for url in [
                format!("https://exa{c}mple.com/"),
                format!("https://example.com/{c}"),
                format!("{c}https://example.com/"),
                format!("mailto:a{c}@b.org"),
            ] {
                assert_eq!(
                    check_external_url(&url),
                    Err(LinkRejection::ForbiddenCharacter),
                    "{c:?} in {url:?}"
                );
            }
        }
        // Neighbours of the set stay allowed (in a path, percent-free text).
        for c in [
            '!', '~', '\u{a1}', '\u{ac}', '\u{ae}', '\u{1fff}', '\u{2010}', '\u{2070}',
        ] {
            let url = format!("https://example.com/{c}");
            assert!(check_external_url(&url).is_ok(), "{c:?}");
        }
    }
}
