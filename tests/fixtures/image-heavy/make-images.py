#!/usr/bin/env python3
"""Writes the images of the image-heavy fixture (M5-01): Python's standard library
plus macOS `sips`, OpenJPEG `opj_compress` and Ghostscript `gs`.

- gradient-icc.png: 96x64 RGB PNG with an iCCP chunk holding TeX Live's
  colorprofiles sRGB.icc (an ICC profile free to copy and embed).
- photo.jpg: the same gradient without the profile, converted to baseline
  JPEG with macOS `sips` (embedded as a DCTDecode stream).
- jpx.pdf: a one-image PDF whose image is the gradient as JPEG 2000
  (JPXDecode; OpenJPEG's `opj_compress`). XeTeX can't read a .jp2 itself,
  but it copies the stream of an included PDF as it is.
- fax.pdf: a 96x64 1-bit striped image written by Ghostscript as a CCITT G4
  inline image (CCITTFaxDecode, decoded by PDF.js's JBIG2/CCITT module).
  No JBIG2 encoder was available, so JBIG2Decode itself isn't covered.

Usage: python3 make-images.py /path/to/sRGB.icc   (kpsewhich sRGB.icc)
"""

from __future__ import annotations

import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

W, H = 96, 64
HERE = Path(__file__).resolve().parent


def chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def pixels() -> bytes:
    out = bytearray()
    for y in range(H):
        for x in range(W):
            out += bytes((255 * x // (W - 1), 255 * y // (H - 1), 160))
    return bytes(out)


def image_pdf(jpx: bytes) -> bytes:
    """A one-page PDF of W x H points showing `jpx` (a JPEG 2000 file) as a JPXDecode image."""
    content = b"q %d 0 0 %d 0 0 cm /Im0 Do Q" % (W, H)
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 %d %d] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"
        % (W, H),
        b"<< /Type /XObject /Subtype /Image /Width %d /Height %d /Filter /JPXDecode /Length %d >>\nstream\n" % (W, H, len(jpx))
        + jpx
        + b"\nendstream",
        b"<< /Length %d >>\nstream\n" % len(content) + content + b"\nendstream",
    ]
    out = bytearray(b"%PDF-1.5\n")
    offsets = []
    for i, o in enumerate(objects):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % (i + 1) + o + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    for o in offsets:
        out += b"%010d 00000 n \n" % o
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, xref)
    return bytes(out)


def png(icc: bytes | None) -> bytes:
    rows = bytearray()
    flat = pixels()
    for y in range(H):
        rows.append(0)  # filter: none
        rows += flat[y * W * 3 : (y + 1) * W * 3]
    out = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 2, 0, 0, 0))
    if icc is not None:
        out += chunk(b"iCCP", b"sRGB\x00\x00" + zlib.compress(icc))
    return out + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b"")


def main() -> None:
    icc = Path(sys.argv[1]).read_bytes()
    (HERE / "gradient-icc.png").write_bytes(png(icc))
    with tempfile.TemporaryDirectory() as tmp:
        plain = Path(tmp) / "plain.png"
        plain.write_bytes(png(None))
        subprocess.run(
            ["sips", "-s", "format", "jpeg", "-s", "formatOptions", "80", str(plain), "--out", str(HERE / "photo.jpg")],
            check=True,
            stdout=subprocess.DEVNULL,
        )
    with tempfile.TemporaryDirectory() as tmp:
        ppm = Path(tmp) / "g.ppm"
        ppm.write_bytes(b"P6\n%d %d\n255\n" % (W, H) + pixels())
        jp2 = Path(tmp) / "g.jp2"
        subprocess.run(["opj_compress", "-i", str(ppm), "-o", str(jp2), "-r", "20"], check=True, stdout=subprocess.DEVNULL)
        (HERE / "jpx.pdf").write_bytes(image_pdf(jp2.read_bytes()))
    fax = "%!PS\n<< /PageSize [96 64] >> setpagedevice\n96 64 scale\n96 64 1 [96 0 0 -64 0 64]\n"
    fax += "{ <ff00ff00ff00ff00ff00ff00f0f0f0f0f0f0f0f0f0f0f0f0> }\nimage\nshowpage\n"
    subprocess.run(
        [
            "gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=pdfwrite", "-dCompatibilityLevel=1.4",
            "-dEncodeMonoImages=true", "-dAutoFilterMonoImages=false", "-dMonoImageFilter=/CCITTFaxEncode",
            "-dDownsampleMonoImages=false", "-o", str(HERE / "fax.pdf"), "-",
        ],
        input=fax.encode(),
        check=True,
    )


if __name__ == "__main__":
    main()
