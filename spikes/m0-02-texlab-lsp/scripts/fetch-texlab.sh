#!/usr/bin/env bash
# Fetch the pinned TexLab release for this machine and verify its SHA-256.
# Usage: scripts/fetch-texlab.sh [target]   (default: detected host)
set -euo pipefail
VERSION="v5.26.0"
sha_for() {
  case "$1" in
    aarch64-macos)   echo af7972ffd230711ba04ada9b69cc32ce9111d9196ba69538062872faefdbee56 ;;
    x86_64-macos)    echo 6091611f756b28e1a57612b130c196df4b0bb6e22dde5cf5d890578513397daf ;;
    x86_64-linux)    echo 8697bd5e479d4584b14b7eed5c320c80ec4e1d91ebefbb6801e6bf38e9971300 ;;
    aarch64-linux)   echo a85cdfcd22454b8d8550f4b0f0620c45ab51760f302fac7a12bc18a890f70f8c ;;
    x86_64-windows)  echo cb028d44c3d2b85d36a2ed52d41a0ff43a341b1f04c500c56c4524c4eb72b316 ;;
    aarch64-windows) echo 99b215e9a44169eb8d786c33484b963055e1c3dd40f68e14fcc47ae1c84e92c1 ;;
  esac
}
host() {
  local arch os; arch=$(uname -m); os=$(uname -s)
  [[ $arch == arm64 ]] && arch=aarch64
  case $os in Darwin) os=macos;; Linux) os=linux;; MINGW*|MSYS*|CYGWIN*) os=windows;; esac
  echo "$arch-$os"
}
TARGET="${1:-$(host)}"
EXPECTED="$(sha_for "$TARGET")"
[[ -n $EXPECTED ]] || { echo "unsupported target $TARGET" >&2; exit 1; }
EXT=tar.gz; [[ $TARGET == *windows ]] && EXT=zip
DIR="$(cd "$(dirname "$0")/.." && pwd)/bin/$TARGET"
URL="https://github.com/latex-lsp/texlab/releases/download/$VERSION/texlab-$TARGET.$EXT"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
curl -fsSL "$URL" -o "$TMP/archive.$EXT"
ACTUAL=$(shasum -a 256 "$TMP/archive.$EXT" | cut -d' ' -f1)
[[ $ACTUAL == "$EXPECTED" ]] || { echo "checksum mismatch: $ACTUAL != $EXPECTED" >&2; exit 1; }
mkdir -p "$TMP/x" "$DIR"
if [[ $EXT == zip ]]; then unzip -q "$TMP/archive.$EXT" -d "$TMP/x"; else tar -xzf "$TMP/archive.$EXT" -C "$TMP/x"; fi
find "$TMP/x" -type f -name 'texlab*' -exec mv {} "$DIR/" \;
chmod +x "$DIR"/texlab* 2>/dev/null || true
echo "$VERSION $TARGET -> $DIR (sha256 ok)"
