//! Text document properties read from disk (TRD §3): line endings, BOM and the
//! binary heuristic. Decoding of legacy encodings lives in infrastructure.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
    Mixed,
}

pub fn detect_eol(text: &str) -> Eol {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    match (crlf > 0, lf > 0) {
        (true, true) => Eol::Mixed,
        (true, false) => Eol::Crlf,
        _ => Eol::Lf,
    }
}

/// The line ending a MIXED file is normalized to on save: the more frequent
/// one, LF on a tie.
pub fn majority_eol(text: &str) -> Eol {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    if crlf > lf { Eol::Crlf } else { Eol::Lf }
}

/// Bytes written for `text`: every line break (CRLF, CR or LF) becomes `eol`
/// (LF or CRLF; MIXED is resolved by the caller), with a UTF-8 BOM if `bom`.
pub fn serialize_text(text: &str, eol: Eol, bom: bool) -> Vec<u8> {
    let lf = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = if eol == Eol::Crlf {
        lf.replace('\n', "\r\n")
    } else {
        lf
    };
    let mut out = Vec::with_capacity(body.len() + 3);
    if bom {
        out.extend_from_slice(UTF8_BOM);
    }
    out.extend_from_slice(body.as_bytes());
    out
}

pub const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// Largest text file opened in the editor (BACKEND_SCHEMA: 5 MiB IPC text).
pub const MAX_TEXT_BYTES: usize = 5 * 1024 * 1024;

/// A NUL byte in the first 8 KiB means binary, unless the file starts with a UTF-16 BOM.
pub fn looks_binary(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return false;
    }
    bytes.iter().take(8192).any(|&b| b == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eol_and_binary() {
        assert_eq!(detect_eol("a\nb\n"), Eol::Lf);
        assert_eq!(detect_eol("a\r\nb\r\n"), Eol::Crlf);
        assert_eq!(detect_eol("a\r\nb\n"), Eol::Mixed);
        assert_eq!(detect_eol("single line"), Eol::Lf);
        assert!(looks_binary(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"));
        assert!(!looks_binary("canción\n".as_bytes()));
        assert!(
            !looks_binary(&[0xFF, 0xFE, b'a', 0]),
            "UTF-16LE with BOM is text"
        );
    }

    #[test]
    fn serialization_keeps_bom_and_line_endings() {
        assert_eq!(serialize_text("a\nb\n", Eol::Lf, false), b"a\nb\n");
        assert_eq!(serialize_text("a\nb\n", Eol::Crlf, false), b"a\r\nb\r\n");
        assert_eq!(
            serialize_text("a\r\nb\n", Eol::Crlf, true),
            b"\xEF\xBB\xBFa\r\nb\r\n",
            "CRLF input is not doubled"
        );
        assert_eq!(serialize_text("a\r\nb\rc", Eol::Lf, false), b"a\nb\nc");
        assert_eq!(majority_eol("a\r\nb\r\nc\n"), Eol::Crlf);
        assert_eq!(majority_eol("a\r\nb\n"), Eol::Lf, "tie");
    }
}
