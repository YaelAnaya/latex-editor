# Implementation Plan

**Version:** 0.1.0 · **Strategy:** vertical slices, incremental development and validation on all three platforms. All MVP requirements are mandatory for delivery; a core prototype must not be mistaken for the final version.

## 1. Assumptions and estimation

Reference team: one full-time developer with React/Rust experience, CI, and access to macOS, Windows and Linux. The original indicative estimate was 14–20 weeks for the 15 FRs; after ADR-0014, v1.0 comprises M0–M5 and M9 (≈12–15 weeks), published first on macOS, and M6–M8 make up v1.1. This is not a commitment or an approved budget. If the team, availability or distribution constraints change, recalibrate at the end of M0. The main risks are TeX/SyncTeX compatibility, process security, data loss and WebView. Do not add cloud, AI, full WYSIWYG or remote Git to try to make up for delays.

## 2. Dependencies and milestones

```mermaid
flowchart LR
  M0[M0 Spikes] --> M1[M1 Foundation]
  M1 --> M2[M2 Workspace / editor / recovery]
  M2 --> M3[M3 LSP / outline]
  M2 --> M4[M4 Build / diagnostics]
  M4 --> M5[M5 PDF / SyncTeX]
  M3 --> M9[M9 Integration / release v1.0]
  M5 --> M9
  M9 --> M6[M6 Bibliography · v1.1]
  M9 --> M7[M7 Equation / table · v1.1]
  M9 --> M8[M8 Local Git · v1.1]
```

| Milestone | Reference effort | Verifiable outcome |
|---|---:|---|
| M0 — Architecture validation | 1–2 weeks | Critical risks resolved or ADR decisions updated |
| M1 — Foundation | 1 week | Minimal native app, typed IPC, CI, persistence |
| M2 — Workspace and editor | 2–3 weeks | Editing and recovery without data loss |
| M3 — Language intelligence | 2 weeks | Contextual TexLab, navigation and outline |
| M4 — Build orchestration | 2 weeks | Real Builds that are controlled, cancelable, with logs |
| M5 — PDF and SyncTeX | 2 weeks | PDF view and calibrated bidirectional navigation |
| M6 — Bibliography (v1.1) | 1 week | Basic management and citation compilation |
| M7 — Visual builders (v1.1) | 1–2 weeks | Valid formulas/tables, undo and cancellation |
| M8 — Local Git (v1.1) | 1–2 weeks | Status, diff, stage, commit and history |
| M9 — Hardening and v1.0 release | 2–3 weeks | Complete v1.0, signed/notarized macOS bundle with updater; Windows/Linux verified before being declared supported |

The indicative sum for the 15 FRs is 15–20 weeks of sequential work (v1.0: 12–15); some spikes/design and independent tasks can overlap, hence the calendar range of 14–20. Do not assume parallelism in single-person estimates. M3/M4/M7/M8 can be developed in a different order after M2, but M4/M5 are the critical path because of integration. Keep a runnable demo at the close of each milestone.

## 3. Initial backlog (proposed issues)

Stable planning IDs, not issues created in GitHub. Suggested labels: `type:feature`, `type:spike`, `type:bug`, `type:test`, `type:docs`; `area:frontend`, `area:rust`, `area:editor`, `area:lsp`, `area:build`, `area:pdf`, `area:git`, `area:security`, `area:design`; `priority:P0`, `priority:P1`. Assign an owner when creating real issues. Each row includes a closing criterion, in addition to the FR and milestone. Break into subtasks if it exceeds 2–3 days.

### M0 — Architecture validation

| Issue | Work | Closing criterion |
|---|---|---|
| M0-01 | Test Tauri 2 + React 19 + CM6 + sTeX/BibTeX and WebViews | Native app on all three OSes; Unicode typing, undo and theme; document limitations |
| M0-02 | TexLab sidecar and LSP transport; validate `@codemirror/lsp-client`, capabilities, versions, license and restricted mode without executors or external URIs (ADR-0011) | Contextual completion, hover, definition/references/symbols on fixture; kill/restart; adapter decision |
| M0-03 | TeX Live/latexmk toolchain, persistent incremental snapshot (ADR-0012), path quoting, engines and restricted shell-escape (ADR-0015) | PDF+SyncTeX with Unicode root/paths, BibTeX/Biber, subdirectories; fixed argv tested; rc not executed |
| M0-04 | PDF.js and worker + SyncTeX coordinates | Forward/inverse with zoom/rotation/DPR/crop, error ≤10 pt on fixture; IPC bytes vs range benchmark |
| M0-05 | Security and processes | POSIX/Windows child cancellation test, path traversal/symlinks, trust model and limits documented |
| M0-06 | MathLive, tabular serializer, BibTeX parser and Git (v1.1; may be postponed to the start of v1.1) | Compilable formula and table, parser with no entry loss, unborn Git and risky hooks/config tested |

Gate: update ADRs, pin compatible dependencies and generate a binary matrix per target. If SyncTeX, cancellation or process security fail, do not build features on an insecure base; resolve in M0 or explicitly declare a platform blocker. Scope per version is fixed in ADR-0014; changing it requires a decision from the owner. Additional gate: fix the final product name (bundle identifier, appData path) before M1.

### M1 — Foundation

| Issue | Work | Closing criterion |
|---|---|---|
| M1-01 | Bootstrap Tauri/Rust/pnpm/SPA, structure by feature and layers | Working dev/build, lint/format/typecheck and base CI |
| M1-02 | Design tokens, app shell, routes, settings and base accessibility | Brief wireframes implemented; keyboard/focus and adaptive layout |
| M1-03 | Rust DTOs, TS codegen, error mapping, mock IPC and event envelope | Contract tests and CI drift; no `any` at IPC boundaries |
| M1-04 | SQLite schema, migrations, cache manager and settings repo | Schema and migrations tested, FK, rollback and cleanup |
| M1-05 | Toolchain detect, path configuration, capabilities and supervisor | Missing/invalid/ready states detected by running each tool with fixed arguments (a present but broken `biber` is invalid, M0-03); Trust gates and no generic shell |

Gate: dev-installable, working navigation, test fixtures and ADRs in docs; dependencies locked.

### M2 — Workspace, editor, recovery (FR-01,02,12)

| Issue | Work | Closing criterion |
|---|---|---|
| M2-01 | Create/open/recents, Main Document selection (`% !TEX root`), Trust (automatic for template), "Locate", single instance + Project Folder lock | Existing Project preserved, template does not overwrite, second instance blocked |
| M2-02 | ProjectFS, lazy explorer, create/rename/delete and path policy | Traversal/Unicode/case tests, confirmation and dirty guard |
| M2-03 | CM6 adapter, highlighting, tabs, keymap, search, read-only non-UTF-8 and conversion | LaTeX/BibTeX fixture, cursor/undo, special characters |
| M2-04 | Atomic save and conflicts, BOM/EOL/hash, save all | Concurrent edit test, partial error, original intact |
| M2-05 | Watcher and external reconciliation | Own/external changes/overflow; diff and conflicts |
| M2-06 | Draft persistence, crash recovery, layout and close | Kill/restart, draft after concurrent save, moved/deleted file |

Gate: edit without TeX or TexLab, with no loss in conflict/crash cases; measure NFR-01/02/04 and fix critical problems before continuing.

### M3 — Language intelligence (FR-03,04,05,09 LSP,10)

| Issue | Work | Closing criterion |
|---|---|---|
| M3-01 | TexLab supervisor, JSON-RPC, framing, init/shutdown, restart | Fake server + real server; timeout, crash and replay buffers |
| M3-02 | Document synchronization and positions/URIs, capabilities | Negotiated full/incremental, UTF-16, CRLF, Stale result |
| M3-03 | Completion adapter, snippets and edits | Contextual label/macro/citation; atomic edits and limits |
| M3-04 | Sanitized hover, definition/references and history | Multi-file references, external link blocked, keyboard |
| M3-05 | LSP diagnostics and outline | Obsolete versions handled, active symbols, fallback tested |

Gate: FR-03/04/05/10 capabilities demonstrated with pinned real TexLab. Degradation does not count as fulfilling the success flows.

### M4 — Compilation (FR-06,09)

| Issue | Work | Closing criterion |
|---|---|---|
| M4-01 | Scheduler and Main Document/engine/auto settings (on by default with Trust), save all guard | Manual Build and debounce, single execution, coalescing queue |
| M4-02 | Persistent incremental snapshot per Main Document and manifest, limits, cache, paths and "Clean and rebuild" | Stable fixture, mid-copy mutation, correct assets and paths |
| M4-03 | latexmk runner and process cancellation | BibTeX/Biber, timeout, process tree, rc and shell escape policy |
| M4-04 | Logs stream, diagnostics parser and Problems panel | Incremental output, limits, located/unlocated error |
| M4-05 | Artifact candidate, Last Good Artifact promotion contract per Main Document | Success/failure/cancel preserve Artifacts; interrupted startup |

Gate: compile and cancel a real multi-file Project on the platforms; do not block editing. Until M5, candidate validation may run through a PDF.js harness; do not mark FR-07 complete.

### M5 — PDF and SyncTeX (FR-07,08)

| Issue | Work | Closing criterion |
|---|---|---|
| M5-01 | Local PDF worker, binary transport and virtualization | 100 pages, limits, render cancellation, corrupt fallback |
| M5-02 | Toolbar, search/text layer, zoom, export and persist state | Keyboard test, update preserves position and safe export |
| M5-03 | Forward/inverse CLI and manifest mapping | `\input` fixture with round-trip and alternatives, Stale guard |
| M5-04 | SyncTeX geometry, overlays, interaction and accessibility | Zoom/DPR/rotation/cropBox, TRD tolerance, no loops |

Gate: complete vertical slice edit → Build → PDF → source → fix, with the previous PDF preserved on failure and SyncTeX tested in both directions.

### M6 — Bibliography (FR-11) · v1.1

| Issue | Work | Closing criterion |
|---|---|---|
| M6-01 | Index parser and searchable panel, overlay buffer | Unknown entries preserved, duplicate keys and parse errors |
| M6-02 | Create entry/citation, preview, escaping and undo | Article/book, insertion into the correct file; BibTeX/Biber compile |

Gate: fixture references added without rewriting the original file; integration with LSP completion.

### M7 — Visual builders (FR-13,15) · v1.1

| Issue | Work | Closing criterion |
|---|---|---|
| M7-01 | Shared insertion anchor and transactions | Buffer changes detected, cancel, single undo |
| M7-02 | Local MathLive, symbols, wrappers, preview | Fraction/matrix, keyboard and unsupported commands |
| M7-03 | TableModel and serializer, escaping and fixtures | Golden tests of all escaped sequences, real compile |
| M7-04 | Table grid, styles, caption/label, validation | 3x4, resizing with data, package warnings and undo |

Gate: equation and table inserted and compiled, with no loss of original text or silent modifications to the preamble.

### M8 — Local Git (FR-14) · v1.1

| Issue | Work | Closing criterion |
|---|---|---|
| M8-01 | Git runner/policy, detect/init/status porcelain | Repo in Project Folder, bounded parent repo, unborn, Unicode and renames |
| M8-02 | Staged/unstaged diff and Source Control UI | Disk diff and dirty warning, no ext diff or pager |
| M8-03 | Selective stage/unstage, commit/history, index validation | Commit with identity, merge/detached state, hooks/config policy |

Gate: fixture repos preserve unstaged changes and unaffected files; no remote operations or destructive reset.

### M9 — Integration and release (FRs and NFRs of v1.0)

| Issue | Work | Closing criterion |
|---|---|---|
| M9-01 | SPA E2E with mock IPC and native smoke tests | Complete PRD flows, evidence per OS |
| M9-02 | Performance, stress, leak and recovery | p95 measurement and limits, 100 Builds/cancellations, Unicode/paths stress |
| M9-03 | Security and licenses, threat-model review | Trust, CSP/capabilities, binaries/checksums, advisories, no critical regression |
| M9-04 | Accessibility and usability | Keyboard, screen reader, focus, contrast and 5–8 sessions; priority fixes |
| M9-05 | Signed/notarized packaging, Tauri updater, es/en i18n, onboarding, troubleshooting and release | Installable bundles, supported matrix, documentation, signatures when credentials are available |

Gate: complete traceability matrix approved, no open P0s, no known data loss, native evidence per platform. Do not publish a platform as supported without real installation, compilation and SyncTeX tests.

## 4. Traceability matrix

| Requirement | Primary issues | Required evidence |
|---|---|---|
| FR-01 | M2-01/02/04/05 | Filesystem integration + native test |
| FR-02 | M2-03/04 | CM6 unit + Unicode fixture |
| FR-03 | M3-02/03 | Real TexLab completion |
| FR-04 | M3-04 | Real hover + sanitizer test |
| FR-05 | M3-04 | Multi-file definition/reference |
| FR-06 | M4-01/02/03 | Real compilation, timeout/cancel |
| FR-07 | M5-01/02 | Real PDF + visual smoke. Evidence: `app/e2e/pdf.spec.ts`, `app/e2e/pdf-viewer.spec.ts` (real PDF.js in WebKit under the CSP: 100-page PDF, cancellation, corrupt fallback, toolbar, search, zoom, position kept, export, banners); the M5 phase gate in `app/e2e/synctex.spec.ts` (update keeps the position, the last PDF stays on a failed Build); manual macOS release-build check in the M5 PRs |
| FR-08 | M5-03/04 | Geometric fixtures and inverse/forward. Evidence: `crates/infrastructure/tests/synctex_real.rs` (real TeX, three engines, `\input`, Unicode, alternatives, per-file stale guard, the phase gate's backend half), `crates/domain/src/synctex/tests.rs` (recorded CLI output), `app/src/features/pdf/geometry.test.ts` (round trips with real PDF.js viewports of the recorded `main`/`cropped`/`rotated` PDFs), `app/e2e/synctex.spec.ts` (forward/inverse matrix zoom × rotation × DPR on the recorded PDFs within the TRD tolerance, guards, no loops, keyboard only, phase gate); manual macOS Retina/external-display run in the M5-04 PR |
| FR-09 | M3-05, M4-04 | LSP/build diagnostics and logs |
| FR-10 | M3-05 | Outline and versioning |
| FR-11 | M6-01/02 | Parser, insertion and BibTeX/Biber build |
| FR-12 | M2-06 | Native crash recovery |
| FR-13 | M7-01/02 | MathLive + compilation |
| FR-14 | M8-01/02/03 | Real fixture Git repos |
| FR-15 | M7-01/03/04 | Golden serializer + compilation |
| NFR-01–04 | M0, M2, M3, M5, M9-02 | Recorded benchmarks |
| NFR-05/06 | M0, M1, M4, M8, M9-03 | Threat tests + offline run |
| NFR-07/08 | M1, M9-01/04/05 | Accessibility + native matrix |
| NFR-09 | M1-02, M9-05 | es/en interface and template with babel |

## 5. Risk register

| Risk | Impact | Mitigation / trigger |
|---|---|---|
| TexLab/LSP/CM6 differences | High | M0-02; negotiate capabilities, pin releases; if a feature is missing, adapter or compatible version |
| Incorrect SyncTeX offsets | High | M0-04, geometry fixtures; prevent jump on Stale or mismatch |
| LaTeX/Git execute code or read external paths | High | Trust, no rc/shell escape, closed args; block untrusted; robust sandbox in the future |
| Data loss from save/conflict | Critical | CAS, atomic replace, drafts, crash and concurrency tests before features |
| Costly snapshot or dependency outside the Project Folder | High | Limits, measurement and messages; external dependencies unsupported except distribution |
| Windows process tree and quoting | High | Job Objects and fixtures; do not publish platform without evidence |
| PDF.js/WebKit/MathLive incompatibilities | High | Native spikes, local assets, pinned versions and smoke |
| TeX installation too complex | Medium | Toolchain checker, documentation and degraded mode |
| Signing/notarization/redistribution | High | License and M0/M9 pipeline; owner's credentials required for signed release |
| Scope too large for one developer | High | v1.0 limited to the core (ADR-0014); recalibrate estimate at M0 |

## 6. Definition of Done and governance

Each issue has a description, scope/exclusions, dependencies, FR/NFR, verifiable criteria, test and affected documentation. Small PR, architecture review, relevant tests, lint/format/typecheck, accessibility if UI, no secrets or generic commands. Update docs and ADR when a decision changes; do not add new technology without justification and cost. Feature flag for development only; it does not replace acceptance.

CI: `pnpm lint`, `pnpm typecheck`, `pnpm test`, `cargo fmt --check`, `cargo clippy`, `cargo test`; build per target, Playwright SPA, TeX integration and native smoke. Reproducible versions and fixtures, visible failures. Release candidate with CHANGELOG, installation README, toolchain guide, limitations (no sandbox, no remotes), license notices, binary hashes and documented rollback. If any criterion is not met, record an explicit exception from the owner or do not declare the MVP finished.

## 7. First executable iteration

1. Create the repository and copy these seven documents; open milestone M0 with issues M0-01–06.
2. Create fixtures `minimal`, `multi-file`, `bibtex`, `biber`, `unicode`, `build-error`, `git-unborn` and `synctex-geometry` with expected results.
3. Implement disposable or isolated spikes; keep the version matrix, sanitized logs and reproducible evidence.
4. License (ADR-0013), platforms and scope (ADR-0014) already decided; confirm the final name and stack after the spikes before consolidating M1.
5. Start M1 only after resolving critical blockers. No repository, milestone, issue, code or application test execution has been created with this delivery.
