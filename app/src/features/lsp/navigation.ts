// Code navigation (M3-04, FR-05): go to definition, revealing a Project
// location in a tab, and the location history — its own back/forward stack,
// not routes (APP_FLOW §1). Destinations outside the Project Folder are never
// opened: they are reported with an informational, non-clickable path (TRD §4).
import { LSPPlugin } from "@codemirror/lsp-client";
import type { Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { create } from "zustand";
import { useEditor } from "@/features/editor/editorStore";
import { getBuffer } from "@/features/editor/registry";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { systemLocale } from "@/shared/i18n/i18n";
import { en, es, type MessageKey } from "@/shared/i18n/messages";
import { useSettings } from "@/shared/settings/settingsStore";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { EditorWorkspace } from "./workspace";

export interface LspPosition {
  line: number;
  character: number;
}
export interface LspRange {
  start: LspPosition;
  end: LspPosition;
}
export interface LspLocation {
  uri: string;
  range: LspRange;
}

const isPosition = (p: unknown): p is LspPosition =>
  !!p &&
  typeof p === "object" &&
  Number.isInteger((p as LspPosition).line) &&
  Number.isInteger((p as LspPosition).character) &&
  (p as LspPosition).line >= 0 &&
  (p as LspPosition).character >= 0;
const isRange = (r: unknown): r is LspRange =>
  !!r && typeof r === "object" && isPosition((r as LspRange).start) && isPosition((r as LspRange).end);

/** `Location | Location[] | LocationLink[] | null` as plain locations; malformed entries are dropped. */
export function normalizeLocations(result: unknown): LspLocation[] {
  if (!result) return [];
  const out: LspLocation[] = [];
  for (const l of Array.isArray(result) ? result : [result]) {
    if (!l || typeof l !== "object") continue;
    const o = l as Record<string, unknown>;
    if (typeof o.uri === "string" && isRange(o.range)) out.push({ uri: o.uri, range: o.range });
    else if (typeof o.targetUri === "string") {
      const range = isRange(o.targetSelectionRange) ? o.targetSelectionRange : o.targetRange;
      if (isRange(range)) out.push({ uri: o.targetUri, range });
    }
  }
  return out;
}

/** A URI as a readable path for messages (never a link): decoded file path, or the URI itself. */
export function displayUri(uri: string): string {
  try {
    const u = new URL(uri);
    if (u.protocol !== "file:") return uri;
    const path = decodeURIComponent(u.pathname);
    return /^\/[A-Za-z]:\//.test(path) ? path.slice(1) : path;
  } catch {
    return uri;
  }
}

/** Translation outside React (CodeMirror commands, screen reader announcements). */
export function tNow(key: MessageKey): string {
  const pref = useSettings.getState().language;
  return ((pref === "system" ? systemLocale() : pref) === "es" ? es : en)[key];
}

export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || "");

/** The editor pane's view (one view whose state is swapped per tab). */
export function paneView(): EditorView | null {
  const el = document.querySelector<HTMLElement>(".cm-editor");
  return el ? EditorView.findFromDOM(el) : null;
}

// ---- Notices: neutral feedback for navigation that can't happen ----

export type NavNoticeKey =
  | "nav.noDefinition"
  | "nav.external"
  | "nav.externalReference"
  | "nav.unavailable"
  | "nav.failed"
  | "nav.missingLocation"
  | "nav.unsupported";
export interface NavNotice {
  key: NavNoticeKey;
  /** Informational path (external destinations); shown as text, never opened. */
  path?: string;
}
export const useNavNotice = create<{ notice: NavNotice | null }>(() => ({ notice: null }));
export const notify = (notice: NavNotice | null) => useNavNotice.setState({ notice });

// ---- Revealing a location ----

/** Offset of an LSP position in `doc`, clamped to the document (it may have changed since). */
export function offsetOf(doc: Text, p: LspPosition): number {
  const line = doc.line(Math.min(Math.max(p.line, 0), doc.lines - 1) + 1);
  return line.from + Math.min(Math.max(p.character, 0), line.length);
}

/** Resolves with the pane's view once it shows `path`'s buffer (null after ~1 s). */
function whenShown(path: string): Promise<EditorView | null> {
  return new Promise((resolve) => {
    let frames = 0;
    const tick = () => {
      const v = paneView();
      const b = getBuffer(path);
      if (v && b && v.state === b.state) resolve(v);
      else if (++frames > 60 || useEditor.getState().active !== path) resolve(null);
      else requestAnimationFrame(tick);
    };
    tick();
  });
}

/**
 * Opens `path` in a tab with the cursor at `at` (an offset, an LSP position, or
 * a function of the buffer's document), scrolled into view.
 */
export async function reveal(path: string, at: number | LspPosition | ((doc: Text) => number)): Promise<boolean> {
  if (!(await useEditor.getState().open(path))) return false;
  const b = getBuffer(path);
  if (!b) return false;
  // At compact width the editor may be swapped out for the PDF: show it.
  useWorkspaceUi.setState({ compactPane: "editor" });
  const doc = b.state.doc;
  const clamp = (n: number) => Math.min(Math.max(n, 0), doc.length);
  const pos = typeof at === "function" ? clamp(at(doc)) : typeof at === "number" ? clamp(at) : offsetOf(doc, at);
  const v = paneView();
  if (v && v.state === b.state) {
    v.dispatch({ selection: { anchor: pos }, scrollIntoView: true, userEvent: "select.definition" });
    v.focus();
    return true;
  }
  // The pane swaps to this buffer on its next render: place the cursor now, scroll once it shows
  // (a frame later, after the pane restores the tab's own scroll offset).
  b.state = b.state.update({ selection: { anchor: pos }, userEvent: "select.definition" }).state;
  void whenShown(path).then((view) =>
    requestAnimationFrame(() => {
      if (!view || view.state.doc !== doc) return;
      view.dispatch({ effects: EditorView.scrollIntoView(view.state.selection.main.head, { y: "center" }) });
      view.focus();
    }),
  );
  return true;
}

// ---- Location history ----

export interface NavLocation {
  path: string;
  pos: number;
}
interface NavHistory {
  back: NavLocation[];
  forward: NavLocation[];
}
/** Back/forward stacks of locations; bounded, cleared when the Project changes. */
export const useNavHistory = create<NavHistory>(() => ({ back: [], forward: [] }));
const LIMIT = 50;

export function clearHistory() {
  useNavHistory.setState({ back: [], forward: [] });
}

/** Where the cursor is in the active tab. */
export function currentLocation(): NavLocation | null {
  const path = useEditor.getState().active;
  const b = path ? getBuffer(path) : undefined;
  if (!path || !b) return null;
  const v = paneView();
  const state = v && v.state.doc === b.state.doc ? v.state : b.state;
  return { path, pos: state.selection.main.head };
}

const sameLine = (a: NavLocation, b: NavLocation) => {
  if (a.path !== b.path) return false;
  const doc = getBuffer(a.path)?.state.doc;
  if (!doc) return a.pos === b.pos;
  return doc.lineAt(Math.min(a.pos, doc.length)).number === doc.lineAt(Math.min(b.pos, doc.length)).number;
};

const push = (stack: NavLocation[], loc: NavLocation) => [...stack, loc].slice(-LIMIT);

/** Navigation runs one at a time, so repeated keys can't interleave. */
let queue: Promise<unknown> = Promise.resolve();
function serial<T>(f: () => Promise<T>): Promise<T> {
  const next = queue.then(f, f);
  queue = next.catch(() => {});
  return next;
}

/** Jumps to a Project location, recording where the cursor was for Back. */
export function navigateTo(path: string, at: number | LspPosition): Promise<boolean> {
  return serial(async () => {
    const from = currentLocation();
    if (!(await reveal(path, at))) {
      notify({ key: "nav.unavailable", path });
      return false;
    }
    notify(null);
    const to = currentLocation();
    if (from && !(to && sameLine(from, to))) {
      useNavHistory.setState((s) => ({ back: push(s.back, from), forward: [] }));
    }
    return true;
  });
}

function step(dir: "back" | "forward"): Promise<boolean> {
  return serial(async () => {
    const s = useNavHistory.getState();
    const target = s[dir].at(-1);
    if (!target) return false;
    const from = currentLocation();
    useNavHistory.setState({ [dir]: s[dir].slice(0, -1) });
    if (!(await reveal(target.path, target.pos))) {
      notify({ key: "nav.missingLocation", path: target.path });
      return false;
    }
    notify(null);
    const other = dir === "back" ? "forward" : "back";
    if (from) useNavHistory.setState((h) => ({ [other]: push(h[other], from) }));
    return true;
  });
}

export const goBack = () => step("back");
export const goForward = () => step("forward");

// A different (or no) Project starts with an empty history.
useWorkspace.subscribe((s, prev) => {
  if (s.current?.project.id !== prev.current?.project.id) {
    clearHistory();
    notify(null);
  }
});

// ---- Go to definition ----

/** The connected plugin for the view and whether the server negotiated `capability`. */
export function lspFor(
  view: EditorView | null,
  capability: "definitionProvider" | "referencesProvider" | "hoverProvider",
) {
  const plugin = view ? LSPPlugin.get(view) : null;
  const ws = plugin?.client.workspace;
  if (!plugin || !(ws instanceof EditorWorkspace)) return null;
  return { plugin, workspace: ws, enabled: !!plugin.client.serverCapabilities?.[capability] };
}

/** F12 / context menu: jumps to the first definition inside the Project. */
export function goToDefinition(view: EditorView): boolean {
  const lsp = lspFor(view, "definitionProvider");
  if (!lsp) return false;
  if (!lsp.enabled) {
    notify({ key: "nav.unsupported" });
    return true;
  }
  const { plugin, workspace } = lsp;
  const head = view.state.selection.main.head;
  plugin.client.sync();
  const doc = view.state.doc;
  plugin.client
    .request<unknown, unknown>("textDocument/definition", {
      textDocument: { uri: plugin.uri },
      position: plugin.toPosition(head),
    })
    .then(
      (result) => {
        // The document changed (or another tab is shown) while waiting: the answer is stale.
        if (view.state.doc !== doc) return;
        const locations = normalizeLocations(result);
        const inside = locations.find((l) => workspace.pathOf(l.uri) !== null);
        if (inside) {
          void navigateTo(workspace.pathOf(inside.uri) as string, inside.range.start);
          return;
        }
        const outside = locations[0];
        notify(outside ? { key: "nav.external", path: displayUri(outside.uri) } : { key: "nav.noDefinition" });
      },
      () => notify({ key: "nav.failed" }),
    );
  return true;
}

// ---- Keyboard: history works wherever the focus is in the Workspace ----

/** Back/forward shortcut of a key event: Mod+[ / Mod+] everywhere, Alt+←/→ on Windows and Linux. */
export function historyKey(e: KeyboardEvent): "back" | "forward" | null {
  if (e.shiftKey) return null;
  const mod = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  if (mod && !e.altKey) {
    if (e.key === "[") return "back";
    if (e.key === "]") return "forward";
  }
  if (!isMac && e.altKey && !e.ctrlKey && !e.metaKey) {
    if (e.key === "ArrowLeft") return "back";
    if (e.key === "ArrowRight") return "forward";
  }
  return null;
}

/** Shortcut labels for menus. */
export const shortcuts = {
  definition: "F12",
  references: "Shift+F12",
  hover: isMac ? "⌘K ⌘I" : "Ctrl+K Ctrl+I",
  back: isMac ? "⌘[" : "Ctrl+[",
  forward: isMac ? "⌘]" : "Ctrl+]",
};

function onHistoryKey(e: KeyboardEvent) {
  const dir = historyKey(e);
  if (!dir || !useWorkspace.getState().current) return;
  // Dialogs and menus keep their own keys.
  const target = e.target instanceof Element ? e.target : null;
  if (target?.closest('[role="dialog"], [role="alertdialog"], [role="menu"]')) return;
  // Captured before CodeMirror, whose Mod-[ / Mod-] would indent (Tab / Shift+Tab still do).
  e.preventDefault();
  e.stopPropagation();
  void (dir === "back" ? goBack() : goForward());
}

const LISTENER = Symbol.for("latex-editor.navigation.keys");
if (typeof window !== "undefined") {
  const g = window as unknown as Record<symbol, (e: KeyboardEvent) => void>;
  if (g[LISTENER]) window.removeEventListener("keydown", g[LISTENER], true);
  g[LISTENER] = onHistoryKey;
  window.addEventListener("keydown", onHistoryKey, true);
}
