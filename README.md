# LaTeX Desktop Editor

Local-first, cross-platform desktop LaTeX editor aimed at academic and technical writing. Display name "LaTeX Editor" (provisional); bundle identifier `io.github.yaelanaya.latex-editor` (fixed, it determines the appData path). Specification version: 0.1.0 (2026-12-04). Status: M0 spikes done on macOS; M1 foundation in progress.

## Vision

Combine language-server-assisted code editing with a navigable PDF preview and visual tools for the most repetitive composition tasks. The user's project remains a directory of ordinary LaTeX files, portable to other editors and version control systems.

## Planned capabilities (v1.0 and v1.1)

Scope per release according to [ADR-0014](docs/adr/0014-v1-core-scope-macos-first.md): v1.0 covers Workspace, Editor, and Composition; Productivity arrives in v1.1.

| Area | Features |
|---|---|
| Workspace | Open/create projects, file tree, tabs, safe editing and saving, session recovery |
| Editor | LaTeX/BibTeX syntax, contextual autocompletion, hover, definitions and references, outline |
| Composition | Manual/automatic compilation, diagnostics and logs, integrated PDF, bidirectional SyncTeX |
| Productivity (v1.1) | Basic bibliography, equation builder (insert only), table builder, local Git |

## Architecture overview

```mermaid
flowchart LR
  U[React SPA] --> E[CodeMirror 6]
  U --> P[PDF.js]
  U --> V[MathLive / Table Builder]
  U <-->|Typed Tauri IPC| R[Rust application core]
  R --> F[Filesystem / watcher]
  R --> D[(Local SQLite)]
  R <-->|LSP stdio| L[TexLab]
  R --> B[latexmk / TeX Live]
  R --> S[SyncTeX CLI]
  R --> G[Git CLI]
  B --> A[PDF + SyncTeX + logs]
  A --> R
```

Rust controls file access, processes, persistence, and permissions. The UI does not run arbitrary commands. The project's `.tex` and `.bib` files and resources are the source of truth; SQLite stores preferences, sessions, and application metadata, and does not replace the project. There is no HTTP backend, remote server, account, or telemetry. The only network connection is the check for signed updates, manual by default ([ADR-0016](docs/adr/0016-signed-distribution-and-only-network-call.md)).

## Proposed stack for validation

| Layer | Technology |
|---|---|
| Desktop | Tauri 2, stable Rust, Tokio |
| Frontend | React 19, TypeScript, Vite, pnpm, React Router 7 Data Mode (SPA), Tailwind CSS 4, shadcn/ui, Lucide |
| State | Zustand 5 for workspace/UI state; TanStack Query 5 for IPC reads and their invalidations; EditorState for buffers |
| Editor | CodeMirror 6, legacy-modes sTeX mode, BibTeX adapter, LSP client over IPC |
| Language | TexLab as a pinned sidecar; LSP JSON-RPC stdio |
| TeX | TeX Live distribution installed by the user (MacTeX on macOS), latexmk, pdfLaTeX by default, XeLaTeX/LuaLaTeX if available |
| PDF and navigation | pdfjs-dist + bundled worker, synctex CLI |
| Builders | Local MathLive; typed tabular model and own deterministic serializer |
| Git | Git CLI installed by the user, local operations |
| Persistence | SQLite (rusqlite with migrations), user files, private cache |
| Quality | Vitest, Testing Library, Rust tests, Playwright browser tests for the SPA with mocked IPC; native application smoke tests |

Major versions are targets, not a certified compatibility matrix. Pin exact versions and hashes after the spikes; keep lockfiles and license notices. The accessible history did not allow recovering the original proposal specific to this editor: these selections are an explicit baseline for review, not verified prior agreements.

## Platforms and prerequisites

Target: desktop macOS, Windows, and Linux. v1.0 is released first on macOS (signed and notarized); Windows and Linux are declared supported only after verifying real installation, compilation, and SyncTeX (ADR-0014). Install Rust, a Node LTS compatible with Vite, pnpm, Tauri's per-platform dependencies, and a TeX distribution with latexmk, an engine, synctex, BibTeX, and Biber depending on the project. Git is optional for editing; required for the Git module. TexLab will be bundled per target if the license, distribution, and architecture checks pass.

On first launch, tools will be detected by absolute path, version, and a minimal functional test. Without TeX you can edit; without TexLab syntax support is retained; without Git its functionality is hidden or disabled with an explanation. No silent package installation.

## Planned repository structure

```text
README.md
GLOSSARY.md            # domain language
 docs/
   adr/                 # decisions 0011+ (ADR-01…10 in TRD §1)
   PRD.md
   TRD.md
   APP_FLOW.md
   UX_UI_DESIGN_BRIEF.md
   BACKEND_SCHEMA.md
   IMPLEMENTATION_PLAN.md
 src/
   app/                 # routes, providers, composition
   features/            # workspace, editor, pdf, build, bibliography, git, builders
   components/          # shared primitives and layout
   lib/ipc/             # generated contracts and typed client
 src-tauri/
   src/
     domain/            # entities and pure rules
     application/       # use cases and ports
     infrastructure/    # fs, sqlite, process, texlab, latexmk, synctex, git
     ipc/               # commands, events, and permissions
   migrations/
   capabilities/
   binaries/            # per-target sidecars; no binaries in git if CI fetches them
 tests/fixtures/        # test documents, bibliographies, and repos
```

## Development (target commands, not yet available)

After completing the bootstrap: `pnpm install --frozen-lockfile`, `pnpm tauri dev`, `pnpm typecheck`, `pnpm test`, `cargo test --manifest-path src-tauri/Cargo.toml`, and `pnpm tauri build`. The plan defines when the scripts will be created; this documentation repository does not yet contain executable code.

## Documentation

- [Glossary](GLOSSARY.md): canonical domain language (Project, Project Folder, Main Document, Workspace, Trust…).
- [ADRs](docs/adr/): decisions 0011+; they take precedence over the text of the other documents in case of contradiction.
- [PRD](docs/PRD.md): product, scope, requirements, and acceptance.
- [TRD](docs/TRD.md): architecture, integration, security, and quality.
- [App Flow](docs/APP_FLOW.md): navigation, states, and journeys.
- [UX/UI Design Brief](docs/UX_UI_DESIGN_BRIEF.md): workspace and component design.
- [Backend Schema](docs/BACKEND_SCHEMA.md): persistence, IPC contracts, and events.
- [Implementation Plan](docs/IMPLEMENTATION_PLAN.md): phases, dependencies, and definition of done.

## Limits and security

No simultaneous collaboration, cloud, extensions, full WYSIWYG, TeX distribution installation, or remote Git in the MVP. Compiling means running external tools on potentially dangerous content: only trusted projects, closed argument lists, shell escape disabled by default (TeX Live's restricted mode optional per Project with Trust), and never running the project's `.latexmkrc` ([ADR-0015](docs/adr/0015-shell-escape-and-latexmkrc-policy.md)). This reduces risks; it is not complete engine isolation. Projects without Trust open with editing and language assistance, without compilation or Git ([ADR-0011](docs/adr/0011-trust-gates-execution-only.md)).

## Technical references

- [Tauri 2: capabilities](https://v2.tauri.app/security/capabilities/) and [sidecars](https://v2.tauri.app/develop/sidecar/).
- [CodeMirror](https://codemirror.net/docs/ref/), [TexLab](https://github.com/latex-lsp/texlab), and [LSP](https://microsoft.github.io/language-server-protocol/).
- [latexmk](https://ctan.org/pkg/latexmk), [SyncTeX CLI](https://man.archlinux.org/man/synctex.1.en), [PDF.js](https://mozilla.github.io/pdf.js/api/).
- [MathLive](https://mathlive.io/mathfield/api/), [Git porcelain](https://git-scm.com/docs/git-status).

Product license: Apache-2.0; TexLab (GPL-3.0) is distributed as an aggregated sidecar with its license, notice, and source code offer ([ADR-0013](docs/adr/0013-apache-license-texlab-aggregated.md)). Audit redistribution and dependency notices before distributing binaries.

## Development

Requirements: Rust 1.100.1 (installed automatically from `rust-toolchain.toml`), Node.js 24, pnpm 12.6 and, from M1-05 on, TeX Live. Pinned versions are in [docs/VERSION_MATRIX.md](docs/VERSION_MATRIX.md).

```sh
pnpm install
pnpm fetch:texlab              # pinned TexLab sidecar into src-tauri/binaries/ (needed to build src-tauri)
pnpm tauri dev                 # native window with hot reload
pnpm lint && pnpm typecheck && pnpm test
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
./scripts/check-layers.sh      # hexagonal dependency rules
pnpm tauri build --no-bundle   # release binary in target/release/
```

```text
app/                    # React SPA: app/ (composition), features/<feature>, shared/ (ipc is the only Tauri import)
src-tauri/              # Tauri composition root and IPC handlers
crates/domain           # models and policies, no dependencies
crates/application      # use cases and ports
crates/infrastructure   # adapters (filesystem, SQLite, processes, TexLab bridge)
spikes/                 # M0 throwaway spikes with their FINDINGS.md
tests/fixtures/         # shared LaTeX fixtures
```
