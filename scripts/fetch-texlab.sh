#!/usr/bin/env bash
# Fetches the pinned TexLab release (GPL-3.0, ADR-0013) for a Rust target and
# verifies its SHA-256, into src-tauri/binaries/texlab-<target> (Tauri sidecar
# naming). Idempotent. Usage: scripts/fetch-texlab.sh [rust-target-triple]
set -euo pipefail
VERSION="v5.26.0"
TRIPLE="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
case "$TRIPLE" in
  aarch64-apple-darwin)      ASSET=aarch64-macos;   SHA=af7972ffd230711ba04ada9b69cc32ce9111d9196ba69538062872faefdbee56 ;;
  x86_64-apple-darwin)       ASSET=x86_64-macos;    SHA=6091611f756b28e1a57612b130c196df4b0bb6e22dde5cf5d890578513397daf ;;
  x86_64-unknown-linux-gnu)  ASSET=x86_64-linux;    SHA=8697bd5e479d4584b14b7eed5c320c80ec4e1d91ebefbb6801e6bf38e9971300 ;;
  aarch64-unknown-linux-gnu) ASSET=aarch64-linux;   SHA=a85cdfcd22454b8d8550f4b0f0620c45ab51760f302fac7a12bc18a890f70f8c ;;
  x86_64-pc-windows-msvc)    ASSET=x86_64-windows;  SHA=cb028d44c3d2b85d36a2ed52d41a0ff43a341b1f04c500c56c4524c4eb72b316 ;;
  aarch64-pc-windows-msvc)   ASSET=aarch64-windows; SHA=99b215e9a44169eb8d786c33484b963055e1c3dd40f68e14fcc47ae1c84e92c1 ;;
  *) echo "unsupported target $TRIPLE" >&2; exit 1 ;;
esac
EXT=tar.gz; EXE=""; [[ $ASSET == *windows ]] && { EXT=zip; EXE=.exe; }
DIR="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries"
OUT="$DIR/texlab-$TRIPLE$EXE"
STAMP="$OUT.version"
if [[ -x $OUT && -f $STAMP && $(cat "$STAMP") == "$VERSION $SHA" ]]; then
  echo "texlab $VERSION already at $OUT"; exit 0
fi
URL="https://github.com/latex-lsp/texlab/releases/download/$VERSION/texlab-$ASSET.$EXT"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
curl -fsSL "$URL" -o "$TMP/archive.$EXT"
ACTUAL=$(shasum -a 256 "$TMP/archive.$EXT" | cut -d' ' -f1)
[[ $ACTUAL == "$SHA" ]] || { echo "checksum mismatch: $ACTUAL != $SHA" >&2; exit 1; }
mkdir -p "$TMP/x" "$DIR"
if [[ $EXT == zip ]]; then unzip -q "$TMP/archive.$EXT" -d "$TMP/x"; else tar -xzf "$TMP/archive.$EXT" -C "$TMP/x"; fi
BIN=$(find "$TMP/x" -type f -name "texlab$EXE" | head -1)
[[ -n $BIN ]] || { echo "texlab$EXE not found in the archive" >&2; exit 1; }
mv "$BIN" "$OUT"; chmod +x "$OUT"
echo "$VERSION $SHA" > "$STAMP"
echo "texlab $VERSION $TRIPLE -> $OUT (sha256 ok)"
