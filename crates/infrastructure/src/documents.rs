//! Reading text documents for the editor and the explicit UTF-8 conversion (TRD §3).

use crate::project_fs::{FsError, ProjectFs};
use domain::document::{
    Eol, MAX_TEXT_BYTES, UTF8_BOM, detect_eol, looks_binary, majority_eol, serialize_text,
};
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
    /// The file on disk is not UTF-8: it must be converted before saving.
    NotUtf8,
}

/// What the editor asks to write (BACKEND_SCHEMA §3 `SaveInput`).
#[derive(Debug, Clone, Copy)]
pub struct SaveRequest<'a> {
    pub path: &'a str,
    pub text: &'a str,
    /// Hash of the disk bytes the buffer is based on; `None` = the file must not exist.
    pub expected_hash: Option<&'a str>,
    pub eol: Eol,
    pub bom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub disk_hash: String,
    /// LF or CRLF: what was written.
    pub eol: Eol,
    /// A MIXED file was normalized to `eol`.
    pub normalized: bool,
}

/// Current disk bytes, or `None` if the file does not exist.
fn current_bytes(fs: &ProjectFs, path: &str) -> Result<Option<Vec<u8>>, DocError> {
    match fs.read(path, MAX_TEXT_BYTES as u64 + 1) {
        Ok(b) => Ok(Some(b)),
        Err(FsError::NotFound) => Ok(None),
        Err(e) => Err(DocError::Fs(e)),
    }
}

fn matches_expected(current: Option<&[u8]>, expected: Option<&str>) -> bool {
    match (current, expected) {
        (Some(b), Some(h)) => sha256_hex(b) == h,
        (None, None) => true,
        _ => false,
    }
}

/// Compare-and-swap save (FR-01/FR-12): writes only if the disk still has
/// `expected_hash`, atomically, keeping permissions, BOM and line endings.
/// The hash is checked before writing and again right before the rename.
pub fn save(fs: &ProjectFs, req: SaveRequest<'_>) -> Result<Saved, DocError> {
    let current = current_bytes(fs, req.path)?;
    if !matches_expected(current.as_deref(), req.expected_hash) {
        return Err(DocError::Changed);
    }
    let on_disk = match &current {
        Some(b) => {
            let s = decode(req.path, b)?;
            if !s.utf8 {
                return Err(DocError::NotUtf8);
            }
            Some(s.text)
        }
        None => None,
    };
    let (eol, normalized) = match req.eol {
        Eol::Mixed => (on_disk.as_deref().map_or(Eol::Lf, majority_eol), true),
        e => (e, false),
    };
    let bytes = serialize_text(req.text, eol, req.bom);
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(DocError::TooLarge);
    }
    fs.write_atomic_guarded(req.path, &bytes, || {
        let now = current_bytes(fs, req.path).map_err(|e| match e {
            DocError::Fs(f) => f,
            _ => FsError::Io("unreadable".into()),
        })?;
        if matches_expected(now.as_deref(), req.expected_hash) {
            Ok(())
        } else {
            Err(FsError::Io("contents changed".into()))
        }
    })
    .map_err(|e| match e {
        FsError::Io(m) if m == "contents changed" => DocError::Changed,
        e => DocError::Fs(e),
    })?;
    Ok(Saved {
        disk_hash: sha256_hex(&bytes),
        eol,
        normalized,
    })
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

    fn req<'a>(path: &'a str, text: &'a str, hash: Option<&'a str>) -> SaveRequest<'a> {
        SaveRequest {
            path,
            text,
            expected_hash: hash,
            eol: Eol::Lf,
            bom: false,
        }
    }

    #[test]
    fn save_is_compare_and_swap() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.tex");
        std::fs::write(&file, "one\n").unwrap();
        let fs = ProjectFs::open(tmp.path()).unwrap();
        let base = read(&fs, "a.tex").unwrap();
        // An external edit between load and save is detected; nothing is overwritten.
        std::fs::write(&file, "external\n").unwrap();
        assert_eq!(
            save(&fs, req("a.tex", "mine\n", Some(&base.disk_hash))),
            Err(DocError::Changed)
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "external\n");
        // "Keep my copy" re-sends with the explicitly re-read hash.
        let fresh = read(&fs, "a.tex").unwrap();
        let saved = save(&fs, req("a.tex", "mine\n", Some(&fresh.disk_hash))).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine\n");
        assert_eq!(saved.disk_hash, read(&fs, "a.tex").unwrap().disk_hash);
        // `None` means "must not exist".
        assert_eq!(save(&fs, req("a.tex", "x", None)), Err(DocError::Changed));
        save(&fs, req("new.tex", "x", None)).unwrap();
        assert_eq!(
            save(&fs, req("gone.tex", "x", Some(&saved.disk_hash))),
            Err(DocError::Changed),
            "deleted on disk"
        );
    }

    #[test]
    fn a_change_during_the_write_is_caught_by_the_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.tex");
        std::fs::write(&file, "one\n").unwrap();
        let fs = ProjectFs::open(tmp.path()).unwrap();
        let r = fs.write_atomic_guarded("a.tex", b"mine\n", || {
            std::fs::write(&file, "racing\n").unwrap();
            Err(FsError::Io("contents changed".into()))
        });
        assert!(r.is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "racing\n");
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "temp file removed");
    }

    #[test]
    fn save_preserves_bom_eol_and_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("w.tex");
        std::fs::write(&file, b"\xEF\xBB\xBFa\r\nb\r\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        let fs = ProjectFs::open(tmp.path()).unwrap();
        let s = read(&fs, "w.tex").unwrap();
        let saved = save(
            &fs,
            SaveRequest {
                path: "w.tex",
                text: "a\nb\nc\n",
                expected_hash: Some(&s.disk_hash),
                eol: s.eol,
                bom: s.bom,
            },
        )
        .unwrap();
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"\xEF\xBB\xBFa\r\nb\r\nc\r\n"
        );
        assert!(!saved.normalized);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o640);
        }
    }

    #[test]
    fn mixed_eol_is_normalized_to_the_majority() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("m.tex"), "a\r\nb\r\nc\n").unwrap();
        let fs = ProjectFs::open(tmp.path()).unwrap();
        let s = read(&fs, "m.tex").unwrap();
        assert_eq!(s.eol, Eol::Mixed);
        let saved = save(
            &fs,
            SaveRequest {
                path: "m.tex",
                text: "a\nb\nc\n",
                expected_hash: Some(&s.disk_hash),
                eol: Eol::Mixed,
                bom: false,
            },
        )
        .unwrap();
        assert_eq!((saved.eol, saved.normalized), (Eol::Crlf, true));
        assert_eq!(
            std::fs::read(tmp.path().join("m.tex")).unwrap(),
            b"a\r\nb\r\nc\r\n"
        );
    }

    #[test]
    fn save_refuses_non_utf8_files_and_oversized_text() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("old.tex"), b"Canci\xF3n\n").unwrap();
        let fs = ProjectFs::open(tmp.path()).unwrap();
        let s = read(&fs, "old.tex").unwrap();
        assert_eq!(
            save(&fs, req("old.tex", "x", Some(&s.disk_hash))),
            Err(DocError::NotUtf8)
        );
        let big = "a".repeat(MAX_TEXT_BYTES + 1);
        assert_eq!(
            save(&fs, req("big.tex", &big, None)),
            Err(DocError::TooLarge)
        );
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
