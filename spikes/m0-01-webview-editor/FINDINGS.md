# M0-01 findings — Tauri 2 + React 19 + CodeMirror 6 in native WebViews

Issue: #2 · Status: **macOS done (automated and manual checks pass); Windows/Linux pending.** Throwaway spike; nothing here is production code.

## Version matrix (macOS)

| Component | Version |
|---|---|
| macOS | 27.2.1, arm64 (Apple Silicon) |
| WebView (WKWebView / WebKit) | 22625.2.8.11.9 |
| Tauri / wry / tao | 2.13.0 / 0.58.2 / 0.38.0 |
| Rust | 1.100.1 |
| Node / pnpm | 24.21.0 / 12.6.0 |
| React / React DOM | 19.3.1 |
| Vite / @vitejs/plugin-react | 8.4.1 / 6.3.1 |
| TypeScript | 7.0.2 (`tsc --noEmit` passes) |
| CodeMirror | state 6.7.6, view 6.44.2, language 6.13.1, commands 6.11.2, search 6.7.3, legacy-modes 6.5.5 |

## How to run

```sh
pnpm install
pnpm selftest                       # dev build: self-test runs in the WebView, prints SELFTEST_REPORT, exits
pnpm tauri build --no-bundle        # release binary with the real CSP
SPIKE_AUTORUN=1 SPIKE_EXIT_AFTER_REPORT=1 src-tauri/target/release/spike-m0-01
pnpm tauri dev                      # interactive, for the manual checks
```

## Automated results (release build, strict CSP)

13/13 pass — evidence in [`reports/macos-arm64-release.json`](reports/macos-arm64-release.json) and [`.log`](reports/macos-arm64-release.log).

| Check | Result |
|---|---|
| LF file round-trips byte-identical | pass |
| CRLF file round-trips byte-identical, no stray `\r` in the document | pass |
| Mixed EOL detected (save must warn: normalized) | pass |
| BOM preserved | pass |
| Unicode insert (accents, combining marks, ZWJ emoji, flags, astral math, CJK) | pass |
| Cursor and Backspace move by grapheme cluster (👩‍🔬 = 5 UTF-16 units, 🇲🇽 = 4, e+◌́ = 2) | pass |
| Undo/redo of isolated changes | pass |
| Replace-all is undoable as one step | pass |
| sTeX and BibTeX highlighting produce styled tokens | pass |
| Drawn selection is visible (nothing opaque on top), light/dark, single/multi-line | pass |
| Light/dark theme switch via compartment | pass |
| CodeMirror styles apply under `style-src 'self'` (no `unsafe-inline`) | pass |
| Typing latency, 5 000-line document: p50 12 ms, **p95 13–18 ms** across runs, max ≤ 22 ms (NFR-01 target p95 ≤ 50 ms) | pass |

Latency is measured as dispatch → next animation frame, inside the WebView, at 60 Hz with DPR 1. It approximates keystroke-to-paint, and the results are quantized to frames.

## Findings that change the plan or the code

1. **CodeMirror under a strict CSP needs the Tauri style nonce.** With `style-src 'self'`, CodeMirror's runtime styles are blocked: the editor lays out broken and themes don't apply. Fix: put an empty `<style>` in `index.html`; Tauri replaces it with its per-load nonce (`__TAURI_STYLE_NONCE__` → `'nonce-…'` in the CSP), and the app passes that nonce to `EditorView.cspNonce`. That keeps the TRD §9 CSP without `unsafe-inline`. Dev mode (Vite devUrl) does **not** enforce the CSP, so CSP regressions only show up in release builds; CI needs a release-build smoke test.
2. **Search must be literal by default.** In non-literal mode CodeMirror treats `\` sequences as escapes, so searching or replacing `\foo` silently does nothing. Configure `search({ literal: true })`. Also, `setSearchQuery`/`replaceAll` are no-ops unless the `search()` extension is in the state.
3. **EOL preservation is doable inside CodeMirror.** For pure-CRLF files, set `EditorState.lineSeparator` to `"\r\n"` and serialize with `state.sliceDoc()`; the bytes round-trip identically. LF and mixed files use the default; mixed files get normalized, and the save flow must warn (TRD §3).
4. **rAF stops while the window is hidden or occluded.** Anything driven by frames (render-time measurements, possibly the PDF viewer's lazy rendering) stalls in background windows. Tests must tolerate it, and an unbundled binary launched from a terminal opens *behind* other windows unless it calls `set_focus()`.
5. **Two `style-src-attr` CSP violations from React DOM at boot**, with no visible effect. Investigate in M1, before tightening the CSP further.
6. **The active-line background must be translucent.** CodeMirror draws the selection in a layer *under* the text, so an opaque `.cm-activeLine` background hides the selection on the cursor's line. That's the whole selection when it stays within one line, and it was caught in the manual check. Overriding the selection color also needs the same selector shape as CodeMirror's base theme (`&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground`), or the default color wins. The `selection-visible` self-test now guards both.
7. TypeScript 7.0.2 and Vite 8 work with this setup. Vite warns about a chunk over 500 kB (CodeMirror + React in one chunk), which isn't relevant for a desktop app.

## Manual checks (`pnpm tauri dev`)

Run by the project owner on macOS 27.2.1. Everything passed except text selection, which wasn't visible while selecting. It was fixed per finding 6 and the re-check passed.

- [x] Dead key: Option+E then E types é
- [x] Option+N then N types ñ; ¿ and ¡
- [x] Emoji picker (Ctrl+Cmd+Space) inserts 👩‍🔬
- [x] IME composition (e.g. Japanese Romaji) commits correctly; one undo removes it
- [x] Arrows move over 👩‍🔬 and 🇲🇽 as one character; Backspace deletes the whole cluster
- [x] Cmd+Z / Cmd+Shift+Z
- [x] Cmd+F search, replace all, Cmd+Z restores
- [x] Theme Light/Dark; System follows a macOS appearance change
- [x] Copy Unicode to another app and paste it back unchanged
- [x] Trackpad scroll and text selection feel native (selection was invisible at first; fixed and re-checked)

## Not covered yet

- **Windows (WebView2) and Linux (WebKitGTK):** not run, because no machines are available in this session. They are required before declaring those platforms supported (ADR-0014), but they don't block v1.0 on macOS.
- DPR 2 (Retina) was not exercised. The test machine reported DPR 1; M0-04 covers DPR for SyncTeX geometry.
- Bundled `.app` (signing/notarization) is out of scope here (M9).
