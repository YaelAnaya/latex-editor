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
}
