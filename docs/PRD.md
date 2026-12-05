# Product Requirements Document (PRD)

**Version:** 0.1.0 · **Status:** proposal for review · **Product:** LaTeX Desktop Editor

## 1. Problem and value proposition

Writing complex documents in LaTeX requires switching between code, build tools, reading the PDF, the bibliography, and editing difficult structures. The product brings these processes together in a single local app, preserving the expressiveness of the source code. It does not aim to replace the TeX distribution or turn LaTeX into a proprietary format.

Primary users: engineering and graduate students, researchers, and technical authors with multi-file projects. Secondary user: beginners who need templates and builders without giving up the ability to edit code. Jobs to be done: start a document without manually configuring an IDE; detect errors and fix them with context; navigate from source to result and back; insert equations/tables; keep a change history.

## 2. Goals and scope

- Complete the create/open → edit → build → review → fix cycle without leaving the app.
- Keep Projects portable and allow offline work with already-installed tools and packages.
- Ensure that build failures or auxiliary process failures neither block the editor nor destroy changes.
- Provide real semantic assistance through LSP, not static lists presented as contextual autocompletion.

v1.0 requires FR-01 to FR-10 and FR-12; FR-11, FR-13, FR-14, and FR-15 make up v1.1 (ADR-0014). P0 = core and security; P1 = essential in its version, implementable after the core. Single-instance app with one window and one Workspace (one open Project) at a time; multiple files/tabs are supported. Local Git only. Not part of the MVP: collaboration, cloud/sync, accounts, AI, marketplace, TeX package manager, visual editing of the entire document, merge/rebase, remotes, bibliography with DOI/web services, Office/Markdown import, export other than the compiled PDF, building untrusted Projects, or configuration of arbitrary commands.

## 3. Functional requirements and acceptance

| ID / priority | Requirement and behavior | Verifiable acceptance criterion |
|---|---|---|
| FR-01 P0 | Projects and files: create from a minimal template in a new/empty directory; open an existing folder; select Main Document (respecting `% !TEX root`); lazy tree, open, create, rename, delete with prior confirmation, tabs, save/save all, and external change detection. | Open a Project with `main.tex`, `chapters/`, and `refs.bib`; edit and save without modifying other files; detect external modification and offer reload/keep/compare; prevent escapes from the Project Folder. Deleting/renaming requires resolving affected buffers; includes are not rewritten automatically. |
| FR-02 P0 | Editor: `.tex`, `.bib`, UTF-8 text, highlighting of commands, comments, groups, math, and BibTeX entries, line numbers, find/replace, undo/redo, basic indentation. | A fixture with Unicode, CRLF, and comments is preserved on save; replace is reversible; tabs preserve cursor and scroll. A non-UTF-8 file opens read-only with an explicit "Convert to UTF-8" action; bytes are never overwritten without confirmation. |
| FR-03 P0 | LSP autocompletion: commands, packages, labels, citation keys, and macros according to capabilities and context; triggered on typing or Ctrl/Cmd+Space. | In a fixture Project, a user-defined macro and citation key appear when appropriate; accepting a completion applies valid edits; responses from obsolete versions do not change the buffer. |
| FR-04 P1 | Hover: documentation/summary of symbols when TexLab provides it; accessible, sanitized tooltip. | Hovering over a known symbol shows content returned by LSP; with no information, no documentation is invented; links are not executed or opened without an explicit action. |
| FR-05 P1 | Definitions and references: jump to file locations, back/forward history, multi-result panel. | Navigate from `\ref` to a label in another file and find references; F12 and contextual action; external destinations are blocked or shown without access according to policy. |
| FR-06 P0 | Manual build and automatic build after save with debounce (automatic enabled by default in Projects with Trust); explicit Main Document and engine (`% !TEX root` and `% !TEX program` respected, engine from allowlist only), cancellation, coalescing queue, incremental build (ADR-0012), Last Good Artifact per Main Document. | Build a multi-file Project with bibliography; multiple rapid saves do not launch concurrent processes; a failure keeps the previous PDF with a notice; cancel terminates the process tree. |
| FR-07 P0 | PDF viewer: virtualized pages, zoom, fit to width/page, navigation, text selection/search, update without losing position when possible, and export a copy. | Build a multi-page PDF, search text, change zoom, and update; if the page count decreases, the index is clamped; a corrupt PDF does not replace a valid view. |
| FR-08 P0 | SyncTeX: source → PDF from the cursor and PDF → source via explicit action; works with included files, zoom, and rotation. | Multi-file fixture: advance to the correct box and return to the file/line; geometric tolerance and cases defined in the TRD; if source/PDF do not correspond, a notice and a rebuild action, with no misleading jump. |
| FR-09 P0 | LSP and Build diagnostics, severities, location when available, filter, navigation, incremental stdout/stderr logs. | A reproducible LaTeX error appears and allows jumping to the line if known; messages from an old version are marked obsolete; errors without location are visible; a new Build clears the previous Build's diagnostics, not those from LSP. |
| FR-10 P1 | Outline: hierarchy of chapters/sections/subsections, symbols of the active document, and navigation; Main Document/other files via tree. | Create a section in an unsaved buffer, wait for the semantic update, and navigate; if TexLab does not provide a sufficient hierarchy, a limited parser adapter with tested cases and a scope label. |
| FR-11 P1 · v1.1 | Bibliography: list/search `.bib` entries, show key/author/title/year; create a basic entry, validate unique key in the Main Document's Bibliography Set, insert `\cite{key}` with command selection, open in editor. | Add an article and a book with minimum fields, escape text values, preserve unknown entries, insert a citation, and build a BibTeX/Biber fixture. Do not reserialize the entire file or resolve DOIs. |
| FR-12 P0 | Sessions: recents, tabs, active file, positions, layout, and Recovery Drafts of unsaved changes after an unexpected shutdown. | Terminate the process after a draft is persisted; restart, compare with disk, restore without silently overwriting; canceling the restore keeps the recovery option. |
| FR-13 P1 · v1.1 | Equation builder: edit a formula with keyboard/MathLive, symbols, fractions, matrices, roots, preview, and generated LaTeX; insert inline/display/equation. Insertion only: existing formulas are not edited. | Create a fraction/matrix, insert at the original location as a single undoable transaction; canceling does not modify the file; if the buffer changed, revalidate the location; report unsupported commands. |
| FR-14 P1 · v1.1 | Git: detect a repo in the Project Folder or in a parent repo (operations scoped to the Project Folder), explicit initialization, current branch, status, diff, per-file stage/unstage, and local commit; view recent history. | In a fixture repo, modify, view diff, selectively stage, and commit with a configured identity; unstaged changes are preserved; conflicts/detached HEAD are shown with restrictions. No destructive reset, push, pull, or credential handling. |
| FR-15 P1 · v1.1 | Table builder: rows/columns, optional header, alignment, cell editing, borders, caption/label, and `tabular` or `table` output; optional booktabs mode. | A 3x4 table with special characters generates compilable code; warn about the `booktabs` requirement; canceling does not alter the source; insert as a single undo operation. No importing of arbitrary tables, merging cells, or longtable in the MVP. |

## 4. Non-functional requirements (initial targets)

| ID | Target / measurement method |
|---|---|
| NFR-01 | Interaction: p95 latency from keystroke to visual update ≤ 50 ms on a 5,000-line fixture, with no UI blocking by processes. |
| NFR-02 | Open a 1,000-file Workspace p95 ≤ 2 s on local SSD, excluding LSP initialization. LSP ready p95 ≤ 5 s on the fixture after launch; assistance ≤ 500 ms p95 in warm state, if the server allows. |
| NFR-03 | First-page render p95 ≤ 1.5 s from a valid 100-page/20 MB PDF; deferred rendering of the rest. |
| NFR-04 | Recovery: drafts persisted with 1 s debounce and a loss target of ≤ 2 s under normal disk conditions; no guarantee against power loss before persistence. |
| NFR-05 | Security: zero arbitrary IPC commands, access scoped to the Project Folder, explicit Main Document, Trust before execution (Build and Git), no exposure of environment secrets. |
| NFR-06 | Offline: edit/build a fixture with already-installed packages, view PDF, local Git, and builders without a network. The only network connection is the update check, manual by default. |
| NFR-07 | Accessibility: critical flows operable with the keyboard, visible focus, UI text with AA contrast, adjustable sizes, states not dependent on color. |
| NFR-08 | Portability: smoke suite on macOS, Windows, and Linux; Unicode/space-containing paths; no data loss on conflicts, closing, and cancellation. |
| NFR-09 | Language: UI in Spanish and English (system language by default, changeable); template with `babel` for the UI language when creating the Project. |

Measure on documented hardware per platform (SSD, 16 GB RAM target, WebView and tool versions recorded). Latencies are targets, not observed results. Do not set an SLA for build duration: it depends on size, engine, and packages.

## 5. Product validation metrics

Usability tests with 5–8 target users, with no automatic telemetry: ≥80% complete the create/build/fix flow without assistance; ≥80% locate an error from the panel; ≥80% insert a valid formula and table (v1.1); zero data loss in critical tests. Measure time to first PDF when the toolchain is already installed, target median ≤ 2 min. Record incidents and adjust the interface; exploratory sample, not statistical inference.

## 6. Release gates

All FRs of the version approved, critical NFRs for security/recovery/accessibility verified, multi-file fixtures with bibliography, declared platforms verified (macOS first in v1.0), signed/notarized bundle, absence of critical defects, installation and troubleshooting instructions, licenses, and installable package tests. MVP success is not declared with mocks alone.
