# Version matrix

Pinned versions validated by the M0 spikes (#2–#6) and used by the product from M1-01 (#14). Change a pin only with a reason in the PR. Windows and Linux columns are filled by #12.

**Release age:** every dependency version must be at least two weeks old when it is added or upgraded. pnpm enforces it (`minimumReleaseAge: 20160` in `pnpm-workspace.yaml`, transitive packages included; `pnpm install` rejects a lockfile that breaks it). The versions locked at the bootstrap before the policy (2026-12-04) are listed in `minimumReleaseAgeExclude` at their exact versions until they reach two weeks (2026-12-18). Cargo has no equivalent: check `crates.io` dates by hand in review (`tauri` 2.13.0, `tauri-build` 2.8.0 and `tauri-plugin-dialog` 2.9.0 were also locked under two weeks old and age past it by 2026-12-14).

## Toolchain

| Component | Version | Validated in | macOS 27 arm64 | Windows | Linux |
|---|---|---|---|---|---|
| Rust | 1.100.1 (`rust-toolchain.toml`) | M0-01…05 | ✅ | — | — |
| Node.js | 24.x | M0-01…05 | ✅ (24.21) | — | — |
| pnpm | 12.6.0 (`packageManager`) | M0-01…05 | ✅ | — | — |
| WebView | WebKit (Tauri WKWebView) | M0-01, M0-04 | ✅ 22625.2.8.11.9 | WebView2 — | WebKitGTK — |

## Frontend

| Package | Version | Validated in | Notes |
|---|---|---|---|
| `@tauri-apps/api` / `@tauri-apps/cli` | 2.13.0 | M0-01…05 | |
| react / react-dom | 19.3.1 | M0-01 | |
| vite / `@vitejs/plugin-react` | 8.4.1 / 6.3.1 | M0-01 | `build.target: safari16` |
| typescript | 7.0.2 | M0-01 | typescript-eslint supports TS < 6.1, so lint and format use Biome |
| `@biomejs/biome` | 2.6.8 | M1-01 | lint + format; enforces the shared/ipc boundary and `noExplicitAny` |
| vitest / jsdom / Testing Library | 5.1.1 / 31.0.1 / 16.3.3 | M1-01 | |
| `@codemirror/state` / `view` / `commands` / `language` / `search` | 6.7.6 / 6.44.2 / 6.11.2 / 6.13.1 / 6.7.3 | M0-01 | CSP nonce carrier, literal search (M0-01 findings) |
| `@codemirror/legacy-modes` / `@lezer/highlight` | 6.5.5 / 1.2.5 | M0-01 | sTeX StreamLanguage |
| `@codemirror/merge` | 6.12.3 | M2-04 | Compare view for save conflicts; styles mount through each view's CSP nonce (Playwright CSP test) |
| `@codemirror/lsp-client` | 6.3.1 | M0-02, M3-02 | behind the Rust LSP bridge, over a Tauri channel; pulls @codemirror/autocomplete 6.20.4, @codemirror/lint 6.9.8, marked 15.0.12 |
| pdfjs-dist | 6.5.438 | M0-04, M4-05, M5-01 | local worker; `PDFDataRangeTransport` over binary IPC; in the app since M4-05, the viewer since M5-01 (loaded lazily). Its CMaps and standard fonts are bundled as lazy modules and its JS JPEG 2000/JBIG2 decoders at `pdfjs/wasm/` (`app/vite.pdfjs.ts`), so nothing is fetched by URL; no wasm (`useWasm: false`, CSP without `'wasm-unsafe-eval'`), so its wasm binaries and ICC profile are not shipped and ICC-based colours are drawn with their alternate colour space (not colour-managed, TRD §6). Its optional dependency `@napi-rs/canvas` 1.2.0 (Node only) comes along. M5-04: the SyncTeX transform uses its `PageViewport.transform` (zoom, /Rotate, CropBox); Vitest loads its legacy build in Node to read the recorded PDFs' viewports; Playwright WebKit verified DPR 1 and 2 (`deviceScaleFactor`); the real-window Retina (DPR 2) and external-display (DPR 1) check in WKWebView is the manual macOS run of the M5-04 PR (not yet recorded) |

## Backend (Rust crates)

| Crate | Version | Validated in | Notes |
|---|---|---|---|
| tauri / tauri-build | 2.11.6 / 2.6.3 (CLI 2.13.0) | M0-01…05 | |
| tauri-plugin-single-instance | 2.5.x | M0-05 | must be the first plugin |
| cap-std / cap-fs-ext | 4.0.3 | M0-05 | ProjectFs |
| lopdf | 0.47.0 (`default-features = false`) | M0-04 (0.48), M5-03 | MediaBox/CropBox/Rotate for `artifact_page_boxes`; in the app since M5-03. 0.47.0 (2026-11-04) instead of the spike's 0.48.0, which was published on 2026-12-04 and was under the two-week release age when added; same API for what is used. Brings 21 crates new to the tree, each checked ≥ two weeks old; `rangemap` held at 1.8.0 (1.9.0 is from 2026-11-24) |
| flate2 | 1.1.11 | M5-03 | Reads the `Input:` names of a `.synctex.gz` (already in the tree through lopdf and Tauri; 2026-11-06) |
| vscode-languageserver-protocol / vscode-jsonrpc / -types | 3.18.5 / 10.0.0 / 3.18.5 | M3-02 | Type-only dependencies of lsp-client; held to two-week-old releases by the pnpm policy below |
| url | 2.5.9 | M3-01 | `file:` URIs for the LSP bridge (already in the tree through Tauri) |
| notify | 8.2.2 | M2-05 | Project watcher (FSEvents on macOS, inotify on Linux, ReadDirectoryChangesW on Windows); 9.0.0 skipped: two weeks old and a new major |
| tokio | 1.x | M0-02, M0-03 | process supervision |

## External tools (not redistributed)

| Tool | Version | Validated in | Notes |
|---|---|---|---|
| TexLab (sidecar, GPL-3.0, ADR-0013) | 5.26.0 (`45c3ced`) | M0-02, M3-01 | SHA-256 pinned per target; `scripts/fetch-texlab.sh` puts it in `src-tauri/binaries/` (Tauri `externalBin`) |
| TeX Live | 2026 (MacTeX 2026.0324) | M0-03, M4-03 | latexmk 4.88, pdfTeX 1.40.29, XeTeX 0.999998, LuaHBTeX 1.24.0; the runner's real-TeX tests (`crates/infrastructure/tests/latexmk_real.rs`) run against it locally and skip without TeX (CI) |
| biber | 2.21 | M0-03 | universal binary broken on macOS 27 `lipo`: detected as invalid (M0-05); a Build that needs it fails with `TOOL_FAILED` naming `biber` (M4-03) |
| SyncTeX CLI | 1.5 | M0-04, M5-03 | "SyncTeX command line utility, version 1.5" (usage banner: client 1.21), TeX Live 2026; it has no `--version` flag, so detection probes `synctex help`. Run by `sync_forward`/`sync_inverse` (M5-03); the real-TeX tests (`crates/infrastructure/tests/synctex_real.rs`) and the recorded outputs (`tests/fixtures/synctex-geometry/recorded/`) use it |
