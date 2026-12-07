# UX/UI Design Brief

**Version:** 0.1.0 · **Goal:** a professional, minimalist, writing-centered desktop interface; inspired by the density and hierarchy of modern code editors, without copying their identity.

## 1. Principles

- Code and PDF take up most of the space. Show controls relevant to the context, not a metrics dashboard.
- The user can always identify the active file, unsaved changes, the compiled Main Document, and how current the PDF is (Stale).
- Frequent operations by keyboard; destructive actions with specific confirmation; waiting states don't block editing.
- Light-first design with an equivalent dark theme, subtle borders, no decorative shadows, legible typography, and density tuned for desktop. The interface uses translation keys; v1.0 ships in Spanish and English (system language by default, changeable in Settings).

## 2. Main workspace

```text
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ Project ▾        main.tex ▾        [▶ Build]    [Auto ○]      [ƒx] [▦] [⚙]           │
├────┬──────────────────┬─────────────────────────────┬────────────────────────────────┤
│ ▣  │ EXPLORER         │ main.tex ● | refs.bib ×      │ PDF    1 / 8   − 100% +  ↔     │
│ ≡  │ + file       ... │─────────────────────────────│────────────────────────────────│
│ ♧  │ ▾ chapters       │  1  \documentclass{article} │           ┌──────────┐         │
│ ⚑  │   intro.tex      │  2  \begin{document}        │           │  Title   │         │
│    │ main.tex         │  3  \section{Introduction} │           │          │         │
│    │ refs.bib         │  4  ...                     │           │  PDF     │         │
│    │                  │                             │           │          │         │
│    │                  │                             │           └──────────┘         │
│    │                  ├─────────────────────────────┴────────────────────────────────┤
│    │                  │ Problems (2) | Build log | References            −    ×      │
│    │                  │ Error · chapters/intro.tex:12 · Undefined control sequence    │
├────┴──────────────────┴──────────────────────────────────────────────────────────────┤
│ Git: main   | TexLab ready   | pdfLaTeX   | Ln 12, Col 4   | UTF-8   | Build: stale   │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

Schematic wireframe; not a high-fidelity visual design. Top toolbar 48 px; activity rail 44 px; sidebar default 248 px (180–420); status bar 24 px; bottom panel default 180 px (96–420); editor/PDF split 50/50 with a 320 px minimum per pane. Accessible, persisted resizers; button to hide/show the sidebar, PDF, and bottom panel. Target minimum window 900×600; at reduced width, collapse the sidebar and offer an editor/PDF toggle without losing state. No mobile interface. Implemented in M1-02: compact mode below 1000 px window width (rail 44 + sidebar 248 + 2 × 320 px no longer fit); resizer sizes persist per combination of visible panels. Single choices (theme, language, Main Document) use a menu button with radio items (`shared/ui/choice.tsx`), not a select: WebKit reports a CSP `style-src-attr` violation whenever a native `<select>` is created, and Radix Select always creates a hidden one (M0-04 finding 9, confirmed in the Tauri window in M2-01); runtime-injected styles reuse Tauri's per-load nonce through an empty `<style id="csp-nonce-carrier">`.

### Views and components

| View/component | Content and behavior |
|---|---|
| Welcome | Recents with name/path/date, Create, Open, discreet toolchain status. Empty: template and open existing. |
| Toolbar | Project/close, Main Document selector, build button, auto, cancel while running, insert menu, settings. Engine and version visible in the status bar. |
| Activity rail | Explorer, Outline, Bibliography and Source Control (the last two in v1.1); Lucide icons with labels/tooltip. Selection by icon and title. |
| Explorer | Tree with 16 px indentation, lazy expand, file icons, context menu, dirty badges, and clear operations. |
| Editor | Horizontally scrollable tabs, dirty dot, close, gutter with diagnostics; CM6; context menu for definition/references and sync. |
| PDF | Compact toolbar, page, search, zoom, fit, export, sync; persistent stale state. White pages even in dark theme. Implemented in M5-02 (sync buttons in M5-04): a toolbar with a roving tabindex (one Tab stop, arrows move between controls; in the page field the arrows move the caret until it reaches an edge), page field `n / N` (Enter jumps, clamped), previous/next, zoom −/+ with the value (25–400 % in fixed steps), fit width, fit page, search, export, and "Build failed" / "Out of date" badges; Ctrl/Cmd+=/−/0 and Ctrl/Cmd+F only while the focus is in the pane; banners under the toolbar (§6). |
| Bottom panel | Problems, Build log, References; counters, filters, navigation, selectable text, optional follow tail. |
| Outline | Tree of sections/symbols, active selection and version-based updates; empty state with explanation. |
| Bibliography | Search, key/title/author/year list, open source and insert citation, Add entry dialog. |
| Source control | Branch, staged/unstaged/untracked, read-only diff, stage/unstage, commit and latest revisions. |
| Settings | General (language, updates), Editor, Toolchain, Build (restricted shell-escape per Project, with confirmation), Appearance, Project Trust; settings with visible global/project scopes. |

## 3. Proposed design system

Tailwind 4 + shadcn/ui; semantic CSS tokens, no hardcoded colors in features. Lucide icons 16/18 px. Typography: system UI (13 px base, 12 px secondary, 14 px section heading, 20–24 px welcome), editor monospace with system fallback (14 px, line-height 1.6), font size adjustable 10–24 px. Spacing 4/8/12/16/24/32; radius 4–6 px on controls, 8 px on dialogs; 1 px border. Distinguishable hover/active/focus; 100–150 ms motion for UI only, respect reduced motion.

| Token | Initial light | Initial dark |
|---|---|---|
| background | #FFFFFF | #18181B |
| surface | #FAFAFA | #202024 |
| muted | #F4F4F5 | #27272A |
| border | #E4E4E7 | #3F3F46 |
| foreground | #18181B | #FAFAFA |
| muted foreground | #52525B | #A1A1AA |
| primary | #2563EB | #93C5FD |
| primary foreground | #FFFFFF | #172554 |
| error | #B91C1C | #FCA5A5 |
| warning | #92400E | #FCD34D |
| success | #166534 | #86EFAC |

Starting values subject to contrast measured per combination, not WCAG certification. Code with specific tokens (`command`, `comment`, `math`, `string`, `delimiter`, `citation`); distinguish diagnostics by underline/icon in addition to color. No shadows unless an overlay requires accessible separation. 2 px visible focus ring, toolbar controls at least 28×28, 32 px hit areas when possible, menus with text.

## 4. Visual builders (v1.1)

### Equation Builder

Dialog approx. 720×520, adapting to the window. Header: Insert equation + file context. Categorized palette (Greek, relations, operators, fractions, roots, matrices), central MathLive with optional virtual keyboard; Inline / Display / Numbered selector; copyable generated code section and package warnings. Footer Cancel / Insert. Insert-only: there is no edit mode for existing formulas. Tab key moves through controls without trapping the user in the mathfield; Escape closes submenus and then the dialog; restore focus. If the builder has pending changes, confirm closing if they would be lost.

### Table Builder

Dialog 840×560, adapting, dimensions toolbar, header, column alignment and style (plain / grid / booktabs). Editable grid with Tab and arrow-key navigation, add/remove rows/columns; cells show text/raw mode. Inspector for caption, label, optional `table` wrapper, package requirements. Generated code preview in a separate panel; do not simulate exact typographic equivalence with the PDF. Deleting rows with data requires confirmation. Insert disabled with inline validations; cancel without editing the file.

## 5. Shortcuts and accessibility

| Action | Proposal |
|---|---|
| Open project | Ctrl/Cmd+O |
| Save / Save all | Ctrl/Cmd+S / Ctrl/Cmd+Shift+S |
| Build | Ctrl/Cmd+Enter |
| Autocomplete | Ctrl/Cmd+Space (menu alternative if the OS intercepts it) |
| Definition / References | F12 / Shift+F12 |
| Find / replace | Ctrl/Cmd+F / Ctrl/Cmd+H or validated macOS alternative |
| Forward SyncTeX | "Show in PDF": PDF toolbar, editor and PDF context menus, and Ctrl/Cmd+Shift+Enter from anywhere in the Workspace (M5-04; no collision: Build's Ctrl/Cmd+Enter ignores Shift and CodeMirror binds no Shift-Mod-Enter). Previous/next location of a result: F4 / Shift+F4 (fn+F4 / fn+Shift+F4 on Mac laptops; shown in the buttons' tooltips) and the "1 of N" buttons, which with the menus are the always-available path (F3 and F8 are CodeMirror's; Mod-Alt-Arrow and Mod-[ / Mod-] are taken) |
| Inverse SyncTeX | Alt/Option+Click on a page (no selection starts, no link is followed) + "Go to source from selected point" in the PDF toolbar and the PDF context menu: the start of the text selection in the PDF (owner decision D7) (M5-04) |
| Undo / redo | Ctrl/Cmd+Z / Ctrl/Cmd+Shift+Z |
| Location navigation | Ctrl/Cmd+[ / ] everywhere, plus Alt+Left/Right on Windows/Linux (macOS keeps Alt+arrows for word movement) |

Shortcuts are not OS-global; a single keymap per context, with no conflicts with MathLive/CM6 or native shortcuts. All have an equivalent menu item. Focus trap in dialogs, aria-live for build status without announcing every line, tree/tablist/grid semantics, labels on icon buttons, escape and focus restoration. The viewer will have a text layer and accessible page navigation; validate limitations of unstructured PDFs. Testing with VoiceOver/NVDA and keyboard. Do not depend on drag alone (resizers with arrows and controls). Support UI and font zoom; verify 900×600.

## 6. Error states and microcopy

| Case | Text / action |
|---|---|
| TeX missing | "We couldn't find latexmk. You can keep editing; set up TeX to build." Set up tools |
| LSP down | "LaTeX assistance isn't available. Editing still works." Retry |
| Build fails | "The build finished with errors. The last valid PDF is kept." View problems |
| PDF stale | Badge "Out of date" (GLOSSARY) and "This PDF doesn't include your recent changes." Build (M5-02; only disk changes count, never unsaved edits) |
| PDF of a failed build | "Result of the last successful build, {time}." View problems, and a "Build failed" badge; with no previous PDF "No PDF yet. The build finished with errors." Go to Problems (M5-02; failed outranks stale, one banner at a time) |
| External link in the PDF | "Open this link?" with the full URL; Cancel / Open (M5-02; only web and email links) |
| Sync stale | "This location belongs to a different revision of the file." Save and build (M5-04: unsaved edits, or a file changed on disk since the build; no jump) |
| Sync on a file not in the PDF | "This file isn't part of the PDF." (no action; M5-04) |
| Sync on a deleted file | "This file was deleted since the build." (no action; M5-04) |
| Sync without a match | "No matching location in the PDF." / "No matching location in the source." Nothing scrolls or jumps; also when SyncTeX's answer fails the round trip (M5-04) |
| Sync outside the page | "The location is outside the visible page area." (a box outside the CropBox; no scroll, M5-04) |
| Go to source without a selection | "Select text in the PDF first." (M5-04) |
| PDF without SyncTeX | "This PDF has no SyncTeX data, so source and PDF can't be linked." shown under the toolbar; both sync actions disabled and described by it (M5-04) |
| Sync results (screen readers) | "Page 2, match 1 of 3" / "Page 2"; "chapters/intro.tex, line 12" in a polite live region; several source locations: "Choose a source location" (M5-04) |
| External conflict | "The file changed outside the editor." Compare / Reload / Keep copy |
| Draft | "We found unsaved changes from your previous session." Review / Later |
| No Git | "Git isn't available." Set up; don't show remote actions |
| Non-UTF-8 file | "This file isn't UTF-8 and was opened read-only." Convert to UTF-8 |
| `.latexmkrc` detected | "This project has a .latexmkrc that isn't run for security reasons." More info |
| Restricted shell-escape | Persistent indicator in the status bar: "Restricted shell-escape" |

## 7. Design deliverables and validation

Before implementing complex screens, prepare wireframes for Welcome, Workspace, Build error, Recovery, Git, Equation, and Table; components and state variants; optional navigable prototype. No Figma files are included in this specification. Criteria: traceable APP_FLOW flows, defined error states, verified contrasts, and usable keyboard navigation and recovery. Validate with 5–8 users per the PRD; iterate before packaging.
