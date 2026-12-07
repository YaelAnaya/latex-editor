# App Flow

**Version:** 0.1.0 · **Principle:** one active Workspace, navigation oriented around files and tasks, not administrative pages.

## 1. Navigation map

```mermaid
flowchart TD
  Start[Start] --> Recover{Recoverable session?}
  Recover -->|Yes| Recovery[Review recovery]
  Recover -->|No| Welcome[Welcome / recents]
  Recovery -->|Restore| Work[Workspace]
  Recovery -->|Later| Welcome
  Welcome --> New[Create Project]
  Welcome --> Open[Open folder / recent]
  Welcome --> Settings[Settings]
  New -->|Born with Trust| Work
  Open --> Root[Validate Main Document]
  Root --> Trust[Project Trust]
  Trust --> Work
  Work --> Explorer[Explorer / tabs]
  Work --> Outline[Outline]
  Work --> Bib[Bibliography]
  Work --> Git[Source control]
  Work --> PDF[PDF preview]
  Work --> Problems[Problems / Build log]
  Work --> Eq[Equation builder]
  Work --> Tbl[Table builder]
  Work --> Settings
  Settings -->|Back| Work
  Work -->|Close / switch| Close[Resolve changes and Build]
  Close --> Welcome
```

SPA routes: `/` welcome, `/workspace/:projectId`, `/settings` (returns to the previous context). The settings view opened from welcome returns to welcome. Side panels, bottom panel, tabs, and builders are Workspace state; they do not change the URL. Code navigation has its own location stack (not browser history). Dialogs are triggered only by an action or a conflict; if they do not block a task, prefer inline banners. Single-instance app: relaunching it focuses the existing window; opening another Project goes through the close flow. Bibliography, Source Control, and builders are v1.1 (ADR-0014).

## 2. First launch and toolchain

1. Show Welcome with Create Project, Open folder, recents, and tool status. Detect binaries in the background; do not force installing TeX before writing.
2. If a dependency is missing, show a card with the tool, its purpose, the official installation instructions, an executable path selector, and Revalidate. Do not run automatic installation.
3. Create Project: choose a new/empty folder, name, minimal article template with `babel` for the UI language (option to add bibliography and Git). The created Project is born with Trust and does not show a trust dialog. Summary before writing. If it already contains files, offer to open the existing one or choose another folder; do not overwrite.
4. Open: native dialog, validate accessibility, detect `main.tex`/candidates. If there is no candidate, allow editing and ask to select/create a Main Document before building. If there are several, choose explicitly.
5. Trust: dialog with the Project Folder path and consequences. "Trust and enable tools" or "Open for editing only". Change Trust from the Project settings. If rejected, keep the editor, language assistance, and builders; disable Build and Git with an explanation (ADR-0011).
6. Enter the Workspace; open the Main Document if it exists; restore valid panels and tabs. LSP starts in the background (restricted, with or without Trust). Show "Preparing assistance" without blocking the keyboard.

## 3. Everyday editing (FR-01–05, FR-10)

- Explorer: click opens a file, double click is not a requirement; context menu New file/folder, Rename, Delete, and Reveal. Delete confirms the list of affected items; if there are unsaved changes, resolve them first. Do not automate changes to `\input` or includes; warn on rename.
- Tabs: dirty indicator, close, optional pin outside the MVP; switching preserves cursor/scroll/undo. Ctrl/Cmd+S saves; Ctrl/Cmd+Shift+S saves all. Closing a dirty tab offers Save / Discard / Cancel; save errors keep the tab.
- Autocompletion on typing in context or Ctrl/Cmd+Space; the list shows type/symbol and detail, Enter/Tab accepts, Escape cancels. The hover tooltip does not steal focus and has a keyboard equivalent.
- Go to definition with F12/menu; references with Shift+F12 → results panel grouped by file; choosing a result navigates, back/forward history. If there are no results, a neutral message. Details (M3-04):
  - Hover appears only if the server negotiated it: on pointer pause, or at the cursor with Ctrl/Cmd+K Ctrl/Cmd+I (Escape closes it; the focus stays in the editor and the text is announced). Server Markdown is sanitized (no scripts, handlers, styles or images; links have no target and never open); plain text is shown as text; no content → no tooltip.
  - The editor's context menu (right click acts on the clicked word) offers Go to definition, Find references, Show information, Go back and Go forward.
  - Definition jumps to the first destination inside the Project Folder, opening it in a tab. A destination outside it (or a URI that doesn't map to a Project path) is never opened: an inline notice above the editor shows it as a plain path.
  - References open the bottom panel on References and move the focus to the list (files that aren't open are read for their line text). ↑/↓/Home/End/PageUp/PageDown move, Enter or a click jumps, Escape returns to the editor. External locations are listed, marked "outside the Project" and are not navigable.
  - History is its own stack (not routes): definition and reference jumps record where the cursor was. Back/forward: Ctrl/Cmd+[ and Ctrl/Cmd+] anywhere in the Workspace, plus Alt+←/→ on Windows and Linux (on macOS Alt+arrows stay word movement). Ctrl/Cmd+[ / ] no longer indent in the editor (Tab / Shift+Tab do). The history is cleared when the Project changes.
- Outline: symbol hierarchy of the active file; click jumps and temporarily highlights; updates on tab change; does not list the whole Project if only local symbols exist. If there is no semantic support, show a limited structure or an unavailable state.

## 4. Build and fixing (FR-06–09)

```mermaid
flowchart TD
  Edit[Edit files] --> Save[Save]
  Save -->|Conflict/error| Resolve[Resolve and retry]
  Resolve --> Save
  Save -->|Auto enabled / manual| Queue[Enqueue Main Document Build]
  Queue --> Check{Tools and Trust OK?}
  Check -->|No| Setup[Explain / configure]
  Check -->|Yes| Build[Prepare snapshot and build]
  Build -->|Cancel| Cancel[Keep last PDF]
  Build -->|Fails| Fail[Problems + logs + last PDF]
  Fail --> Jump[Go to diagnostic]
  Jump --> Edit
  Build -->|Success| Load[Validate candidate PDF]
  Load -->|Error| Fail
  Load -->|Valid| Preview[Update PDF and SyncTeX]
  Preview -->|Alt+Click / sync| Edit
```

Build toolbar: Main Document selector, engine in Project settings, Build button, Auto toggle (enabled by default with Trust), Cancel visible when busy. Build resolves the Main Document: the active file's `% !TEX root` takes precedence and visibly makes it the active one (selector and PDF); without a comment, the configured Main Document (owner decision, M4-01), not the active file. Build is Ctrl/Cmd+Enter from anywhere in the Workspace (bound before CodeMirror, so it never inserts a line); the status bar shows `Build: <state>` with `aria-live` and the engine. If saving fails or conflicts, nothing is requested and a notice names the files. Owner decision (M4-01): an automatic Build also saves every dirty tab first (TRD §5), so with Trust and Auto build on, saving one file saves the others before the single automatic request. Each Main Document keeps its Last Good Artifact and viewer state. Manual saves changes first; if saving fails it does not run. Auto after save with debounce; during a Build it shows a new pending request. The log opens on action or on failure, and keeps its height and filters. Problems shows counters, type, location, and message; if the location does not exist, do not simulate a link. Implemented in M4-04: a failed manual Build (or the first failure of a streak of automatic ones, which run after every save) opens the bottom panel on Problems when its log has errors (or it failed before latexmk ran, or a named tool failed: the problem says which), and on the Build log otherwise (a timeout, no PDF); clicking `Build: <state>` in the status bar opens the log. Problems lists TexLab's and the Build's diagnostics in one list: each row says its source (TexLab / Build), a source filter sits next to the severity filters, the counters and the text filter cover both, and an identical problem reported by both (same severity, line, column and text) is shown once; the source filter applies first, so hiding one source still shows the other’s report, and each source’s counter includes it. The text filter matches what a row shows. Rows without a location are grouped under "No location" and do nothing when activated; located ones jump to the line (Enter or click), following edits made since the Build; an `≈` marks an approximate line. A Build's row turns "Potentially outdated" once its file no longer matches what was compiled. A new Build replaces only the Build's rows; a canceled one changes nothing. The Build log tab streams latexmk's output while it runs: a virtualized, selectable list (only the rows in view are rendered), a filter per stream (Output / Error output), Follow output (scrolling up turns it off), Copy, and a notice when the 20 MiB cap was reached; after a reload of the window it shows the last Build’s log again (the Build diagnostics come back with the next Build); its header names the process (`latexmk · engine · state · elapsed s`), never a percentage. The list itself is not a live region; the status bar announces the Build state once per change. On failure, the previous PDF is visible with the banner "Result of the last successful build" and a timestamp (`artifact_status` → `lastGood.builtAt`); if there is no previous one, an empty state with Go to Problems. Implemented in M5-02: the PDF pane shows one banner at a time under its toolbar, with toolbar badges. Failed: the most recent finished, non-canceled Build of the active Main Document failed (tracked in the frontend from `workspace://build-state`, per Main Document, for the session only: `BuildStatus.last` also reports canceled Builds, and a canceled Build neither raises nor clears the banner; a candidate the viewer rejected counts as failed) and a Last Good Artifact is shown: "Result of the last successful build, {time}." with "View problems", which opens the bottom panel where that Build's failure is explained (Problems when its log has errors, it failed before latexmk ran or a named tool failed, the Build log otherwise; the M4-04 rule), and a "Build failed" badge; without a Last Good Artifact the pane says "No PDF yet. The build finished with errors." with "Go to Problems". Stale: the shown Artifact's `stale` (the disk differs from its manifest; unsaved buffers never count; refreshed on `workspace://fs-changed`): an "Out of date" badge and "This PDF doesn't include your recent changes." with a Build action (disabled when Build is unavailable or running). Failed outranks Stale; the "Out of date" badge stays. The M5-01 notices (an un-acked candidate too large or unreadable, a Last Good Artifact that couldn't be opened or read) use the same banner and outrank both. A successful Build clears the failed state; a restart starts without it (a persisted "last failed Build" is out of scope). The always-on "Last successful build: {time}" line of M5-01 is gone. Exporting into the Project Folder (owner decision D4) adds a file, so the PDF then reads "Out of date" until the next Build. Show process and duration, not a fake percentage. On a successful Build, preserve zoom/page within limits (M5-02: page, offset and zoom or fit mode are kept, the page clamped to the last one when the PDF got shorter; each Main Document keeps its own, also across restarts). Implemented in M5-01: the PDF pane renders the active Main Document's Last Good Artifact (virtualized, cancellable rendering; a new candidate replaces it only once the viewer opened it and the backend promoted it, so a failed or rejected one leaves the pages as they were); FR-07 completes in M5-02 (toolbar, zoom and fit, search, links, export, position kept across updates, stale and failed banners). Sync forward from the cursor via a toolbar/menu action; inverse via Alt+Click or an accessible action for the selected point in the PDF. If the source changed, offer Rebuild; with no match, state it explicitly. Implemented in M5-04 (TRD §6): forward ("Show in PDF" in the PDF toolbar, the editor's and the PDF's context menus, Ctrl/Cmd+Shift+Enter anywhere in the Workspace) sends the cursor's file and line; the PDF pane is shown if it was hidden (in compact mode it takes the editor's place); the best box is scrolled to the centre and highlighted, several show "1 of N" with previous/next (F4 / Shift+F4), a box outside the page's visible area says "The location is outside the visible page area." and nothing scrolls; the focus stays where it was. Inverse (Alt/Option+Click on a page, or "Go to source from selected point" in the toolbar and the PDF's context menu, using the start of the text selection; without one, "Select text in the PDF first.") opens the file at the line in the editor with the focus there; several locations open a chooser (Escape returns the focus where it was). Guards: a file with unsaved edits (or known to differ from what was compiled), or one the backend reports changed on disk (`STALE_VERSION`), gets "This location belongs to a different revision of the file." with Save and build (save all, then a manual Build) and no jump; an empty answer says "No matching location in the PDF." / "…in the source." and moves nothing; a PDF without SyncTeX data disables both actions with a visible explanation. Only these actions sync: moving the cursor, scrolling or clicking the PDF never does, and a sync's own scroll or jump never starts another. Escape, the next sync action, a new PDF and another Main Document clear the highlight.

## 5. Bibliography and builders (FR-11/13/15) — v1.1

**Bibliography:** side icon → indexed list and search → select an entry → Open source or Insert citation → select the command and confirm the destination at the editor cursor. Add entry → choose a `.bib` from the Bibliography Set or create and link one (warn about the required preamble line; it is not inserted automatically) → type + basic fields + key → validate duplicates and show the code → insert into the `.bib` buffer → save. If there is no active `.tex` editor, ask to choose a destination. Do not modify the preamble or add packages by surprise.

**Equation (insertion only):** cursor in `.tex` → Insert > Equation → MathLive dialog with symbols and code preview → choose inline/display/equation → confirm → validate anchor → insert as a single transaction → return to the editor. Escape/Cancel applies no changes; if the buffer changed, choose a new location or cancel.

**Table:** cursor → Insert > Table → choose dimensions (default 3×3) → edit cells, header, alignment, style, optional caption/label → LaTeX preview and package requirements → Insert → same anchor validation. If dimensions are reduced while there is data, confirm the loss in a dialog. Do not attempt to import an arbitrary selection. Ctrl/Cmd+Z reverts the entire insertion.

## 6. Local Git (FR-14) — v1.1

Source Control icon → if Git is missing, setup; with no repo, Initialize CTA (confirmation and optional, reviewable `.gitignore` file); parent repo detected: operate scoped to the Project Folder, indicate the scope, and block commit if there are staged changes outside it; valid repo, branch, and staged/unstaged/untracked/conflict groups. Select a file → diff of disk vs index/HEAD depending on the group. If dirty, indicator "Unsaved changes not included" and Save. Explicit per-file stage/unstage. Commit → review staged, validate message and identity → confirm → refresh status/history. Conflicts/detached/merge in progress: show state, restrict commit per the TRD; manual resolution is outside the MVP. No pull/push buttons.

## 7. Closing, switching Projects, and recovery (FR-12)

```mermaid
flowchart TD
  Close[Close / switch Project] --> Dirty{Dirty buffers?}
  Dirty -->|Yes| Ask[Save / discard / cancel]
  Ask -->|Save| Save[Save all]
  Save -->|Fails| Work[Stay in Workspace]
  Ask -->|Cancel| Work
  Ask -->|Discard confirmed| Active{Active Build?}
  Save -->|OK| Active
  Dirty -->|No| Active
  Active -->|Yes| Stop[Cancel Build and close / keep editing]
  Stop -->|Keep editing| Work
  Stop -->|Cancel Build| Persist[Persist session + stop LSP]
  Active -->|No| Persist
  Persist -->|OK| Exit[Close / welcome]
  Persist -->|Error| Work
```

Implemented in M2-06: closing the window, quitting or "Close project" runs this flow; the active-Build step was added in M4-03 (asked while a Build is preparing, running or validating: "Cancel build and close" cancels it and the backend stops its whole process tree before the Project closes or the app exits; "Keep editing" stays with the Build running); Save all failing or hitting a conflict keeps the Workspace open. Welcome offers "Restore" / "Later" when a recent Project has Recovery Drafts, and marks it "Unsaved changes". Opening a Project restores its tabs (cursor, selection, scroll), active file and panel visibility; a file whose recovered changes still need a decision is not reopened over them. Returning from Settings keeps the open buffers.

On restart after a crash: list Recovery Drafts, compare base hash with disk. Match → restore as a dirty buffer; differs → show diff and choose to recover the copy, reload from disk, or postpone; deleted file → restore as a buffer at a new path with a choice. Discarding requires confirmation. Postponing does not delete the Recovery Draft. If the Project Folder was moved or does not exist, offer "Locate": it keeps the same Project (session, Recovery Drafts, Artifacts, settings) and resets Trust. Opening it via "Open folder" creates a new Project; the previous one remains as a "not found" recent.

## 8. UI state matrix

| Area | Essential states | Error response |
|---|---|---|
| Project | loading / open / missing / read-only / conflict | Return to welcome, relocate, resolve |
| Buffer | clean / dirty / saving / conflict / missing / read-only (non-UTF-8) | Preserve text, retry or save a copy |
| LSP | starting / ready / degraded / failed / disabled | Keep editing, retry or enable Trust |
| Build | idle / preparing / running / queued / canceling / failed / succeeded | Logs and contextual action, last PDF |
| PDF | empty / loading / ready / stale / invalid | Retry, rebuild, keep previous |
| Git | unavailable / no repo / ready / busy / restricted / error | Configure, refresh, review restrictions |
| Builder | editing / invalid / anchor changed / inserting | Fix, relocate, or cancel without loss |
