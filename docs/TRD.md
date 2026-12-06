# Technical Requirements Document (TRD)

**Version:** 0.1.0 · **Status:** proposed architecture, subject to compatibility spikes

## 1. Architectural decisions

Local-first desktop application: Tauri 2 + React SPA + Rust. Hexagonal architecture in the backend (domain → application → ports; infrastructure implements ports; IPC composes adapters). Modular monolith, not microservices. One application process and supervised child processes. Single-instance app: one window, one Workspace; opening another Project closes the current one through the close flow. A per-Project Folder lock is kept as a defense against other copies of the app: an OS advisory lock (`File::try_lock`) on `<app data>/locks/<sha256(canonical path)>.lock`, never inside the Project Folder and never stale after a crash; single instance via `tauri-plugin-single-instance`, registered first (verified in M0-05). No local HTTP server or WebSocket; Tauri IPC for requests and events. No SSR. Frontend views and services do not access the filesystem or spawn processes directly.

| ADR | Decision | Rationale / consequence |
|---|---|---|
| ADR-01 | Tauri 2 instead of Electron | Rust controls native access; the per-platform WebView requires real compatibility testing. |
| ADR-02 | CodeMirror 6 + StreamLanguage(sTeX) + BibTeX adapter | Extensible, modular editor; highlighting is not the same as semantic parsing. Validate Unicode, math delimiters and BibTeX. |
| ADR-03 | TexLab sidecar over stdio | Reuse LaTeX and BibTeX semantics; negotiate LSP capabilities, avoid reimplementing a full analyzer. |
| ADR-04 | External TeX Live + latexmk + installed engines | Compatibility with the ecosystem and bibliography; do not bundle a full distribution. Tectonic is not used in the MVP; evaluate at a later stage. |
| ADR-05 | Build orchestration in Rust | Single owner of the process, cancellation and queue; disable TexLab's automatic build and external forward search. |
| ADR-06 | PDF.js + synctex CLI | Controllable viewer and accessible coordinates, with conversions and regression fixtures. |
| ADR-07 | SQLite for metadata + filesystem for the document | Portable Projects; transactional recovery; do not duplicate content except Recovery Drafts. |
| ADR-08 | Local Git CLI | Reuses installed behavior, no libgit2 or own credentials; run only on an explicitly authorized repo. |
| ADR-09 | MathLive + own tabular serializer | Avoid building a math editor from scratch; tables of bounded scope with deterministic output. |
| ADR-10 | State with a single owner | CodeMirror buffers; Zustand UI; Query IPC queries; Rust processes and persistence. No replicating text in stores or cache. |
| ADR-0011…0016 | See `docs/adr/` | Trust only blocks execution; persistent incremental Build; Apache-2.0 license; v1.0 scope and macOS first; shell-escape/latexmkrc; signed distribution. They prevail over this document in case of contradiction. |

## 2. Components and responsibilities

```mermaid
flowchart TB
  subgraph WebView[Frontend Tauri]
    Routes[App routes / workspace composition]
    CM[EditorState + EditorView]
    PDF[PDF.js worker + virtual viewer]
    Panels[Outline / Problems / Logs / Git / Bib]
    Builders[Equation / Table builders]
    Client[Typed IPC client]
    Routes --> CM & PDF & Panels & Builders
    CM & PDF & Panels & Builders --> Client
  end
  Client <-->|invoke / channels / events| IPC[Command handlers]
  IPC --> UseCases[Application services]
  UseCases --> Domain[Domain models + policies]
  UseCases --> Ports[Ports]
  Ports --> FS[ProjectFS + notify]
  Ports --> DB[SQLite repositories]
  Ports --> PM[Process supervisor]
  PM --> TL[TexLab]
  PM --> LM[latexmk]
  PM --> ST[SyncTeX]
  PM --> GT[Git]
  LM --> TEX[TeX engine / BibTeX / Biber]
```

Backend: modules `workspace`, `documents`, `language`, `build`, `artifacts`, `synctex`, `bibliography`, `git`, `sessions`, `toolchain`, `settings`. Services share the interfaces `ProjectFs`, `ProcessRunner`, `SessionRepository`, `ArtifactStore`, `LanguageTransport`, `Clock`. Workspace operation locks serialize disk mutations and snapshot preparation; never hold a lock during compilation. Blocking I/O in workers; async Tokio for supervision. Frontend organized by feature; high-level components do not import infrastructure except through a composition adapter. Routes `/`, `/workspace/:projectId`, `/settings`; no route per tab. React Router controls application navigation; high-frequency actions go via commands/EditorView, not per-keystroke loaders. React integrates imperative APIs through lifecycle extensions/adapters, not text synchronization through global effects.

## 3. Files and sessions (FR-01/02/12)

- Project = existing canonical Project Folder + active Main Document (relative `rootTex`, validate `.tex`). There may be several candidate Main Documents; one active at a time. `% !TEX root` in the active file resolves which Main Document is compiled and makes it the active one visibly; `% !TEX program` is accepted only if it names an engine on the allowlist; magic comments are read, never executed. Minimal `main.tex` template with `babel` for the interface language, optional `references.bib` and `.gitignore` only if the user chooses Git; a Project created from a template is born with Trust. Do not create a mandatory proprietary manifest. Discover candidates using `\documentclass` as a heuristic, never silently choose among several. Main Document configurable even if the active file is a chapter.
- `ProjectId` identifiers are UUIDs and paths are normalized relative paths; the backend validates membership by canonicalizing the Project Folder and the existing ancestor. Reject `..`, absolute paths, symlinks/reparse points outside the Project Folder and operations on `.git`, cache or known secrets; test the TOCTOU race and platform behavior. All Project file access goes through capability handles (cap-std `Dir`): resolution one component at a time relative to directory handles, `O_NOFOLLOW` on the final component, writes as temp file + rename inside the same parent handle; canonicalize-and-compare is exploitable and not used (verified in M0-05). Lexical rules are portable: also reject `:`, Windows device names, trailing dot/space, control characters and `.git` in any case. Symbolic links are listed as non-editable in the MVP. Do not follow symlinks when copying the snapshot. Do not run commands based on path content through a shell.
- Reading returns UTF-8, BOM/EOL, SHA-256 hash, revision. Reject binaries. Non-UTF-8 files open read-only with an explicit "Convert to UTF-8" action (confirmed rewrite of that file only, warning about `inputenc`); they are not edited while preserving another encoding. Saving uses hash compare-and-swap, a temporary write in the same directory, flush and OS-specific atomic replacement; preserve reasonable permissions, BOM and original EOL (warning when normalizing mixed EOL). Do not promise multi-file atomicity: `save_all` returns a per-file result; if any fails, do not build. Saving after undo still updates the revision. Detect conflicts before and after writing where possible; the watcher invalidates cache and is not the sole authority. Do not delete/rename with dirty buffers without an explicit choice.
- `notify` watcher with 150–300 ms debounce; group events, discard own temporary files, rescan the tree on overflow, invalidate by path; recognize own writes by hash, not by time. An external change to a clean buffer reloads while preserving position where possible; if dirty, conflict with base/disk/buffer diff and actions to reload or keep/save with an explicit current hash. Concurrent third-party changes cannot be fully avoided; preserve a recovery copy.
- Recovery Drafts are saved in SQLite with base hash, text and buffer revision, 1 s debounce and flush on normal close; ack to the frontend. On successful save, delete the Recovery Draft only if the revision matches and there is no later edit. Restore selection, basic tab history and layout; undo history is not guaranteed after restart. A conflicting recovery never overwrites disk automatically.

## 4. LSP (FR-03/04/05/09/10)

TexLab: 1 process per Workspace, with or without Trust (ADR-0011): without executors (build, forward search, external linters) and with protocol URIs restricted to the Project Folder. The bridge rejects external URIs and drops external locations and diagnostics, but TexLab's own reads of externally included files are an accepted v1.0 limitation (ADR-0011). Run the signed/verified sidecar where applicable, with a `cwd` outside the Project Folder, an empty PATH without Trust, and a bounded environment. Disable the server's build-on-save, external forward search and automatic external linter; validate the exact configuration of the pinned TexLab. Do not expose arbitrary JSON-RPC from the UI: method allowlist and URI/capability validation. Reject `workspace/executeCommand`, unsupported dynamic registration and external filesystem operations; answer `workspace/configuration` with controlled settings.

```mermaid
sequenceDiagram
  participant C as CodeMirror
  participant R as Rust LSP bridge
  participant T as TexLab
  R->>T: initialize (rootUri, capabilities)
  T-->>R: server capabilities
  R->>T: initialized
  C->>R: didOpen(text, version=1)
  R->>T: textDocument/didOpen
  C->>R: didChange(version=2)
  R->>T: textDocument/didChange
  C->>R: completion(uri, position, version=2)
  R->>T: textDocument/completion
  T-->>R: CompletionList
  R-->>C: requestId + version + items
  T-->>R: publishDiagnostics
  R-->>C: diagnostics event
```

- `Content-Length` framing in UTF-8 bytes, JSON-RPC 2.0, stdout exclusively protocol, stderr limited logs. Correlation by request ID, initial timeout 10 s, `$/cancelRequest` cancellation, backpressure; handle known server requests and notifications. `shutdown`/`exit` on close; kill on timeout. Restart with 1/2/4 s backoff and a maximum of 3 attempts; resend open buffers with current text and a new generation. States `stopped|starting|ready|degraded|failed`.
- Negotiate `textDocumentSync` (full/incremental); default to UTF-16 positions if there is no negotiation, advertise only UTF-16 initially. Convert CodeMirror↔LSP offsets (line/character zero-based), LSP↔SyncTeX (one-based lines). Test emoji, combining characters, CRLF and end of line. File URIs via a URL library, do not concatenate `file://` manually, test Windows drive letters and percent encoding.
- `@codemirror/lsp-client` adapter if the spike confirms integration over IPC transport and capabilities; alternative: CodeMirror completion/hover/lint adapters + thin client, do not reimplement the full protocol on both sides. `didOpen/didChange/didSave/didClose`, maintain order per document. Monotonic versions per generation. Responses are discarded if version/doc/generation changed; diagnostics without a version are labeled as potentially stale after a new edit until refresh. The UI sanitizes hover Markdown and shows a plaintext fallback. Completion supports text/snippets and additional non-overlapping edits within the document, validates ranges and applies them in one transaction. Do not run commands included in completion; do not apply multi-file edits without approval (out of MVP).
- `definition`, `references`, `documentSymbol`, `completion`, `hover` only if the capability is negotiated. Normalize `Location`/`LocationLink` and `DocumentSymbol`/`SymbolInformation`. Outline of the active document; if necessary, a limited section parser respecting comments/verbatim with debounce and a fallback label. Do not promise a global semantic outline. External navigation blocked (show an informational path). If an essential capability is missing in the pinned release, fix the adapter or choose a compatible version before release; do not count disabled functionality as approved.

## 5. Build pipeline (FR-06/09)

### Policy

Save all dirty buffers before a manual/automatic build; automatic mode triggers after successful saves or confirmed external changes, not on every keystroke. 800 ms debounce, configurable (300–3000). Separate auto-save option, disabled by default. Manual compiles the resolved Main Document (magic comment of the active file or, if there is none, the configured Main Document — owner decision, M4-01); auto build enabled by default in Projects with Trust; auto-save disabled. Do not use `latexmk -pvc` to avoid duplicating watchers and process control. One active build per workspace; coalescing keeps a single pending request with the most recent revision. A manual build during execution queues the most recent build; cancel discards pending ones by default. Results include `buildId`, hash manifest and root/engine; do not promote a canceled result or one from a closed workspace.

### Snapshot and execution

To avoid compiling files that change mid-run and to keep auxiliaries from mixing with source, sync the Project's inputs by hash into a persistent build directory per Main Document `appCache/projects/<projectId>/main/<mainKey>/src` (copy only what changed, delete what was removed), with a persistent output directory `_latex-editor-out` that keeps auxiliaries between Builds (ADR-0012). The output directory lives inside the snapshot, next to the Main Document (`src/<Main Document dir>/_latex-editor-out`), because `openout_any=p` only lets TeX write inside the cwd tree; the sync never copies into or deletes from it. On success, copy the PDF and SyncTeX to `appCache/projects/<projectId>/artifacts/<buildId>/`, immutable. The explicit action "Clean and rebuild" empties the output directory (only it) in the next Build's `preparing` phase. Exclude `.git`/`.hg`/`.svn`, `_latex-editor-out` (a file or folder of that name, in any letter case) and `node_modules` at any depth (names compared ASCII-case-insensitively), the app cache when it lies inside the Project Folder, OS metadata (`.DS_Store`, `Thumbs.db`, `desktop.ini`), our own atomic-save temp files, symlinks, sockets, FIFOs and devices, and names no Project path can address; do not exclude legitimate `.pdf` assets by extension (M4-02, ADR-0012). The sync also removes from the snapshot anything a previous Build wrote outside the output directory and re-copies a source a Build overwrote. Copy with initial limits of 10,000 files/512 MiB (`LIMIT_EXCEEDED`) and cancellation; verify hashes before/after and retry once if the source mutated, then fail with a retryable `CONFLICT`. The verify pass trusts size + mtime for a file only when its mtime is more than 2 s older than the pass (coarse-mtime volumes record whole seconds); between Builds, a source whose content changed with the same size and an mtime restored to the old value is not detected until it changes again (the snapshot's own copies are checked by size + nanosecond mtime on the cache volume). Project paths that differ only in letter case (or in Unicode normalization, detected when the cache volume folds them) fail with `PATH_DENIED` instead of overwriting each other in the cache. Snapshot preparation runs under the workspace operation lock (per Project), released before compiling. Save a path/hash manifest and the original/snapshot root (BACKEND_SCHEMA §6). The snapshot is not a sandbox: TeX writes are confined with `openout_any=p`, but TeX Live does not confine reads (`openin_any=p` has no effect on `\input`/`\openin`, verified in M0-03), so a Build can read any file the user can read; this is why Builds require Trust (ADR-0011). `cwd` = the Main Document's directory in the snapshot (latexmk `-cd`), so `\input` paths resolve relative to the Main Document as in other LaTeX tools; for a root-level Main Document this is the snapshot root (verified in M0-03). Main Document path validated and project-relative. Do not allow arbitrary dependencies outside the Project except packages from the trusted distribution; fixtures verify detectable escapes, they do not guarantee full TeX containment.

Conceptual argv example for pdfLaTeX (no intermediate shell):

```text
latexmk -norc -pdf -synctex=1 -interaction=nonstopmode -file-line-error -halt-on-error -outdir=_latex-editor-out -latexoption=-no-shell-escape -cd <root.tex>
```

The argv is defined exclusively in the application's trusted code; the only project-derived value is the validated Main Document path (prefixed with `./` if it starts with `-`, because latexmk does not accept `--`). latexmk 4.88 has no shell-escape option of its own, so the engine flag goes through `-latexoption=` (applies to every engine); the environment also sets `shell_escape=f|p`. Use `-xelatex` and `-lualatex` with the same options. If the Project enabled restricted shell-escape (requires Trust and a second confirmation), substitute `-latexoption=-shell-restricted` (TeX Live allowlist); full shell-escape does not exist in v1.0 (ADR-0015). Disable rc with `-norc` (if a `.latexmkrc` exists in the Project Folder, warn that it is ignored), clear the environment and pass only `PATH` (TeX bin, Perl, system dirs), `HOME`, `USER`, `LANG`, `openout_any=p`, `shell_escape` and `max_print_line`; use the absolute path of validated tools and avoid auto-install package managers. BibTeX/Biber delegated to latexmk when required. Do not implement free-form arguments, custom rc or scripts. Log the redacted command and version, without tokens/sensitive variables. In a Windows environment, test TeX Live/Perl wrappers and job objects. If policy cannot be enforced with the chosen engine, mark it unsupported until resolved.

### Lifecycle and results

```mermaid
stateDiagram-v2
  [*] --> idle
  idle --> preparing: request
  preparing --> running: snapshot valid
  preparing --> failed: validation error
  running --> validating: exit 0
  running --> failed: exit nonzero / timeout
  validating --> succeeded: PDF validated + pair registered
  validating --> failed: corrupt artifact
  preparing --> canceled: cancel
  running --> canceling: cancel
  canceling --> canceled: process tree stopped
  succeeded --> idle
  failed --> idle
  canceled --> idle
```

Timeout configurable, 120 s by default (limit 30–600 s), bounded stdout/stderr and streaming per channel; 20 MiB log per build with a truncation indicator, virtualized panel. Use a byte reader tolerant of console encoding, keep lines without diagnostics. Parse `file:line:` patterns and `!` blocks, warnings, `l.N` lines, file stack if reliable; normalize to original paths through the manifest and label accuracy. Do not infer a false location. Keep `lsp` and `build` sources separate; deduplicate only in presentation by fingerprint. Timeout/cancellation: on POSIX freeze (`SIGSTOP`) and snapshot the descendant tree, then `SIGTERM` the process group and every snapshot pid, wait and escalate to `SIGKILL` (a group-only kill misses `setsid()` descendants; a double-forked daemon remains out of reach, M0-05); on Windows a Job Object with kill-on-close; test child processes. If exit 0, verify PDF and SyncTeX (do not require SyncTeX to accept the PDF if the engine does not produce it; mark sync unavailable and fail the fixture gate). Publish a candidate; the frontend confirms PDF.js opened it before promoting the Last Good Artifact of that Main Document. Keep the PDF+SyncTeX pair immutable from the same build. If PDF.js fails, retain the last valid one. Stale: if any file on disk differs from the manifest, show the PDF as out of date; unsaved buffers do not count. Retain the last valid one, the active candidate and up to 3 recent builds or a configurable 1 GiB quota; never delete an open Artifact or modify sources; sweep on close/start.

## 6. PDF and SyncTeX (FR-07/08)

PDF.js `pdfjs-dist` with a local worker and identical version, lazy rendering of viewport ±2 pages, render task cancellation, text layer, zoom 25–400%, fit width/page, text search with cancellation, navigation, external links with confirmation. No PDF JavaScript execution, attachments or automatic actions. Obtain bytes through PDF.js `PDFDataRangeTransport` fed by a binary IPC command `pdf_range(artifactId, begin, end)` (raw `ArrayBuffer`, no base64/JSON); no custom URL scheme (decided in M0-04: through a Tauri custom scheme PDF.js's initial full GET moves the whole file before ranges start, while IPC ranges read 10 MB of an 86 MB PDF for page 1). Initial limit 100 MiB and a clear message for larger PDFs. The viewer releases the document on replacement with `loadingTask.destroy()` (pdfjs-dist 6 has no `PDFDocumentProxy.destroy()`); keeps page and normalized offset. Do not grant global `file://` access.

- Forward: cursor → snapshot path + one-based line, one-based column or documented fallback value → `synctex view -i <line>:<column>:<snapshotPath> -o <pdfPath>` → results (page, x/y, width/height). Test the exact format and output keys in the pinned binary, including multiple boxes. Highlight the best result; allow cycling through alternatives. SyncTeX boxes are whole lines and no engine records columns (`Column:-1`), so the highlight is the line box. If the box lies outside the page's visible CropBox, say so instead of scrolling.
- Inverse: Alt+Click gesture (plus accessible action) on a page → page-relative CSS coordinate, not DPR-scaled canvas pixel → inverse of the PDF.js viewport → SyncTeX top-left system, with rotation, cropBox and unit correction → `synctex edit -o <page>:<x>:<y>:<pdfPath>` → path/line/column → manifest → original file. Do not assume `y = height - y` for rotated PDFs/crop boxes; centralize the transformation and calibrate fixtures. SyncTeX's origin is the MediaBox top-left, which PDF.js does not expose (`page.view` is the CropBox), so the backend sends `{media, crop, rotate}` per page with the Artifact; DPR only scales the canvas, never the transform (verified in M0-04). Normalized coordinates in the contract; one-based page.
- Both directions verify the hash of the relevant file against the manifest of the last PDF, including unsaved edits and external changes; on a mismatch, block the exact jump and offer to save/build, keeping the PDF. If the output is ambiguous, show alternatives; with no match, do not jump. Do not navigate outside the Project Folder. No synchronization loops: explicit actions only. Tests: pages 1/2, `\input`, Unicode, zoom 50/100/200%, rotation 0/90/180/270°, DPR 1/2, non-null cropBox; visual tolerance ≤10 pt in fixture and jump to the expected line (±1 if the engine documents that imprecision).

## 7. Bibliography and builders (FR-11/13/15) — v1.1

Bibliography: index the Main Document's Bibliography Set (`.bib` files referenced by `\bibliography{}`/`\addbibresource{}`) and keys from open buffers (prefer buffer over disk), parser with ranges and support for braces, quotes, `@string`, concatenation and unknown entries; the spike selects a maintained library or a conservative parser that does not reserialize everything. Show partial results with a parse warning. Add `@article`, `@book`, `@inproceedings`, `@misc` at the end of the selected file as a buffer edit with preview, check for collisions in the Bibliography Set; if there is none, offer to create and link one, warning about the required preamble line; do not directly modify a file that has a dirty buffer. Insert `\cite`, `\parencite` or `\textcite` only by choice, with a package warning. Unknown keys and fields are preserved. Bibliography compilation is latexmk's responsibility.

Equations: local MathLive web component (bundled fonts/assets), extract LaTeX through getValue; preview and wrappers inline `\(...\)`, display `\[...\]`, numbered `equation`. Matrices/align may require `amsmath`; warn, do not insert the package automatically. Insertion only: existing formulas are not edited (no round-trip of arbitrary macros). Save an anchor `{path, version, selectionRange}` when opening the builder; revalidate on accept. Tables: row/cell model, align l/c/r, plain/grid/booktabs style, optional header, caption/label; 50×20 limit; cells are text by default with escaping of `& % $ # _ { } ~ ^ \` (character-by-character serialization), explicit raw LaTeX mode per cell with preview and warning. Do not allow structural newlines without explicit transformation; label validated. Deterministic serializer, no arbitrary parser or round-trip editing of existing tables. Insertion of both through a single CodeMirror transaction, focus/cursor restored; cancel without changes.

## 8. Git (FR-14) — v1.1

Git CLI detected by absolute path. Repository in the Project Folder or parent repo (`rev-parse --show-toplevel` ancestor). In a parent repo, status/diff/stage/commit are scoped to pathspecs within the Project Folder and the UI indicates the scope; if there are staged changes outside the Project Folder, commit is blocked with a warning. Validate relative paths, separate arguments with `--`, use literal pathspec, parse `status --porcelain=v2 -z --branch` (renames and NUL bytes), diff without ext-diff/textconv/pager; treat untracked via safe reading. Operations `init`, status, staged/unstaged diff, stage, unstage, commit, history (maximum 50). Initialize the branch only if the user confirms. Unstage in a repo without HEAD with a compatible operation that does not delete the working tree. Prior save required to stage/commit affected files; no auto-stage. Commit requires review of staged changes, a message and a configured identity; no conflicts or pending merge/rebase/cherry-pick state. Disable hooks, external helpers, untrusted executable filters and automatic signing through a validated policy; if it cannot be guaranteed, block the operation in a risky repo/config. No arbitrary commands or remote operations. Git can run code through configuration/attributes: requires explicit trust; it is not a sandbox. Permission/lock errors preserve changes; refresh status on completion and through a coalescing watcher.

## 9. Security, privacy and observability

- Minimal Tauri capabilities, commands allowlist, local CSP, block remote navigation and `eval`; worker/MathLive assets bundled. Single main window. Validate payloads and projectId in every command, do not trust the renderer. Native dialog to select the Project Folder/export destination. Do not expose generic shell/fs.
- Trust per Project (revocable; reset when a moved Project Folder is relocated; a Project created from a template is born with Trust). Before trusting: explain that local tools process code and can read system resources; confirm. Without Trust: editing and restricted LSP, no build or Git. Do not claim full isolation; a robust OS sandbox is later, and unknown Projects must remain without execution. Known limits for a Trusted Project (verified in M0-03/M0-05): TeX and Lua can read any file the user can read; writes, deletes and renames (including Lua `io.open`/`os.remove`/`os.rename`/`lfs.*`) are confined to the snapshot only by `openout_any=p`, which the runner sets explicitly because a user's texmf.cnf may say `a`; the environment is cleared because Lua `os.getenv` would expose secrets; `lualatex --safer` is unusable (luaotfload refuses it); a double-forked daemon can survive cancellation (unreachable without shell-escape).
- No telemetry; rotating local app logs (5×5 MiB), do not log document content or the full environment, delete logs on request. Build logs may include text/paths: warning before exporting diagnostics. v1.0 includes Tauri's signed updater: manual check by default, optional check at startup and disabled; it is the only network connection (ADR-0016). macOS bundles signed and notarized with the owner's Apple Developer account.
- Validate IPC limits (text 5 MiB initially, Projects 512 MiB snapshot), cancellation, timeouts, semaphores, typed errors and recovery. Do not store passwords or Git credentials. Do not open external files from tool output without consent and policy.

## 10. Quality and compatibility strategy

Rust unit tests for paths, hash, migrations, scheduler, parsers and transforms; integration with fake processes and real tools. Vitest for CodeMirror transactions, state, serializers, IPC contract and reducers; Testing Library for focus and states. Playwright against the SPA with a simulated bridge (does not prove native Tauri); real WebView tests with guided smoke on macOS/Windows/Linux; automate via a supported driver where viable, without blocking macOS on unavailable WebDriver. Versioned fixtures: minimal, multi-file, bibliography BibTeX/Biber, Unicode/CRLF, corrupt/failed, missing tool, external edit, large PDF, Git unborn/detached/conflict and malicious path/rc. CI lint/format/typecheck/test/build in a matrix; real TeX tests with pinned distribution and version. PRD performance criteria, measure and report results. Verify licenses (sidecar/MathLive/PDF.js/TeX/Git), checksums and packaging reproducibility; do not redistribute TeX/Git in the MVP.

## 11. Implementation references

[Tauri capabilities](https://v2.tauri.app/security/capabilities/), [sidecars](https://v2.tauri.app/develop/sidecar/), [CodeMirror API](https://codemirror.net/docs/ref/), [LSP](https://microsoft.github.io/language-server-protocol/), [TexLab](https://github.com/latex-lsp/texlab), [latexmk](https://ctan.org/pkg/latexmk), [SyncTeX](https://man.archlinux.org/man/synctex.1.en), [PDF.js API](https://mozilla.github.io/pdf.js/api/), [MathLive](https://mathlive.io/mathfield/api/), [Git status](https://git-scm.com/docs/git-status). Specific interfaces and flags require verification against pinned versions; they are not results of executed tests.
