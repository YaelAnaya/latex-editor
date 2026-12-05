# M0-02 findings — TexLab sidecar, LSP transport and restricted mode

Issue: #3 · Status: **macOS done.** Finding 1 was accepted as a v1.0 limitation and recorded in ADR-0011. Throwaway spike; nothing here is production code.

## What was built

```text
spikes/m0-02-texlab-lsp/
├── scripts/fetch-texlab.sh   # pinned TexLab v5.26.0, SHA-256 per target
├── bridge/                   # Rust crate `lsp-bridge`
│   ├── src/framing.rs        # Content-Length framing (bytes, 64 MiB cap)
│   ├── src/policy.rs         # method allowlist + Project Folder confinement (symlink-aware)
│   ├── src/docs.rs           # open-buffer mirror (UTF-16 incremental edits) for replay
│   ├── src/lib.rs            # Bridge: lifecycle, id remapping, server-request answers, filters, restart
│   └── tests/texlab.rs       # integration tests against real TexLab
├── app/                      # Tauri 2 + React + CM6 + @codemirror/lsp-client over IPC
└── licenses/                 # TexLab GPL-3.0 text + bundling notice / source offer
```

```text
CodeMirror ── @codemirror/lsp-client ── Transport(invoke lsp_send / Channel) ──▶ Bridge ──stdio──▶ TexLab
                                                                       policy ▲   ▲ answers server requests
                                                                     filters  │   │ restart + replay
```

## Versions

TexLab 5.26.0 (commit `45c3ced`), @codemirror/lsp-client 6.3.1, Tauri 2.13.0, macOS 27.2.1 arm64, WebKit 22625.2.8.11.9, Rust 1.100.1. No TeX distribution installed.

## Results

**Bridge: 13/13 (4 unit + 9 against real TexLab)** ([`reports/bridge-tests-macos-arm64.log`](reports/bridge-tests-macos-arm64.log))

| Check | Result |
|---|---|
| Framing counts bytes (UTF-8), rejects missing length | pass |
| Policy: confinement incl. `..` and symlink escape; denied methods | pass |
| UTF-16 offsets and incremental edits in the buffer mirror | pass |
| Completion: user macro (`\myvec`), citation keys, labels from another file | pass |
| Completion works with only a chapter open (TexLab discovers `main.tex`/`refs.bib`) | pass |
| Hover, definition (cross-file), references (multi-file), documentSymbol | pass |
| `workspace/executeCommand`, `textDocument/build`, `forwardSearch`, `formatting` denied; external `didOpen`/requests denied | pass |
| Kill TexLab → restart (generation 1→2) → **unsaved** buffer replayed | pass |
| No build/lint/format tool spawned (fake tools on PATH) | pass (see finding 2) |
| External includes: locations and diagnostics filtered by the bridge | pass (see finding 1) |
| Diagnostics clamped to the client document | pass |

**App, in the WebView, release build with strict CSP: 10/10, 0 JS errors** ([`reports/macos-arm64-app-release.json`](reports/macos-arm64-app-release.json))

| Check | Result |
|---|---|
| Completion in the editor: macro, citation, label from another file | pass |
| Hover + sanitizer (`<script>`, `onerror`, `<img>`, `href` stripped) | pass |
| F12 jump to definition into another file (`Workspace.displayFile`) | pass |
| References across files (request) | pass |
| Diagnostics rendered | pass |
| Policy error surfaces as a rejected request | pass |
| Restart replays the unsaved buffer; lsp-client never notices | pass |
| Completion round trip (IPC → bridge → TexLab → back): p50 1 ms, **p95 1 ms** (NFR-02 ≤ 500 ms) | pass |

## Decision: adapter

**Use `@codemirror/lsp-client`** with a Tauri `Transport` (JSON strings over `invoke` + `Channel`) and our own `Workspace`. The Rust bridge is the security boundary and owns the lifecycle:

- The client's `initialize`/`shutdown` are answered by the bridge from its own handshake, so restarts and replays are invisible to the client.
- Every client message is checked (method allowlist, `textDocument.uri` inside the Project Folder); request ids are remapped; server→client requests (`workspace/configuration`, `applyEdit`, dynamic registration) are answered by the bridge, never forwarded.
- Responses are normalized for the client: `LocationLink` → `Location`, external locations dropped, completion `command`s stripped, diagnostic ranges clamped.
- Product UI keeps ownership where the library falls short: the references panel (bottom panel per the UX brief) and multi-file/tab management.

Rejected: a hand-written CM6 adapter + thin client. It would duplicate what lsp-client already does (sync, versioning, completion/hover/diagnostics glue) for no security gain, because the security boundary is the bridge either way.

## Findings

1. **TexLab reads files outside the Project Folder on its own. Accepted for v1.0 and recorded in ADR-0011; OS sandbox deferred.** With `\input{/abs/path}` or `\input{../outside}`, the external file's labels and macros appear in completion (and can appear in hover). The bridge filters what it can see — external locations and diagnostics never reach the UI — but it cannot stop TexLab's own disk reads. ADR-0011's "URIs restricted to the Project Folder" holds for the protocol, not for the server process. Nothing leaves the machine (no network, no execution), but a project can make the editor display content of other local text files the user can read.
2. **TexLab runs `tectonic --version` at startup** (distribution detection) through PATH. No build, lint or format tool runs under the restricted settings. With an empty PATH (what the spike uses without Trust) nothing runs at all. **Windows risk:** the process cwd is the Project Folder, and Windows searches the cwd for executables, so a project could plant `tectonic.exe`. The bridge now spawns TexLab with the temp directory as cwd (ADR-0011); the product must also use absolute tool paths.
3. **TexLab 5.26 returns no command completions at the very end of a document without a trailing newline** (0 items vs 20 with `\n`). The bridge works around it by giving the server copy one extra trailing `\n`, which keeps all client positions valid. Report upstream.
4. **@codemirror/lsp-client doesn't validate server ranges:** a diagnostic on a line past the end throws `RangeError` in the editor. The bridge clamps diagnostics to the client document, which the EOF workaround also needs.
5. **@codemirror/lsp-client only follows `Location`**, not `LocationLink` (`jumpToOrigin` reads `loc.uri`). The bridge normalizes.
6. **lsp-client's references panel can't show results in unopened files** (`Cannot map from a file that's not in the workspace`). The product renders references itself.
7. lsp-client's default request timeout is 3 s; the spike uses 10 s (TRD initial timeout). Its Markdown docs go through `marked`, so `sanitizeHTML` (DOMPurify with a strict allowlist) is mandatory.
8. Completion `label` from lsp-client is TexLab's `filterText` (e.g. `knuth1984 @book Knuth…`); match on `displayLabel` in tests and UI code.

## Licensing (ADR-0013)

TexLab is GPL-3.0. [`licenses/TEXLAB-NOTICE.md`](licenses/TEXLAB-NOTICE.md) records version, commit, license text and the source offer; it and [`licenses/texlab-LICENSE.txt`](licenses/texlab-LICENSE.txt) must ship inside the bundle (M9).

## Not covered

- Windows/Linux runs and the Windows cwd hardening of finding 2.
- Package/class completion from a TeX distribution (none installed; M0-03 installs one).
- Large-workspace behaviour (1 000 files, NFR-02) — M9 performance work.
