//! Structural check of a PDF before it becomes an Artifact candidate (M4-05,
//! TRD §5): a header, an end-of-file marker, a `startxref` offset inside the
//! file and a cross-reference section (table or stream) at that offset. It
//! does not parse the document; PDF.js opening it is the viewer's half of the
//! validation (`artifact_ack`). Pure: the caller reads the bytes.

/// Bytes the caller reads from the start of the file.
pub const HEAD_BYTES: usize = 1024;
/// Bytes the caller reads from the end of the file (`startxref`, `%%EOF`).
pub const TAIL_BYTES: usize = 2048;
/// Bytes the caller reads at the `startxref` offset.
pub const XREF_BYTES: usize = 64;

/// Why a file is not accepted as a PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfDefect {
    Empty,
    /// No `%PDF-<major>.<minor>` in the first kilobyte.
    NoHeader,
    /// No `%%EOF` near the end: truncated or still being written.
    NoEof,
    /// No `startxref` with a number before the last `%%EOF`.
    NoStartXref,
    /// The `startxref` offset points outside the file.
    BadXrefOffset,
    /// No `xref` table nor `N G obj` (cross-reference stream) at the offset.
    NoXrefAtOffset,
}

impl PdfDefect {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::NoHeader => "noHeader",
            Self::NoEof => "noEof",
            Self::NoStartXref => "noStartXref",
            Self::BadXrefOffset => "badXrefOffset",
            Self::NoXrefAtOffset => "noXrefAtOffset",
        }
    }
}

fn find_last(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\0')
}

fn skip_space(b: &[u8]) -> &[u8] {
    let n = b.iter().take_while(|c| is_space(**c)).count();
    &b[n..]
}

/// Leading ASCII digits as a number, and the rest.
fn number(b: &[u8]) -> Option<(u64, &[u8])> {
    let n = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if n == 0 || n > 19 {
        return None;
    }
    let v = std::str::from_utf8(&b[..n]).ok()?.parse().ok()?;
    Some((v, &b[n..]))
}

/// `%PDF-1.5` (any `<digit>.<digit>`) within `head` (the first [`HEAD_BYTES`]).
pub fn check_header(len: u64, head: &[u8]) -> Result<(), PdfDefect> {
    if len == 0 || head.is_empty() {
        return Err(PdfDefect::Empty);
    }
    let head = &head[..head.len().min(HEAD_BYTES)];
    let ok = head.windows(8).any(|w| {
        w.starts_with(b"%PDF-") && w[5].is_ascii_digit() && w[6] == b'.' && w[7].is_ascii_digit()
    });
    if ok { Ok(()) } else { Err(PdfDefect::NoHeader) }
}

/// The `startxref` offset from `tail` (the last [`TAIL_BYTES`] of a file of `len` bytes).
pub fn startxref(len: u64, tail: &[u8]) -> Result<u64, PdfDefect> {
    let eof = find_last(tail, b"%%EOF").ok_or(PdfDefect::NoEof)?;
    let before = &tail[..eof];
    let at = find_last(before, b"startxref").ok_or(PdfDefect::NoStartXref)?;
    let (offset, rest) =
        number(skip_space(&before[at + b"startxref".len()..])).ok_or(PdfDefect::NoStartXref)?;
    if !skip_space(rest).is_empty() {
        return Err(PdfDefect::NoStartXref);
    }
    if offset >= len {
        return Err(PdfDefect::BadXrefOffset);
    }
    Ok(offset)
}

/// `at` holds the bytes at the `startxref` offset: an `xref` table or the
/// start of a cross-reference stream object (`12 0 obj`).
pub fn check_xref(at: &[u8]) -> Result<(), PdfDefect> {
    let b = skip_space(at);
    if b.starts_with(b"xref") {
        return Ok(());
    }
    // `<number> <generation> obj`, each part separated by whitespace.
    fn spaced(r: &[u8]) -> Option<&[u8]> {
        let s = skip_space(r);
        (s.len() < r.len()).then_some(s)
    }
    let obj = number(b)
        .and_then(|(_, r)| spaced(r))
        .and_then(number)
        .and_then(|(_, r)| spaced(r))
        .is_some_and(|r| r.starts_with(b"obj"));
    if obj {
        Ok(())
    } else {
        Err(PdfDefect::NoXrefAtOffset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal well-formed PDF with an xref table; returns the bytes.
    pub(crate) fn tiny() -> Vec<u8> {
        let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::new();
        for obj in [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n",
        ] {
            offsets.push(out.len());
            out.extend_from_slice(obj.as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        out
    }

    fn check(b: &[u8]) -> Result<(), PdfDefect> {
        let len = b.len() as u64;
        check_header(len, &b[..b.len().min(HEAD_BYTES)])?;
        let tail = &b[b.len().saturating_sub(TAIL_BYTES)..];
        let off = startxref(len, tail)? as usize;
        check_xref(&b[off..b.len().min(off + XREF_BYTES)])
    }

    #[test]
    fn a_well_formed_pdf_passes() {
        assert_eq!(check(&tiny()), Ok(()));
    }

    #[test]
    fn an_xref_stream_passes() {
        let mut b = b"%PDF-1.5\n".to_vec();
        let at = b.len();
        b.extend_from_slice(b"12 0 obj\n<< /Type /XRef /Size 13 >>\nstream\nendstream\nendobj\n");
        b.extend_from_slice(format!("startxref\n{at}\n%%EOF").as_bytes());
        assert_eq!(check(&b), Ok(()));
    }

    #[test]
    fn defects_are_named() {
        assert_eq!(check(b""), Err(PdfDefect::Empty));
        assert_eq!(check(b"hello world"), Err(PdfDefect::NoHeader));
        let full = tiny();
        // Truncated: the tail with `%%EOF` is missing.
        assert_eq!(check(&full[..full.len() - 20]), Err(PdfDefect::NoEof));
        let mut no_start = b"%PDF-1.4\n".to_vec();
        no_start.extend_from_slice(b"trailer\n%%EOF\n");
        assert_eq!(check(&no_start), Err(PdfDefect::NoStartXref));
        let mut far = b"%PDF-1.4\n".to_vec();
        far.extend_from_slice(b"startxref\n999999\n%%EOF\n");
        assert_eq!(check(&far), Err(PdfDefect::BadXrefOffset));
        let mut wrong = b"%PDF-1.4\nGARBAGE HERE\n".to_vec();
        wrong.extend_from_slice(b"startxref\n9\n%%EOF\n");
        assert_eq!(check(&wrong), Err(PdfDefect::NoXrefAtOffset));
    }
}
