//! LSP base protocol framing: `Content-Length: N\r\n\r\n<N bytes of UTF-8 JSON>`.

use std::io;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Upper bound for a single message (protects against a misbehaving server).
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_HEADER_LINE: u64 = 1024;

/// Reads one message body. `Ok(None)` means clean EOF before a header.
pub async fn read_message<R: AsyncBufRead + Unpin>(r: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut len: Option<usize> = None;
    let mut saw_header = false;
    loop {
        let mut line = String::new();
        // Header lines are short; a server can't make us buffer an endless one.
        let n = (&mut *r).take(MAX_HEADER_LINE).read_line(&mut line).await?;
        if n as u64 == MAX_HEADER_LINE && !line.ends_with('\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "header line too long",
            ));
        }
        if n == 0 {
            return if saw_header {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "EOF inside headers",
                ))
            } else {
                Ok(None)
            };
        }
        saw_header = true;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            let n = v
                .trim()
                .parse::<usize>()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            len = Some(n);
        }
    }
    let len =
        len.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length"))?;
    if len > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message of {len} bytes exceeds limit"),
        ));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    Ok(Some(body))
}

pub async fn write_message<W: AsyncWrite + Unpin>(w: &mut W, body: &[u8]) -> io::Result<()> {
    w.write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await?;
    w.write_all(body).await?;
    w.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn roundtrip_counts_bytes_not_chars() {
        let body = r#"{"text":"ñ 👩‍🔬"}"#.as_bytes();
        let mut out = Vec::new();
        write_message(&mut out, body).await.unwrap();
        assert!(
            String::from_utf8_lossy(&out)
                .starts_with(&format!("Content-Length: {}\r\n\r\n", body.len()))
        );
        let mut r = tokio::io::BufReader::new(&out[..]);
        assert_eq!(read_message(&mut r).await.unwrap().unwrap(), body);
        assert!(read_message(&mut r).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn rejects_oversized_headers_and_bodies() {
        let long = format!("X-{}: y\r\n\r\n{{}}", "a".repeat(2000));
        let mut r = tokio::io::BufReader::new(long.as_bytes());
        assert!(read_message(&mut r).await.is_err(), "endless header line");
        let big = format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE_BYTES + 1);
        let mut r = tokio::io::BufReader::new(big.as_bytes());
        assert!(read_message(&mut r).await.is_err(), "body over the cap");
        let mut r = tokio::io::BufReader::new(&b"Content-Length: 10\r\n"[..]);
        assert!(read_message(&mut r).await.is_err(), "EOF inside headers");
    }

    #[tokio::test]
    async fn rejects_missing_length() {
        let mut r = tokio::io::BufReader::new(&b"Content-Type: x\r\n\r\n{}"[..]);
        assert!(read_message(&mut r).await.is_err());
    }
}
