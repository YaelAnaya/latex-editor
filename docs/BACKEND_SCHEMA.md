# Backend Schema

**Version:** 0.1.0 · **Contract:** local Tauri IPC, not an HTTP API. Executable reference DDL for SQLite (to be integrated through Rust migrations).

## 1. Data ownership

| Data | Owner | Persistence |
|---|---|---|
| LaTeX files, BibTeX, assets | User / filesystem | Project Folder |
| Buffer, undo, active selection | CodeMirror | Memory; Recovery Draft for recovery |
| Projects, preferences, tabs, Recovery Drafts | Rust / SQLite | appData/workspace.sqlite3 |
| Build, logs, PDF, SyncTeX, manifest | Rust | appCache/projects/<projectId>/main/<mainKey>/ (persistent `src` snapshot with its output directory `src/<Main Document dir>/_latex-editor-out`, ADR-0012) and appCache/projects/<projectId>/artifacts/<buildId>/ (manifest, then PDF + SyncTeX) |
| Processes, requests, queue | Rust | Memory; abandoned jobs marked at startup |
| Git | Git repository | Local `.git`; never duplicate the index/commits in SQLite |
| Bibliography/outline/diagnostics | LSP or parser / build | Derived in-memory indexes; not authoritative entities |

One DB per OS user, WAL, `foreign_keys=ON` on every connection, `busy_timeout=5000`, transactions for session mutations. Serialized writer, bounded reads. The appData path is private; Recovery Drafts contain potentially sensitive text and are not encrypted by default (account/OS protection). The user can clear recovery data; it is not synced. UTC ISO 8601 for dates, UUID text, hex SHA-256 hashes. `schema_version` via `PRAGMA user_version`, ordered migrations and a prior backup if destructive. Implemented in M1-04 (`crates/infrastructure/src/db`): migrations live in `crates/infrastructure/migrations/` (0001 is the DDL below verbatim; 0002, M2-06, adds the nullable `session_tab.anchor_line` / `anchor_character` selection anchor), each runs in its own transaction, a destructive one is preceded by `VACUUM INTO workspace.sqlite3.backup-v<from>`, a failure rolls back, a database newer than the app is refused, and `pragma_foreign_key_check` runs after migrating. Global settings are the `app_setting` row `settings` (JSON); the M1-03 `settings.json` is imported once and removed.

## 2. Relational model

```mermaid
erDiagram
  PROJECT ||--o| PROJECT_SETTINGS : configures
  PROJECT ||--o| SESSION : remembers
  SESSION ||--o{ SESSION_TAB : contains
  PROJECT ||--o{ DRAFT : recovers
  PROJECT ||--o{ BUILD : produces
  BUILD ||--o| ARTIFACT : owns
  PROJECT ||--o{ LAST_GOOD_ARTIFACT : points_to_per_main_document
  ARTIFACT ||--o| LAST_GOOD_ARTIFACT : selected
```

`project.root_key` is a canonical key normalized according to OS/volume rules, not simply a universal lowercase. `relative_path` is UTF-8 with `/` and invariants validated in the domain. If a path is not representable, show a non-destructive error. SQLite does not replace filesystem validation. Never store passwords.

```sql
PRAGMA foreign_keys = ON;
CREATE TABLE project (
  id TEXT PRIMARY KEY NOT NULL,
  root_path TEXT NOT NULL,
  root_key TEXT NOT NULL UNIQUE,
  display_name TEXT NOT NULL,
  trusted INTEGER NOT NULL DEFAULT 0 CHECK (trusted IN (0,1)),
  created_at TEXT NOT NULL,
  last_opened_at TEXT NOT NULL
);
CREATE TABLE project_settings (
  project_id TEXT PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE,
  root_tex TEXT,
  engine TEXT NOT NULL DEFAULT 'pdflatex' CHECK (engine IN ('pdflatex','xelatex','lualatex')),
  auto_build INTEGER NOT NULL DEFAULT 1 CHECK (auto_build IN (0,1)), -- effective only with Trust
  auto_save INTEGER NOT NULL DEFAULT 0 CHECK (auto_save IN (0,1)),
  debounce_ms INTEGER NOT NULL DEFAULT 800 CHECK (debounce_ms BETWEEN 300 AND 3000),
  timeout_seconds INTEGER NOT NULL DEFAULT 120 CHECK (timeout_seconds BETWEEN 30 AND 600),
  shell_escape TEXT NOT NULL DEFAULT 'off' CHECK (shell_escape IN ('off','restricted'))
);
CREATE TABLE app_setting (
  key TEXT PRIMARY KEY NOT NULL,
  value_json TEXT NOT NULL CHECK (json_valid(value_json)),
  updated_at TEXT NOT NULL
);
CREATE TABLE session (
  project_id TEXT PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE,
  active_path TEXT,
  layout_json TEXT NOT NULL CHECK (json_valid(layout_json)),
  viewer_json TEXT NOT NULL CHECK (json_valid(viewer_json)),
  updated_at TEXT NOT NULL
);
CREATE TABLE session_tab (
  project_id TEXT NOT NULL REFERENCES session(project_id) ON DELETE CASCADE,
  relative_path TEXT NOT NULL,
  tab_order INTEGER NOT NULL CHECK (tab_order >= 0),
  cursor_line INTEGER NOT NULL CHECK (cursor_line >= 0),
  cursor_character INTEGER NOT NULL CHECK (cursor_character >= 0),
  scroll_top REAL NOT NULL DEFAULT 0 CHECK (scroll_top >= 0),
  PRIMARY KEY (project_id, relative_path),
  UNIQUE (project_id, tab_order)
);
CREATE TABLE draft (
  project_id TEXT NOT NULL REFERENCES project(id) ON DELETE CASCADE,
  relative_path TEXT NOT NULL,
  base_hash TEXT,
  content TEXT NOT NULL,
  eol TEXT NOT NULL CHECK (eol IN ('LF','CRLF','MIXED')),
  bom INTEGER NOT NULL CHECK (bom IN (0,1)),
  editor_generation TEXT NOT NULL,
  buffer_version INTEGER NOT NULL CHECK (buffer_version >= 0),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (project_id, relative_path)
);
CREATE TABLE build (
  id TEXT PRIMARY KEY NOT NULL,
  project_id TEXT NOT NULL REFERENCES project(id) ON DELETE CASCADE,
  root_tex TEXT NOT NULL,
  engine TEXT NOT NULL CHECK (engine IN ('pdflatex','xelatex','lualatex')),
  trigger TEXT NOT NULL CHECK (trigger IN ('manual','auto')),
  status TEXT NOT NULL CHECK (status IN ('preparing','running','validating','succeeded','failed','canceled','interrupted')),
  started_at TEXT NOT NULL,
  finished_at TEXT,
  exit_code INTEGER,
  error_code TEXT,
  manifest_key TEXT,
  log_key TEXT,
  log_truncated INTEGER NOT NULL DEFAULT 0 CHECK (log_truncated IN (0,1)),
  UNIQUE (project_id, id)
);
CREATE INDEX idx_build_recent ON build(project_id, started_at DESC);
CREATE TABLE artifact (
  id TEXT PRIMARY KEY NOT NULL,
  project_id TEXT NOT NULL,
  build_id TEXT NOT NULL UNIQUE,
  pdf_key TEXT NOT NULL,
  synctex_key TEXT,
  pdf_sha256 TEXT NOT NULL,
  byte_length INTEGER NOT NULL CHECK (byte_length > 0),
  viewer_validated INTEGER NOT NULL DEFAULT 0 CHECK (viewer_validated IN (0,1)),
  created_at TEXT NOT NULL,
  UNIQUE (project_id, id),
  FOREIGN KEY (project_id,build_id) REFERENCES build(project_id,id) ON DELETE CASCADE
);
CREATE TABLE last_good_artifact (
  project_id TEXT NOT NULL REFERENCES project(id) ON DELETE CASCADE,
  root_tex TEXT NOT NULL,
  artifact_id TEXT NOT NULL,
  PRIMARY KEY (project_id, root_tex),
  FOREIGN KEY (project_id,artifact_id) REFERENCES artifact(project_id,id) ON DELETE CASCADE
);
```

Additional application invariants: `last_good_artifact` points only to a validated Artifact from a successful Build; promote all three states in a single transaction after `artifact_ack`; a transaction does not make cache/disk files atomic, so validate existence at startup and clean up orphaned metadata. `draft.base_hash=NULL` represents a file that does not exist yet; the generation identifies the editor session and prevents accidental deletion by a reused version. Retention: last 3 Builds + the Last Good Artifact of each Main Document + candidate, TRD quota; when removing a Project from recents, ask for confirmation if there are Recovery Drafts and do not touch the source directory. Cache keys are opaque and derived from IDs, not paths accepted from the UI. `canceling/queued` are runtime states, not durable states. `project_settings.root_tex` is the active Main Document; `last_good_artifact.root_tex` must match the `build.root_tex` of the Artifact. `session.viewer_json` is a map per Main Document (`{[rootTex]: {page, offset, zoom}}`): `page` one-based (1..100000), `offset` the fraction of that page's height scrolled past (0..1, TRD §6 "normalized offset"), `zoom` a scale (0.25..4) or a fit mode, `"fitWidth"` or `"fitPage"`, so a resize keeps following the pane (M5-02); at most 256 Main Documents, keys are Project-relative `.tex` paths. It is written only by `viewer_state_put`; `session_put` never changes it (it seeds `{}` for a new row), and a `viewer_state_put` on a Project without a session row creates one with `layout_json = '{}'` (read back as the default layout). Dropped with its Project (`ON DELETE CASCADE`). When a moved Project Folder is relocated via "Locate", `root_path`/`root_key` are updated while keeping `id`, and `trusted = 0` is set; a Project created from a template is inserted with `trusted = 1`. `shell_escape = 'restricted'` is effective only with `trusted = 1`.

Implemented in M4-05 (`application::artifact`, `crates/infrastructure/src/db/artifacts.rs`, `crates/infrastructure/src/artifacts.rs`): a Build that exits 0 with a PDF that passes the structural check (`domain::pdf`: `%PDF-x.y` header, non-empty, `%%EOF`, a `startxref` inside the file pointing at an `xref` table or stream) publishes a candidate: an `artifact` row with `viewer_validated = 0` while the Build stays `validating` (the scheduler never writes `succeeded` itself). Publishing a candidate supersedes any older un-acked candidate of the same Main Document (its Build becomes `canceled`, its row and files go); a candidate of one Main Document never touches another's. `artifact_ack` re-checks that the Artifact is the newest un-acked candidate of its Main Document with its Build still `validating` (the repository's promote/reject check the same inside their transaction), then: `valid` re-hashes the PDF (length + `pdf_sha256`, SyncTeX present if recorded) and promotes in one IMMEDIATE transaction (`viewer_validated = 1`, Build `succeeded` with `finished_at`, `last_good_artifact(project_id, build.root_tex)`); `invalid`, or a `valid` ack whose files changed, fails the Build with `ARTIFACT_INVALID` (row and files removed, `manifest_key` cleared). Every status change is conditional on `status = 'validating'`, so an ack racing a close, a cancel or a newer candidate has one winner. Closing the Workspace (or opening another Project) discards its un-acked candidates (Builds `canceled`); a cancel that arrives after a candidate was published discards it too, and a row left unvalidated by a Build that is no longer `validating` is dropped on close and at startup. Once a candidate is published its `manifest.json` is part of it: the snapshot store's discard (a failed or canceled Build) removes a manifest only from a directory that holds nothing else.

## 3. Shared contracts (illustrative TypeScript)

Types are generated from Rust DTOs in `crates/contract` (`serde` camelCase + **ts-rs 12**, chosen in M1-03 over specta, which is still a release candidate) into `app/src/shared/ipc/generated/`; `cargo test -p contract` regenerates them together with `fixtures.json` (one serialized value per DTO plus the command list), and CI fails if the committed files drift. The shell maps application errors to `AppError` in one place (`src-tauri/src/errors.rs`); commands that take structured input deserialize it themselves so malformed or oversized payloads also reject with `AppError` (`INVALID_ARGUMENT`, `LIMIT_EXCEEDED`) instead of Tauri's plain-string argument errors. In the frontend, `shared/ipc` is the only module that reaches Tauri: any rejection becomes an `IpcError` carrying an `AppError` (unknown shapes map to `INTERNAL` / `error.ipc`), and a mock bridge implementing every command backs Vitest, Playwright and the plain-browser dev mode. JSON for metadata; binary for PDF. The following interfaces are the contract specification; they are not implementation files.

```ts
type ProjectId = string; type BuildId = string; type ArtifactId = string;
type RelativePath = string; type Hash = string;
type Engine = 'pdflatex' | 'xelatex' | 'lualatex';
type Position = { line: number; character: number }; // UTF-16, 0-based
type Range = { start: Position; end: Position }; // end exclusive
type DocumentVersion = { generation: string; version: number };
type Location = { path: RelativePath; range: Range };
type ErrorCode = 'INVALID_ARGUMENT' | 'PATH_DENIED' | 'NOT_FOUND' |
  'PROJECT_BUSY' | 'NOT_TRUSTED' | 'TOOL_MISSING' | 'TOOL_FAILED' |
  'CONFLICT' | 'IO_ERROR' | 'ENCODING_UNSUPPORTED' | 'LIMIT_EXCEEDED' |
  'TIMEOUT' | 'CANCELED' | 'LSP_UNAVAILABLE' | 'STALE_VERSION' |
  'SYNC_UNAVAILABLE' | 'ARTIFACT_INVALID' | 'GIT_RESTRICTED' | 'INTERNAL';
type AppError = { code: ErrorCode; messageKey: string; retryable: boolean;
  details?: Record<string, string | number | boolean> };
interface DocumentSnapshot {
  path: RelativePath; text: string; diskHash: Hash; eol: 'LF'|'CRLF'|'MIXED'; bom: boolean;
  readOnly?: 'non-utf8' | 'symlink'; // non-utf8: text is a decoded view, not editable
}
interface SaveInput {
  projectId: ProjectId; path: RelativePath; text: string; // any line breaks; the file gets `eol`
  expectedDiskHash: Hash | null; // null = the file must not exist; no `force` flag exists
  buffer: DocumentVersion; eol: 'LF'|'CRLF'|'MIXED'; bom: boolean;
}
interface SaveResult { path: RelativePath; diskHash: Hash; buffer: DocumentVersion;
  eol: 'LF'|'CRLF'; eolNormalized: boolean } // MIXED is written as the file's majority (LF on a tie)
interface SaveOutcome { path: RelativePath; result?: SaveResult; error?: AppError }
// Payload of `workspace://fs-changed` (M2-05). kind is what is at the path now, after the debounce.
interface FsChange { path: RelativePath | ""; kind: "file" | "dir" | "removed" | "other"; diskHash?: Sha256 }
interface FsChanged { changes: FsChange[]; rescan: boolean }
// Session and Recovery Drafts (M2-06). Positions are 0-based line + UTF-16 character.
type Position = { line: number; character: number };
interface SessionTab { path: RelativePath; cursor: Position; anchor?: Position; scrollTop: number }
interface SessionState { projectId: ProjectId; activePath: RelativePath | null;
  layout: { sidebarVisible: boolean; pdfVisible: boolean; bottomVisible: boolean; activity: 'explorer'|'outline' };
  tabs: SessionTab[] } // panel sizes stay per window in the frontend; undo history is not kept
interface DraftPut { projectId: ProjectId; path: RelativePath; text: string;
  baseHash: Hash | null; buffer: DocumentVersion; eol: 'LF'|'CRLF'|'MIXED'; bom: boolean }
interface DraftAck { path: RelativePath; buffer: DocumentVersion; stored: boolean } // false: a later version was stored
interface DraftDiscard { projectId: ProjectId; path: RelativePath; saved?: DocumentVersion }
interface RecoveryDraft { path: RelativePath; text: string; baseHash: Hash | null;
  eol: 'LF'|'CRLF'|'MIXED'; bom: boolean; updatedAt: string }
// ProjectSummary also carries recoveryDrafts: number (Welcome offers to restore them).
interface Diagnostic {
  id: string; source: 'lsp'|'build'; severity: 'error'|'warning'|'info'|'hint';
  message: string; code?: string; location?: Location;
  buildId?: BuildId; buffer?: DocumentVersion; stale: boolean;
  accuracy?: 'exact'|'approximate'; // M4-04, Build diagnostics with a location: exact = file:line printed by the engine
  // (the column is unknown: the range is the start of the line); approximate = `on input line N` placed in the file on
  // top of TeX's file stack. A Build error's `l.N` context follows its message on a second line.
}
// Payload of `workspace://diagnostics` (M4-04): the whole set of one Build that ended (succeeded/failed; a canceled
// Build sends nothing). It replaces the previous Build's set, never LSP diagnostics; a gap needs no snapshot.
interface BuildDiagnostics { buildId: BuildId; status: 'succeeded'|'failed'; errorCode: string | null;
  failedTool: string | null; diagnostics: Diagnostic[]; // ≤ 1000, errors kept first; message ≤ 2000 characters
  // plus its `l.N` context ≤ 500 characters on a second line
  compiled: { path: RelativePath; sha256: Hash }[] } // manifest hash of each file a diagnostic points at (stale)
// `build_logs` (M4-04): Tauri Channel `onChunk`; `offset..end` = the source bytes of the stream that `text` decodes:
// resume from `end`, never from the text's length (an invalid byte arrives as U+FFFD, three bytes of text for one);
// text ends on a character boundary; `truncated`: the stream hit its cap and this chunk ends there (a finished log
// always ends with it).
interface LogChunk { stream: 'stdout'|'stderr'; offset: number; end: number; text: string; truncated: boolean }
interface BuildLogsInput { projectId: ProjectId; buildId: BuildId; cursor?: { stdout: number; stderr: number } }
interface Artifact {
  id: ArtifactId; buildId: BuildId; byteLength: number;
  hasSyncTex: boolean; viewerValidated: boolean; stale: boolean;
  mainDocument: RelativePath; // build.root_tex (M4-05)
  builtAt: string; // UTC ISO 8601; the timestamp of "Last successful build" (M4-05)
}
// M4-05: `artifact_status` / `artifact_ack` answer the Artifacts of one Main Document.
interface ArtifactStatus { mainDocument: RelativePath | null; lastGood: Artifact | null; candidate: Artifact | null }
interface ArtifactAck { projectId: ProjectId; artifactId: ArtifactId; verdict: 'valid' | 'invalid' }
// M5-02: `artifact_export` takes `{ projectId, artifactId }` only (never a path) and answers ExportResult | null
// (null: the native save dialog was canceled).
interface ExportResult { path: string } // absolute path of the written copy, as chosen in the dialog
// M5-02: the PDF viewer's state per Main Document (`session.viewer_json`).
type FitMode = 'fitWidth' | 'fitPage';
type ViewerZoom = FitMode | number; // a fixed scale: 1 = 100 %, 0.25..4
interface ViewerPosition { page: number; offset: number; zoom: ViewerZoom } // page one-based; offset 0..1 of that page
interface ViewerState { viewers: Record<RelativePath, ViewerPosition> } // `viewer_state_get`
interface ViewerStatePut { projectId: ProjectId; viewers: Record<RelativePath, ViewerPosition> } // replaces the map
// M5-02, owner decision D3: an external link of the PDF the user confirmed.
interface OpenUrlInput { url: string } // http, https or mailto; ≤ 2048 bytes; no control, whitespace or bidi characters
// M5-03, owner decision D6: SyncTeX space as the `synctex` CLI reports it: big points, origin at the top-left of the
// page's MediaBox, y down, before any /Rotate. The frontend does the single transform with PageBoxes (M5-04).
interface SyncForwardInput { projectId: ProjectId; artifactId: ArtifactId; path: RelativePath;
  line: number; // one-based, as SyncTeX counts
  column?: number } // accepted and ignored: no engine records columns, the CLI gets 0 ("not relevant")
interface SyncBox { page: number; x: number; y: number; width: number; height: number }
// page 1-based; the box of a whole typeset line: x = SyncTeX h (left edge), y = v - H (top edge), width = W,
// height = H (above the baseline, may be 0)
interface SyncInverseInput { projectId: ProjectId; artifactId: ArtifactId; page: number; x: number; y: number } // SyncTeX space
interface SyncLocation { path: RelativePath; line: number; column: number | null } // line one-based; column null (Column:-1)
interface PageBoxes { media: [number, number, number, number]; crop: [number, number, number, number];
  rotate: 0 | 90 | 180 | 270 } // PDF user space [x0, y0, x1, y1], inherited through /Parent; crop clipped to media
  // (media when absent or outside it, as PDF.js); an invalid MediaBox is Letter; /Rotate not a multiple of 90 is 0
interface BuildRequest { projectId: ProjectId; trigger: 'manual'|'auto'; requestId: string;
  activePath?: RelativePath; // backend resolves the Main Document via `% !TEX root` of activePath,
  // otherwise the Project's active Main Document (owner decision, M4-01: never the active file itself)
  clean?: boolean } // M4-02 "Clean and rebuild": empty the output directory first; manual only (auto + clean = INVALID_ARGUMENT)
// M4-01. Runtime states `queued`/`canceling` are never stored; `available` is true where the latexmk runner
// can enforce the process policy (macOS/Linux; false on Windows until Job Objects, #12) (M4-03).
interface BuildStatus { state: 'idle'|'queued'|'preparing'|'running'|'validating'|'canceling';
  active: { buildId: BuildId; trigger: 'manual'|'auto'; mainDocument: RelativePath; engine: Engine } | null;
  pending: 'manual'|'auto' | null; // the single coalesced request (the latest)
  last: { buildId: BuildId; trigger: 'manual'|'auto'; mainDocument: RelativePath; engine: Engine;
    status: 'succeeded'|'failed'|'canceled'; errorCode: string | null;
    failedTool: string | null } | null; // M4-03: the tool behind TOOL_MISSING/TOOL_FAILED (latexmk, the engine, biber…); null for errors in the document
  available: boolean }
interface BuildRequestOutcome { requestId: string; disposition: 'accepted'|'queued'|'ignored';
  mainDocument: RelativePath | null; mainDocumentChanged: boolean; engine: Engine | null;
  rejectedProgram: string | null; status: BuildStatus } // ignored: automatic while Auto build is off
interface ProjectSettings { engine: Engine; autoBuild: boolean; autoSave: boolean;
  debounceMs: number; timeoutSeconds: number } // also in WorkspaceState.settings
interface TableModel {
  cells: { value: string; mode: 'text'|'raw' }[][];
  alignments: ('l'|'c'|'r')[]; header: boolean;
  style: 'plain'|'grid'|'booktabs'; wrapper: 'tabular'|'table';
  caption?: string; label?: string;
}
```

Tauri `invoke` resolves a DTO or rejects with `AppError`; do not wrap success and error twice. Do not expose Rust exceptions or raw commands. Every scoped command requires an active `projectId` and verifies Trust when it runs document code (Build, Git); the SyncTeX commands run the pinned read-only `synctex` on existing Artifacts and are not gated (owner decision D5, ADR-0011, M5-03). Saving/reopening after conflicts requires an explicit updated hash; no generalized `force=true`.

## 4. IPC command inventory

| Module | Command | Additional input / output |
|---|---|---|
| Toolchain | `toolchain_detect`, `toolchain_set_path` | — / `{ input: { path: string \| null } }` (absolute directory or null for the platform default); `ToolchainReport { texbinDir, source: configured\|default\|none, tools: ToolStatus[] }` with ready/missing/invalid per tool (M1-05) |
| Workspace | `project_list`, `project_open_dialog`, `project_open_recent`, `project_create_dialog`, `project_locate_dialog`, `project_set_main_document`, `project_close` | Folders are chosen in native dialogs shown from Rust or come from the database (recents); the renderer never sends a filesystem path. Inputs: dialog `title`, `projectId`, `CreateProjectInput { title, language, bibliography, git }`, `SetMainDocumentInput { projectId, path }`; output `ProjectSummary[]` / `WorkspaceState { project, mainDocument, candidates, trustPrompt, capabilities }` (null when a dialog is canceled). Reopening a recent whose path now holds a different folder (other device/inode) fails with `CONFLICT` and asks for Locate instead of inheriting Trust (M2-01). `project_close` cancels an active Build and answers once its process tree is stopped (bounded to 5 s); quitting the app does the same before exiting (M4-03) |
| Workspace | `project_capabilities`, `project_set_trust`, `project_update_settings` | projectId / `{ input: { projectId, change: grant\|revoke\|enableRestrictedShellEscape\|disableRestrictedShellEscape, confirmed } }` / `{ input: { projectId, patch: { engine?, autoBuild?, autoSave?, debounceMs?, timeoutSeconds? } } }`; `Capabilities { build, git, shellEscape, texlabPath }` derived from Trust (`NOT_TRUSTED` without Trust, `error.needsConfirmation` without the second confirmation, M1-05; revoking also cancels the active Build and clears the queue, M4-01) / `ProjectSettings`: unknown fields and engines outside the allowlist are `INVALID_ARGUMENT`, `debounceMs` is clamped to 300–3000 and `timeoutSeconds` to 30–600; `autoBuild` is effective only with Trust; `shell_escape` stays with `project_set_trust` (M4-01) |
| Files | `fs_list`, `fs_read_text` | `{ input: { projectId, path } }` ("" = root); `FileEntry { name, path, kind: file\|dir\|symlink\|other }[]`, one directory at a time, `.git`/build output/OS metadata hidden, symlinks listed but never followed / DocumentSnapshot |
| Files | `fs_create`, `fs_rename`, `fs_delete_preview`, `fs_delete`, `fs_reveal` | `{ input: { projectId, path, kind } }` / `{ projectId, from, to }` (never replaces an existing target, no symlinks) / `{ projectId, path }` → `DeletePreview { paths, total }` / `{ projectId, path, expectedEntries }` (aborts with `CONFLICT` if the contents changed since confirmation) / reveal in the file manager. All require the Project to be the open Workspace (M2-02) |
| Files | `fs_convert_utf8` | `{ input: { projectId, path, expectedDiskHash } }` after UI confirmation (inputenc warning); rewrites only that file as UTF-8 if its hash is unchanged (`CONFLICT` otherwise); DocumentSnapshot. `fs_read_text` returns `DocumentSnapshot { path, text, diskHash, eol, bom, encoding, readOnly? }`: UTF-8 (BOM stripped) is editable, UTF-16 with BOM or Windows-1252 is a read-only decoded view, binaries (NUL in the first 8 KiB) are `ENCODING_UNSUPPORTED`, files over 5 MiB `LIMIT_EXCEEDED` (M2-03) |
| Files | `fs_save`, `fs_save_all` | `{ input: SaveInput }` / `{ inputs: SaveInput[] }` (≤ 500 files). Compare-and-swap: the disk hash is checked before writing and again right before the atomic rename (temp file in the same directory, fsync, rename; the replaced file's permissions are kept); a mismatch is `CONFLICT` and writes nothing, so "Keep my copy" re-sends with the hash the user was shown. A file that is no longer UTF-8 on disk is `ENCODING_UNSUPPORTED`; text over 5 MiB `LIMIT_EXCEEDED`. `fs_save` returns SaveResult; `fs_save_all` returns one SaveOutcome per file, each file independent (M2-04) |
| Session | `session_get`, `session_put` | `{ projectId }` / `{ input: SessionState }` (≤ 500 tabs, paths validated, open Workspace only); `SessionState \| null` / ACK. The stored viewer state is never changed by a put (M2-06; since M5-02 the SQL upsert itself leaves `viewer_json` alone, so a concurrent `viewer_state_put` is never undone) |
| Session | `viewer_state_get`, `viewer_state_put` | Implemented in M5-02: `{ projectId }` → `ViewerState` (`{ viewers: {} }` when nothing is stored; an entry that no longer validates, or whose Main Document is no longer a regular file of the Project Folder reached without symlinks, is dropped on the way out, so the next put prunes it); `{ input: ViewerStatePut }` → ACK, replacing the open Project's map. Validated in Rust (`domain::viewer`): payload ≤ 256 × (2 × 1024 + 160) + 1024 bytes, about 553 KiB, so any map the other bounds allow fits (`LIMIT_EXCEEDED` past it), ≤ 256 entries, keys valid Project paths ending in `.tex` (≤ 1024 bytes), `page` 1..100000, `offset` finite and 0..1, a numeric `zoom` finite and 0.25..4 (`INVALID_ARGUMENT` `error.invalidArgument` with `field`/`reason`; non-finite numbers such as `1e999` are refused). Open Workspace only. The frontend writes it with a debounce (800 ms) while the user scrolls or zooms and flushes it when the Workspace closes; since a put replaces the map, it is never sent before the stored map was read (a failed `viewer_state_get` is retried before the first put, and the put waits while it keeps failing), and a Main Document whose path is over 1024 bytes is not remembered; kept apart from `session_put`, which runs at editor frequency |
| Session | `draft_put`, `draft_list`, `draft_discard` | `{ input: DraftPut }` (text ≤ 5 MiB) → `DraftAck`; `{ projectId }` → `RecoveryDraft[]`; `{ input: DraftDiscard }` → whether a draft was deleted. A put is ignored when the stored draft is a later version of the same buffer generation; a discard with `saved` deletes only a draft taken from that generation at or before that version, without `saved` it is the user's explicit discard (M2-06) |
| App | `app_close_resolve` | `{ proceed }`: answer to `app://close-requested`; true exits the app, false keeps the window (the user canceled) (M2-06) |
| Language | `lsp_start`, `lsp_stop`, `lsp_restart` | `{ projectId }` (open Workspace only) → `LspStatus { state: stopped\|starting\|ready\|degraded\|failed, reason?: "lsp.missing"\|"lsp.failed" }`. TexLab starts with the Workspace and stops on close/switch; `lsp_start` returns the current status (starting it if needed) and is the snapshot taken after subscribing to `workspace://lsp-state`; `lsp_restart` replays the open buffers and resets the restart budget (M3-01) |
| Language | `lsp_connect`, `lsp_send` | Transport for `@codemirror/lsp-client` (M3-02, replaces the planned `lsp_open/change/save/close`): `lsp_connect { projectId, onMessage: Channel<string> }` → `LspConnection { rootUri }` (canonical, ends in `/`); the bridge's responses and notifications stream into the channel (a reconnect replaces it). `lsp_send { projectId, message }` passes one JSON-RPC message (≤ 2 × 5 MiB + 64 KiB) to the bridge, which validates it; with no server running, requests are answered with an error at once |
| Language | `lsp_complete`, `lsp_hover`, `lsp_definition`, `lsp_references`, `lsp_symbols` | path, version, position depending on method, requestId; typed DTO and version |
| Language | `lsp_cancel` | requestId; ACK |
| Build | `build_request`, `build_cancel`, `build_status`, `build_logs` | `{ input: BuildRequest }` → `BuildRequestOutcome`; `{ input: { projectId, buildId? } }` → `BuildStatus` (cancels the active Build, only `buildId` if given, and always discards the pending request); `{ projectId }` → `BuildStatus` (snapshot after subscribing to `workspace://build-state`); `build_logs { input: BuildLogsInput, onChunk: Channel<LogChunk> }` → null (M4-04): streams that Build's log from `cursor` (the start when absent) in chunks of at most 64 KiB and follows it until the Build ends; a later call (a reconnect with the cursor received so far, another Build) supersedes the stream; `INVALID_ARGUMENT` when `buildId` isn't a UUID, `NOT_FOUND` (`details.what = buildLog`) when that Build of the open Project has no log (it ended before latexmk ran, or the log was pruned). `build_request` checks, in order: open Workspace (`PROJECT_BUSY`), Trust (`NOT_TRUSTED`), Main Document (`NOT_FOUND` `build.noMainDocument` with `details.action = chooseMainDocument`; `INVALID_ARGUMENT` `build.invalidRoot` when `% !TEX root` leaves the Project or names no `.tex` file), a Main Document name latexmk can't be given safely (`INVALID_ARGUMENT` `build.unsafeName` with `details.path`, `details.reason` = `character`|`leadingDash`|`notTex`|`folder` and `details.character`; rename it, TRD §5, M4-03), latexmk and the resolved engine (`TOOL_MISSING` `build.toolMissing` with `details.tool`, judged from the last detection of the same TeX bin directory, waiting up to 20 s for one in flight or running one when there is none (M4-03), else by the executable's presence), and the runner (`TOOL_MISSING` `build.unavailable` where none can run, M4-03). Only then is a `% !TEX root` Main Document persisted. `clean: true` ("Clean and rebuild", M4-02) is accepted only with `trigger: "manual"` (`INVALID_ARGUMENT` with `details.field = clean` otherwise); it survives coalescing until a Build runs it (a later request replacing the pending one keeps it; cancel discards it with the queue) and empties the output directory in that Build's `preparing` phase. The frontend runs `fs_save_all` first, after waiting for saves already in flight, and sends nothing if any file fails (M4-01) |
| PDF | `artifact_export` | Implemented in M5-02: `{ input: { projectId, artifactId } }` → `ExportResult \| null`. Only the current Last Good Artifact of its Main Document is exportable (a candidate, a rejected or a superseded Artifact is `CONFLICT` `artifact.notLastGood`; unknown `NOT_FOUND` `artifact.notFound`), checked before the dialog and again after it, under the Project's operation lock (the one the cache sweep takes) for the check and the copy; the Artifact is also marked as held by the viewer before the dialog, so the sweep keeps it. A Build promoted while the dialog is open makes the export `CONFLICT` and nothing is written. A `SaveDestination` port (adapter: the native save dialog shown from Rust, off the main thread, proposing `<Main Document stem>.pdf`) chooses the path; cancel answers null and writes nothing. The path is checked again in Rust: absolute, UTF-8, a file name ending in `.pdf` (`INVALID_ARGUMENT` `artifact.exportExtension`; never appended, which could replace a file the dialog didn't confirm), an existing folder (`INVALID_ARGUMENT` `error.invalidArgument`), not a directory and never inside the app cache, lexically, through a symlinked folder or by device and inode of each parent (`PATH_DENIED` `artifact.exportDenied`, `reason: directory\|appCache`). Inside the Project Folder is allowed (owner decision D4): the new PDF is a new Project file, so the Artifact reads Stale ("Out of date") afterwards, and no Build is triggered. Safe write: a temp file created (no-follow, `create_new`) in the destination folder, the Artifact's PDF copied from its recorded key (read-only; the Artifact is never touched), fsync, read back and compared with `pdf_sha256` and `byteLength`, atomic rename over the destination, the folder fsynced; on any failure the temp file is removed and an existing destination is unchanged (`IO_ERROR` `artifact.exportFailed`, `reason: hashMismatch` when the copy didn't match). A symlink at the destination is replaced by the rename (the link itself), never written through. Open Workspace only; waits for the startup re-validation |
| PDF | `artifact_status`, `artifact_get`, `artifact_read_pdf`, `artifact_ack` | Implemented in M4-05: `{ input: { projectId, mainDocument? } }` → `ArtifactStatus` for that Main Document (the active one by default): its Last Good Artifact (shown with `builtAt` as "Last successful build" when a later Build fails) and pending candidate, the snapshot after subscribing to the Artifact events; `{ input: { projectId, artifactId } }` → `Artifact` (`stale` computed now, `NOT_FOUND` `artifact.notFound` otherwise); `{ input: { projectId, artifactId, begin, end } }` → raw `ArrayBuffer` (`tauri::ipc::Response`, TRD §6 `pdf_range`): bytes `begin..end` of a registered Artifact's PDF, `end` exclusive and clamped to its length, at most 16 MiB per call, read through the Artifact's recorded key (`artifacts/<buildId>/<name>` only, no symlinks); `{ input: ArtifactAck }` → `ArtifactStatus` after promoting (`valid`) or failing the Build with `ARTIFACT_INVALID` (`invalid`); a superseded, canceled or already answered candidate is `CONFLICT` `artifact.notCandidate`, an unknown one `NOT_FOUND`, a `valid` ack for files that no longer match `ARTIFACT_INVALID` `artifact.invalid` (the Build fails). All of them require the Project to be the open Workspace; Stale compares the Project Folder (same scan and exclusions as the snapshot, disk only) with the Artifact's manifest |
| System | `system_open_url` | Implemented in M5-02 (owner decision D3): `{ input: { url } }` → ACK. Opens an external link of the PDF that the user confirmed (the UI shows the full URL first) in the system's default handler through `tauri-plugin-opener`, called from Rust (no capability or ACL change). Validated in `domain::link` (scheme `http`, `https` or `mailto`, case-insensitive; ≤ 2048 bytes; none of U+0000–U+0020, U+007F–U+00A0, U+00AD, U+061C, U+1680, U+180E, U+2000–U+200F, U+2028–U+202F, U+205F–U+206F, U+3000, U+FEFF, the same set the frontend checks; no `\` in `http(s)`, which WHATWG parsers read as `/`; a host for `http(s)`; for `mailto` something after the colon and only the query fields `to`, `cc`, `bcc`, `subject`, `body`), then parsed with the `url` crate: the input must already be its normalized form (`url.as_str()` byte for byte, an IDN host in punycode), the scheme must be the one checked and the parsed host the one the policy read. What is opened is that string, which is exactly what the confirmation showed: the frontend sends and displays `new URL(u).href` (with the host as written beside it when it is an IDN). Anything else `INVALID_ARGUMENT` `link.notAllowed`, never rewritten. The renderer has no other way to open a URL or a file |
| Sync | `sync_forward`, `sync_inverse`, `artifact_page_boxes` | Implemented in M5-03: `{ input: SyncForwardInput }` → `SyncBox[]`; `{ input: SyncInverseInput }` → `SyncLocation[]`; `{ input: { projectId, artifactId } }` → `PageBoxes[]` (one per page, read with lopdf on first request and kept in memory per Artifact). Results are in the CLI's order (its ranking), duplicates removed, at most 16; no result is an empty list, never an error. SyncTeX answers a line that was not typeset with its nearest record, and the CLI does not say whether a match was exact: for a line inside the file (a blank line, a comment, the preamble) that answer is kept, as editors do, because a jump to the nearest content is more useful than nothing; a line past the file's last line (as an editor counts lines, read from the Project file, which the stale guard has just found equal to what was compiled) is answered with an empty list without running the CLI, because SyncTeX would answer it with the document's last boxes. A file TeX never read (a `.bib`) also gives an empty list. Inverse round trip (M5-04; a known SyncTeX limitation: `synctex edit` can pair the enclosing line box's file with the nearest child's line and name a line the point is not on, e.g. `main.tex` line 9 for the first word of `multi-file`'s `chapters/method.tex` line 9): every candidate is confirmed by `synctex view` of its line, whose boxes must hold the point on the same page (2 pt tolerance, max(4 pt, H/2) below the baseline), at most 4 checked; unconfirmed ones are dropped and none left is an empty list, never a wrong location. Paths cross the manifest both ways: forward needs a manifest entry and gives `synctex view` the name TeX recorded for it in the SyncTeX file (so `\input{../x}`, NFC/NFD and letter-case spellings work; the names are read once per Artifact, at most 64 MiB decompressed and 4 KiB per line, and a file that can't be read that way falls back to the snapshot path and is not read again); inverse normalizes `Input:` lexically and keeps only names inside the Artifact's snapshot that are manifest entries (exactly, else by a unique canonical-decomposition match for Latin, Greek, Cyrillic and kana names, else by a unique case-insensitive match; anything ambiguous maps to nothing), so TeX distribution files, the aux file and anything outside the Project Folder are never returned. Stale guard per file (not `Artifact.stale`): the file's disk hash from the Stale scanner against its manifest SHA-256; forward checks the requested file, inverse the best location (alternatives in changed files are dropped): `STALE_VERSION` `sync.stale` with `details.path` and `details.reason` = `diskChanged`\|`deleted`, or `sync.notInBuild` with `reason = notInBuild`; no geometry is returned. No buffer hash crosses IPC: the frontend refuses first when the buffer is dirty or its `diskHash` differs from the compiled hash. Errors: unknown Artifact, or one whose PDF vanished from the cache, `NOT_FOUND` `artifact.notFound`, another Workspace's `PROJECT_BUSY` (as the other `artifact_*` commands; each request also marks the Artifact as held by the viewer, so the cache sweep keeps it, as `artifact_read_pdf` does); no SyncTeX file `SYNC_UNAVAILABLE` `sync.noFile`; `synctex` missing or invalid in the toolchain detection `TOOL_MISSING` `sync.toolMissing` (`details.tool = synctex`); the CLI failing (an exit status, or error output over 64 KiB) `TOOL_FAILED` `sync.failed`, past 5 s `TIMEOUT` `sync.timeout` (retryable; the process tree is stopped); out-of-range line/page/coordinates `INVALID_ARGUMENT`; a Project file name with a control or shell-active character (`` ` $ " \ ``) `INVALID_ARGUMENT` `sync.unsafePath`, an app cache path with one `IO_ERROR` `sync.unsafeCachePath` (POSIX rule; Windows paths need their own, #12). Page boxes: PDFs up to 100 MiB, lopdf with each stream decompressed to at most 16 MiB, one first read per Artifact at a time; a page kid that is not a page dictionary keeps its slot as a default page; boxes beyond ±1,000,000 points fall back like invalid ones. The CLI runs with a closed argv (`view -i <line>:0:<name> -o <pdf>`, `edit -o <page>:<x>:<y>:<pdf>`), by absolute path, with no environment at all (it would run `SYNCTEX_VIEWER`/`SYNCTEX_EDITOR`), stdin closed, `cwd` = the Artifact directory and 256 KiB of output (stopped past it, only whole lines parsed). Trust is not required (D5) |
| Bibliography | `bib_list`, `bib_validate_entry` | filter, key/type/fields, buffer versions; entries/errors/generated code |
| Git | `git_status`, `git_init`, `git_diff`, `git_stage`, `git_unstage`, `git_commit`, `git_history` | paths/side/message/expected index fingerprint; status/diff/commit summary |
| Settings | `settings_get`, `settings_update` | whitelisted patch; settings |
| Updates | `update_check`, `update_install` | — / version; availability, verified signature (the only network call, ADR-0016) |

Bibliography: the buffer index is updated by document commands even if the LSP is disabled (the `lsp_open/change` adapter does not run a process when disabled, it only syncs the volatile model; consider renaming to `document_*` in a spike). Generating entries does not write to disk; the frontend applies the edit and persists it via fs_save. Builders are pure frontend functions and do not require native commands. The PDF ack verifies identity and that the candidate is still active; the backend independently validates existence/hash and does not trust the ack for permissions.

## 5. Events and concurrency

Events `workspace://fs-changed`, `workspace://lsp-state`, `workspace://diagnostics`, `workspace://build-state`, `workspace://artifact-candidate`, `workspace://artifact-ready`, `workspace://git-changed`. Payload envelope `{projectId, workspaceGeneration, sequence, emittedAt, payload}`; build events carry buildId, diagnostics carry path/version. `sequence` is monotonic per stream/generation; on detecting a gap, refresh the snapshot. High-frequency logs go through a Tauri Channel associated with buildId `{stream, offset, text, truncated}` with a bounded buffer; `build_logs` allows resuming. Subscribe before requesting the snapshot; reconcile by sequence. Unsubscribe on close and reject events from a previous workspace. Do not use broadcast for sensitive text if there are additional windows. States are derived from the backend, not optimistic for build/Git/save. Serialize per document and mutating operations; locks are not held while waiting on the UI. `git_commit` checks the index fingerprint before executing to avoid committing staged changes different from those reviewed; a residual external race is reported. Event handlers must not trigger save loops.

`workspace://lsp-state` (M3-01): `LspStatus` in the envelope, one stream per Workspace generation. The bridge (`crates/infrastructure/src/lsp`) spawns the TexLab sidecar next to the executable with a temp-dir `cwd`, a cleared environment and an empty PATH without Trust (the TeX bin directory with Trust), answers the client's `initialize`/`shutdown` from its own handshake, remaps request ids (10 s timeout, `$/cancelRequest`), bounds the queue to the server (a full queue answers "busy"), answers server requests itself (`workspace/configuration` with the restricted settings, `applyEdit` refused, anything else `MethodNotFound`), drops external locations/diagnostics and completion commands, and clamps diagnostic ranges. An unexpected exit restarts with 1/2/4 s backoff (`degraded`) and replays the open buffers; more exits than the backoff length within 60 s end in `failed`.

Document sync (M3-02): the editor shows one view whose state is swapped per tab and buffers change while hidden, so the client's workspace follows the buffer registry, not the view: a buffer created for a `.tex`/`.sty`/`.cls`/`.bib`… path is opened (`didOpen`, version monotonic per URI), a replaced buffer (new generation: reload, recovery, move) is closed and reopened, a dropped one is closed. Each sync diffs the last text sent against the buffer's text (the view plugin's own change record is used when it saw every change), 300 ms after typing and before every request; incremental when the server negotiates it (whole text under 1 KiB, as the library does). URIs are built from `rootUri` with the URL parser (percent-encoding; dot segments normalized and checked). Edits proposed by the server are never applied. The client connects when TexLab first reports `ready` and on any later `ready` that didn't come from `degraded` (the bridge replays buffers itself after a crash); closing the Project disconnects it.

`workspace://build-state` (M4-01): `BuildStatus` in the envelope, one stream per Workspace generation, emitted on every change of the scheduler (`crates/infrastructure/src/build.rs` driving the sans-IO `application::build::Scheduler`). Policy: one active Build per Workspace; a single pending request, the most recent (a waiting manual request keeps priority over a later automatic one but takes its plan); a manual request while idle starts at once and discards a debounced automatic one; automatic requests are debounced (trailing, `debounceMs`) and a new one restarts the wait; cancel discards the pending request (a cancel naming a Build that already ended changes nothing); a queued request runs the gate again when it starts (same active file; a changed engine, Main Document, timeout, shell-escape, Auto build or Trust applies, and a refused one is dropped and the state published); turning Auto build off drops a pending automatic request; revoking Trust or restricted shell-escape cancels the active Build and clears the queue; an executor that panics ends its Build as `failed` with `INTERNAL`; closing the Workspace (or opening another Project, Locate) cancels the active Build and drops the queue, and a result that still arrives is recorded as `canceled`, never promoted or published. The `build` row is inserted as `preparing` and follows `running`/`validating` to a terminal status with `finished_at`; a terminal row is never rewritten. No lock is held while a Build runs. The frontend requests `trigger: "auto"` after a successful save (one request per save-all batch, never from the guard's own saves, never on a failed save; gate refusals of automatic requests show no banner) and, with `autoSave`, saves all dirty buffers `debounceMs` after the last edit.

`workspace://artifact-candidate` / `workspace://artifact-ready` (M4-05): `Artifact` in the envelope, one sequence per stream and Workspace generation. The candidate event is emitted once the scheduler has accepted a succeeded Build of the open Workspace (never for a canceled one or after close); the ready event after a promotion. The frontend's PDF viewer (`app/src/features/pdf`, M5-01; the M4-05 harness until then) opens each candidate once through `PDFDataRangeTransport` fed by `artifact_read_pdf` (pinned pdfjs-dist, local worker, document + first page painted, 30 s) and answers `artifact_ack`, once per candidate even if both the event and the snapshot report it; it keeps the opened document and shows it when the ack's answer, `workspace://artifact-ready` or `artifact_status` reports it as the Last Good Artifact (the previous one stays on screen until then), and releases it if the ack is refused; an older candidate superseded while it is being opened is abandoned without an ack, and a document error raised only while drawing its first page leaves it un-acked with the "couldn't be read" message instead of `invalid`. It sends `invalid` only for PDF.js's own document errors (`InvalidPDFException`, `FormatError` — reported by the 6.5 worker as `UnknownErrorException` with `FormatError` details —, `MissingPDFException`, `PasswordException`); an IPC read error or a timeout is retried once and then the candidate is left un-acked ("couldn't be read"), and a PDF over the viewer's 100 MiB limit is left un-acked with its own message: the Build is not failed for what the viewer couldn't do, the backend discards the candidate when a newer one arrives or the Workspace closes, and the Last Good Artifact stays; a Project Folder change (`workspace://fs-changed`) refreshes `artifact_status`, so Stale follows the disk.

`workspace://diagnostics` and the log channel (M4-04): when a Build of the open Workspace ends normally the runner has already parsed its diagnostics (TRD §5) and the backend emits `BuildDiagnostics` in the envelope (one stream per Workspace generation, its own sequence); a canceled Build, or one that outlived its Workspace, emits nothing. A Build that failed before latexmk ran (snapshot errors, a missing tool) emits its `errorCode`/`failedTool` with no diagnostics; the UI words that failure as one unlocated problem. The log is kept in memory per Build (16 MiB stdout + 4 MiB stderr, the last 4 Builds) as raw bytes per stream in arrival order; `build_logs` reads it by byte cursor (each chunk says the source bytes it covers, `offset..end`), so a multi-byte sequence split between two writes waits for its last byte, and invalid UTF-8 becomes U+FFFD without moving the cursor. A stream ends when its Build's log is finished; if the Build is no longer running and its log was never finished (the runner stopped abnormally), the stream finishes it and ends. When the Build ends, its log is written to `logs/<buildId>/` in the Project's cache (`build.log_key = logs/<buildId>`, `build.log_truncated`), where `build_logs` finds it once it leaves memory; the 8 most recent per Project are kept, and a pruned log's `build.log_key` is set back to NULL.

`app://close-requested` (M2-06, no payload, not an envelope): closing the window or quitting is held back and announced to the frontend, which resolves unsaved changes (Save all / Discard / Cancel), flushes Recovery Drafts and the session, and answers with `app_close_resolve`. A second request more than 3 s after an unanswered one closes anyway (the frontend may be stuck; drafts are already stored), and after `proceed` the process exits within 3 s even if the event loop doesn't wind down.

Recovery Drafts (M2-06, FR-12/NFR-04): the frontend writes a draft at most 1 s after the first unsaved edit (a throttle, so continuous typing still writes every second) with the buffer's base hash, generation and version, and drops the one it wrote once the buffer is clean again (after a save with no later edit, an undo back to the disk text, Reload). Writes per path are serialized. Discarding changes (closing a tab or the Project with Discard, Reload in a conflict, discarding a recovered draft) deletes the draft explicitly. On opening a Project its drafts are compared with the disk: text equal to the disk is dropped; a matching base hash (or base null and no file) is restored as unsaved changes on top of the disk version, with the session's cursor; otherwise the user chooses (changed: Compare, Recover my copy, Use disk version, Decide later; deleted: Restore as new file at the same path, created on save, Discard, Decide later). Discarding asks for confirmation; Decide later keeps the draft and opening that file asks again. Recovering never writes to disk.

`workspace://fs-changed` (M2-05): one `notify` watcher per open Workspace, started on open and dropped on close or when another Project opens (each open bumps `workspaceGeneration`; batches of an older generation are not emitted). Raw events are grouped by Project-relative path and flushed after 200 ms without events, or after 1 s of continuous events; each path is then resolved against the disk (`file` with the SHA-256 of files up to 5 MiB, `dir`, `removed`, `other` for symlinks/special files). Our own atomic-save temp files, `.git`/VCS internals, `_latex-editor-out` and OS metadata are never reported. A watcher error or overflow, or more than 1,000 paths in one batch, becomes `rescan: true` with no changes: refresh every listing and re-check every open buffer, as on a sequence gap. Own writes are recognized by hash, not by timing: a `file` change whose hash equals the buffer's last saved/read hash is ignored, and a check that arrives while that path is being saved waits for the save to settle. Clean buffers follow the disk in place (minimal diff, cursor and undo kept); a buffer with unsaved changes, or whose file is gone, gets the conflict dialog; a clean file removed and reappearing with the same hash in the same batch (an external move) keeps its tab at the new path. The frontend never saves in response to an event. The watcher only invalidates: saving stays compare-and-swap, so a missed event is still caught on write.

## 6. Build manifest and cache

```json
{
  "schemaVersion": 1,
  "buildId": "<uuid>",
  "projectId": "<uuid>",
  "rootTex": "thesis/main.tex",
  "engine": "pdflatex",
  "shellEscape": "off",
  "entries": [ { "path": "thesis/main.tex", "sha256": "<64 hex>" } ],
  "mainKey": "main-<24 hex>",
  "snapshotRootKey": "main/<mainKey>/src",
  "outputRootKey": "main/<mainKey>/src/thesis/_latex-editor-out",
  "tools": { "latexmk": "<version> | null", "engine": "<version> | null" }
}
```

Cache layout (ADR-0012, implemented in M4-02 by `crates/infrastructure/src/snapshot.rs` behind the `Snapshotter` port):

```text
appCache/projects/<projectId>/main/<mainKey>/snapshot.json                       incremental sync state (internal)
appCache/projects/<projectId>/main/<mainKey>/output-mode.json                    engine + shell-escape the output directory was built with (internal, M4-03)
appCache/projects/<projectId>/main/<mainKey>/src/                                the snapshot (Project-relative paths)
appCache/projects/<projectId>/main/<mainKey>/src/<Main Document dir>/_latex-editor-out/   output directory (auxiliaries)
appCache/projects/<projectId>/artifacts/<buildId>/manifest.json                  the Build's manifest
appCache/projects/<projectId>/artifacts/<buildId>/<job>.pdf, <job>.synctex.gz     the Artifact (M4-05), immutable
appCache/projects/<projectId>/artifacts/.tmp-<pid>-<buildId>/                     a candidate being published (M4-05)
appCache/projects/<projectId>/logs/<buildId>/{stdout,stderr}.log, meta.json        the Build's log (M4-04; the 8 most recent)
```

Keys are relative to `appCache/projects/<projectId>/`. `mainKey` is a single path component derived from the Main Document's Project-relative path (a readable ASCII stem plus the first 24 hex digits of its SHA-256), so each Main Document has its own snapshot and output directory. The output directory lives inside the snapshot next to the Main Document, because the compile `cwd` is the Main Document's directory (`-cd`) and `openout_any=p` only lets TeX write inside the cwd tree (TRD §5); the sync never copies into it or deletes from it, and "Clean and rebuild" empties only it. Entries are sorted by path; snapshot paths equal Project paths. The manifest is written after the snapshot is verified (hash before copying, hash of the bytes copied, hash of the Project again afterwards; one retry if the Project changed, then a retryable `CONFLICT`), so it never describes bytes that were not compiled; `build.manifest_key` points at it (`artifacts/<buildId>/manifest.json`). `tools` holds the versions the last toolchain detection reported for latexmk and the engine (`null` when that tool was judged ready without a detection, M4-03). A Build that fails while preparing writes no manifest; one that fails or is canceled after preparing has its manifest deleted (and its `artifacts/<buildId>/` directory when nothing else is in it; a directory that holds an Artifact keeps its manifest, M4-05) and `build.manifest_key` set back to NULL, so the column only ever points at an existing manifest of a Build that may become an Artifact. The cache sweep counts only directories that hold a PDF toward `keep_recent`, and deletes unprotected directories without one (left by a crash); callers protect Builds in flight. `rootTex` is the Main Document as requested (`build.root_tex`); `entries`, `mainKey` and the keys use the spelling in the directory listings, so a Main Document stored NFC while the file is NFD on disk (or in another letter case on a case-insensitive volume) maps to the same snapshot. Snapshot failures end the Build as `failed` with `build.error_code` `LIMIT_EXCEEDED` (more than 10,000 files or 512 MiB), `CONFLICT` (the Project kept changing), `NOT_FOUND` (the Main Document is not a regular file), `PATH_DENIED` (two Project paths differ only in letter case, or in Unicode normalization when the cache volume folds it, and would be one file in the cache) or `IO_ERROR`; cancellation while preparing ends it as `canceled` and leaves a consistent snapshot (copies are atomic and the sync state only lists what `src` holds). Runner failures (M4-03, TRD §5): `TOOL_MISSING` (latexmk, the engine or a helper is not an executable in the TeX bin directory; latexmk and the engine are checked before spawning), `TOOL_FAILED` (with `failedTool` when latexmk reports a helper such as Biber failing, without it for errors in the document), `TIMEOUT`, `ARTIFACT_INVALID` (exit 0 without a PDF; the previous PDF is removed before latexmk runs) and `INVALID_ARGUMENT` (the runner's own check of the Main Document's name). A Build whose engine or shell-escape mode differs from the one recorded in `output-mode.json` (or with no readable record next to a non-empty output directory) starts with the output directory emptied.

Private JSON record generated by the backend; do not accept a user-supplied manifest. Map the absolute SyncTeX path to a relative path only if it falls within the registered snapshot. Keep the PDF and sync pair immutable. Startup: mark preparing/running/validating Builds as interrupted, clean up temporaries only if there is no live instance that owns them; restore the Last Good Artifact if one exists and re-validate the PDF, do not rebuild automatically. Implemented in M4-05: publishing copies the PDF (hashing the bytes copied and validating the copy), the SyncTeX file and the manifest into `artifacts/.tmp-<pid>-<buildId>/`, then replaces `artifacts/<buildId>/` with it by a rename, so an Artifact directory never holds a half-written pair; a missing SyncTeX file does not reject the PDF (`hasSyncTex: false`). The output directory persists and the runner keeps the SyncTeX file between Builds, so a SyncTeX file is paired with the PDF only when its mtime is no older (2 s tolerance) than what it describes: the PDF, or with XeLaTeX the `.xdv` xdvipdfmx made it from (a rerun of only xdvipdfmx keeps a matching `.xdv` + SyncTeX pair); an older one gives `hasSyncTex: false`. At startup, `mark_interrupted` runs during setup; the rest runs on a background thread so the window isn't held, and the PDF commands wait for it before serving any Artifact: candidates never validated are dropped (rows and files), every Last Good Artifact is re-validated (exists, length, `pdf_sha256`) — only a PDF that is gone, has another length or hash, or a link or other file in its place drops the row and, by cascade, the pointer; one that can't be read (permissions, I/O) is kept as it is; a SyncTeX file that went missing only clears `synctex_key` — and each Project is swept; nothing is rebuilt. The sweep (on start, and on close of a Workspace or when another Project opens) runs under the Project's workspace operation lock (no snapshot or manifest is prepared meanwhile), keeps every Last Good Artifact, un-acked candidates, Builds in flight and the Artifacts the viewer read in that Workspace, then up to 3 recent Artifacts or the 1 GiB quota; it asks the database again right before deleting each directory (a Workspace reopened meanwhile keeps a new Build's directory), reports a deletion that fails and goes on, removes a `.tmp-<pid>-…` directory only when that pid is not this instance and not a live process, skips symlinks and never deletes outside `artifacts/`. Stale reuses a file's previous hash only when its size and mtime are unchanged and its mtime is older than the start of the scan that hashed it by more than 2 s. Export only the selected PDF through a dialog and with overwrite confirmation. Schema migrations and fixtures are tested before implementing business logic.
