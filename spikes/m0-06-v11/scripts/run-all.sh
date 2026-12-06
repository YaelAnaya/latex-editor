#!/usr/bin/env bash
# Runs every M0-06 test suite and writes the logs to reports/.
# Usage: spikes/m0-06-v11/scripts/run-all.sh   (from anywhere)
set -uo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
reports="$here/reports"
suffix="macos-arm64"
mkdir -p "$reports"
export PATH="$HOME/.cargo/bin:$PATH"
status=0

{
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "os: $(sw_vers -productName 2>/dev/null) $(sw_vers -productVersion 2>/dev/null) $(uname -m)"
  echo "rust: $(rustc --version)"
  echo "node: $(node --version)  pnpm: $(pnpm --version)"
  echo "git: $(/opt/homebrew/bin/git --version 2>/dev/null || git --version)"
  echo "pdflatex: $(/Library/TeX/texbin/pdflatex --version 2>/dev/null | head -1)"
  echo "bibtex: $(/Library/TeX/texbin/bibtex --version 2>/dev/null | head -1)"
  echo "ghostscript: $(gs --version 2>/dev/null)"
  echo "playwright webkit: $(cd "$here/web" && ./node_modules/.bin/playwright --version)"
} > "$reports/environment.txt"

echo "== Rust: bibspan"
(cd "$here" && cargo test -p bibspan -- --nocapture --test-threads=1) > "$reports/bib-tests-$suffix.log" 2>&1 || status=1
tail -3 "$reports/bib-tests-$suffix.log"

echo "== Rust: gitpolicy"
(cd "$here" && cargo test -p gitpolicy -- --nocapture) > "$reports/git-tests-$suffix.log" 2>&1 || status=1
grep -E "^test result" "$reports/git-tests-$suffix.log"

echo "== Web: typecheck + vitest (serializer, wrappers, real pdflatex)"
(cd "$here/web" && ./node_modules/.bin/tsc --noEmit && ./node_modules/.bin/vitest run) > "$reports/web-vitest-$suffix.log" 2>&1 || status=1
tail -6 "$reports/web-vitest-$suffix.log"

echo "== Web: Playwright WebKit (MathLive under the Tauri CSP)"
(cd "$here/web" && ./node_modules/.bin/playwright test) > "$reports/web-playwright-webkit-$suffix.log" 2>&1 || status=1
tail -4 "$reports/web-playwright-webkit-$suffix.log"

exit $status
