//! Reading text documents for the editor and the explicit UTF-8 conversion (TRD §3).

use crate::project_fs::{FsError, ProjectFs};
use domain::document::{Eol, MAX_TEXT_BYTES, UTF8_BOM, detect_eol, looks_binary};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub path: String,
    /// Text without BOM. For non-UTF-8 files: a decoded, read-only view.
    pub text: String,
    /// SHA-256 of the bytes on disk.
    pub disk_hash: String,
    pub eol: Eol,
    pub bom: bool,
    /// "UTF-8", or the legacy encoding the view was decoded from.
    pub encoding: &'static str,
    pub utf8: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DocError {
    Fs(FsError),
    Binary,
    TooLarge,
    /// The file changed since the hash the caller saw.
    Changed,
    /// Already UTF-8: nothing to convert.
    AlreadyUtf8,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// UTF-8 (with or without BOM) is editable; anything else is decoded as
/// UTF-16 (when it has a BOM) or Windows-1252 and opened read-only.
pub fn decode(path: &str, bytes: &[u8]) -> Result<Snapshot, DocError> {
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(DocError::TooLarge);
    }
    if looks_binary(bytes) {
        return Err(DocError::Binary);
    }
    let disk_hash = sha256_hex(bytes);
    let (bom, body) = match bytes.strip_prefix(UTF8_BOM) {
        Some(rest) => (true, rest),
        None => (false, bytes),
    };
    if let Ok(text) = std::str::from_utf8(body) {
        return Ok(Snapshot {
            path: path.into(),
            eol: detect_eol(text),
            text: text.into(),
            disk_hash,
            bom,
            encoding: "UTF-8",
            utf8: true,
        });
    }
    let encoding =
        encoding_rs::Encoding::for_bom(bytes).map_or(encoding_rs::WINDOWS_1252, |(e, _)| e);
    let (text, _, _) = encoding.decode(bytes);
    let text = text.into_owned();
    Ok(Snapshot {
        path: path.into(),
        eol: detect_eol(&text),
        text,
        disk_hash,
        bom: false,
        encoding: encoding.name(),
        utf8: false,
    })
}

pub fn read(fs: &ProjectFs, path: &str) -> Result<Snapshot, DocError> {
    let bytes = fs
        .read(path, MAX_TEXT_BYTES as u64 + 1)
        .map_err(DocError::Fs)?;
    decode(path, &bytes)
}

/// Rewrites a non-UTF-8 file as UTF-8 (no BOM), only if it still has `expected_hash`.
pub fn convert_to_utf8(
    fs: &ProjectFs,
    path: &str,
    expected_hash: &str,
) -> Result<Snapshot, DocError> {
    let current = read(fs, path)?;
    if current.disk_hash != expected_hash {
        return Err(DocError::Changed);
    }
    if current.utf8 {
        return Err(DocError::AlreadyUtf8);
    }
    fs.write_atomic(path, current.text.as_bytes())
        .map_err(DocError::Fs)?;
    read(fs, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8_bom_eol_and_rejects_binary() {
        let s = decode("a.tex", b"\xEF\xBB\xBFcanci\xC3\xB3n\r\nx\r\n").unwrap();
        assert_eq!(
            (s.text.as_str(), s.bom, s.eol, s.utf8),
            ("canción\r\nx\r\n", true, Eol::Crlf, true)
        );
        assert_eq!(s.disk_hash.len(), 64);
        assert_eq!(
            decode("f.png", b"\x89PNG\r\n\x1a\n\0\0"),
            Err(DocError::Binary)
        );
        assert_eq!(
            decode("big.tex", &vec![b'a'; MAX_TEXT_BYTES + 1]),
            Err(DocError::TooLarge)
        );
    }

    #[test]
    fn legacy_encodings_are_read_only_views() {
        let latin1 = decode("old.tex", b"Canci\xF3n \xE9t\xE9\n").unwrap();
        assert_eq!(
            (latin1.text.as_str(), latin1.utf8, latin1.encoding),
            ("Canción été\n", false, "windows-1252")
        );
        let utf16 = decode("w.tex", &[0xFF, 0xFE, b'h', 0, 0xED, 0, b'\n', 0]).unwrap();
        assert_eq!((utf16.text.as_str(), utf16.encoding), ("hí\n", "UTF-16LE"));
    }

    #[test]
    fn conversion_checks_the_hash_and_rewrites_as_utf8() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("old.tex"), b"Canci\xF3n\n").unwrap();
        std::fs::write(tmp.path().join("new.tex"), "ya utf8\n").unwrap();
        let fs = ProjectFs::open(tmp.path()).unwrap();
        let before = read(&fs, "old.tex").unwrap();
        assert_eq!(
            convert_to_utf8(&fs, "old.tex", "stale"),
            Err(DocError::Changed)
        );
        let after = convert_to_utf8(&fs, "old.tex", &before.disk_hash).unwrap();
        assert!(after.utf8);
        assert_eq!(
            std::fs::read(tmp.path().join("old.tex")).unwrap(),
            "Canción\n".as_bytes()
        );
        let new = read(&fs, "new.tex").unwrap();
        assert_eq!(
            convert_to_utf8(&fs, "new.tex", &new.disk_hash),
            Err(DocError::AlreadyUtf8)
        );
    }
}
