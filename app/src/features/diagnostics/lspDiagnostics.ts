// `textDocument/publishDiagnostics` → the Problems store and lint marks (M3-05).
//
// lsp-client's own serverDiagnostics() only marks the file shown in the view
// and drops the rest; the Problems panel needs every file. So diagnostics are
// kept per path with the text the server had when it published them (the
// basis), and rendered as lint marks into each buffer's EditorState: the lint
// field lives in the state, so marks survive tab switches (the pane swaps
// states) and follow edits; publishes for hidden buffers update their state.
//
// Staleness (TRD §4): TexLab publishes without a version, so diagnostics refer
// to the last text synced to the server. When the buffer's text differs from
// that basis (an edit not yet synced, or after it), they are potentially stale
// until the server publishes again. A publish tagged with a version older than
// the one last sent is never taken as current.
import { type Diagnostic as CmDiagnostic, lintGutter, setDiagnostics } from "@codemirror/lint";
import type { LSPClient, LSPClientExtension } from "@codemirror/lsp-client";
import type { ChangeSet, Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { getBuffer, onBufferEvent } from "@/features/editor/registry";
import { toPath } from "@/features/lsp/uri";
import { changesBetween, type EditorFile } from "@/features/lsp/workspace";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { clampRange, offsetOf, shownView } from "./reveal";
import { type Diagnostic, type Position, type Severity, useDiagnostics } from "./store";

interface Basis {
  /** The text the diagnostics refer to; null when computed from disk (the file isn't open). */
  doc: Text | null;
  /** The version they were published for, when the server said. */
  version: number | null;
}
const bases = new Map<string, Basis>();

interface LspDiagnostic {
  range?: { start?: Position; end?: Position };
  severity?: number;
  code?: string | number;
  message?: unknown;
}
interface PublishParams {
  uri: string;
  version?: number | null;
  diagnostics?: LspDiagnostic[];
}

const toSeverity = (s: number | undefined): Severity =>
  s === 2 ? "warning" : s === 3 ? "info" : s === 4 ? "hint" : "error";

function receive(client: LSPClient, rootUri: string, params: PublishParams) {
  const path = toPath(rootUri, params?.uri);
  // The bridge already drops diagnostics outside the Project Folder (TRD §4); so does the UI.
  if (!path) return;
  const file = client.workspace.getFile(params.uri) as EditorFile | null;
  const buffer = getBuffer(path);
  const version = typeof params.version === "number" ? params.version : null;
  let basis: Basis;
  let stale = false;
  if (file && version !== null && version < file.version) {
    // For an older version than the one last sent: shown (as stale) only when nothing newer is known.
    const prev = bases.get(path);
    if (prev && !(prev.version !== null && prev.version < version)) return;
    basis = { doc: null, version };
    stale = true;
  } else if (file) {
    basis = { doc: file.doc, version };
    stale = !!buffer && buffer.state.doc !== file.doc && !buffer.state.doc.eq(file.doc);
  } else {
    basis = { doc: null, version };
  }
  const doc = basis.doc ?? buffer?.state.doc ?? null;
  const items: Omit<Diagnostic, "id" | "stale">[] = (Array.isArray(params.diagnostics) ? params.diagnostics : []).map(
    (d) => ({
      source: "lsp",
      severity: toSeverity(d?.severity),
      message: typeof d?.message === "string" ? d.message : String(d?.message ?? ""),
      ...(d?.code === undefined || d.code === null ? {} : { code: String(d.code) }),
      location: { path, range: clampRange(doc, d?.range) },
    }),
  );
  bases.set(path, basis);
  useDiagnostics.getState().set(path, items, stale);
  applyMarks(path);
}

/** Changes from the basis to the buffer's current text (null: none, or unknown). */
function drift(path: string, doc: Text): ChangeSet | null {
  const basis = bases.get(path)?.doc;
  return basis && basis !== doc ? changesBetween(basis, doc) : null;
}

/** Offset in the buffer's current text of a diagnostic position (mapped across edits since the basis). */
export function currentOffset(path: string, doc: Text, p: Position): number {
  const basis = bases.get(path)?.doc;
  if (!basis || basis === doc) return offsetOf(doc, p);
  return changesBetween(basis, doc).mapPos(offsetOf(basis, p), 1);
}

/** Renders the stored diagnostics of `path` as lint marks in its buffer (shown or not). */
function applyMarks(path: string) {
  const buffer = getBuffer(path);
  if (!buffer) return;
  const doc = buffer.state.doc;
  const f = useDiagnostics.getState().files[path];
  const basis = bases.get(path)?.doc;
  const changes = drift(path, doc);
  const at = (p: Position, assoc: number) => {
    const o = basis && changes ? offsetOf(basis, p) : offsetOf(doc, p);
    return changes ? changes.mapPos(o, assoc) : o;
  };
  const marks: CmDiagnostic[] = (f?.items ?? []).flatMap((d) => {
    if (!d.location) return [];
    const from = at(d.location.range.start, 1);
    const to = Math.max(from, at(d.location.range.end, -1));
    const mark: CmDiagnostic = { from, to, severity: d.severity, message: d.message };
    if (d.stale) mark.markClass = "cm-lsp-stale";
    return [mark];
  });
  const spec = setDiagnostics(buffer.state, marks);
  const view = shownView(path);
  if (view) view.dispatch(spec);
  else buffer.state = buffer.state.update(spec).state;
}

const theme = EditorView.baseTheme({
  // Potentially stale marks: dashed instead of the wavy underline (not only color, brief §4).
  ".cm-lintRange.cm-lsp-stale": {
    backgroundImage: "none",
    textDecoration: "underline dashed",
    textDecorationColor: "currentColor",
    textUnderlineOffset: "3px",
  },
});

/** The language client extension: a fresh client starts with no diagnostics (the server republishes). */
export function lspDiagnostics(rootUri: string): LSPClientExtension {
  clearDiagnostics();
  return {
    clientCapabilities: { textDocument: { publishDiagnostics: { versionSupport: true } } },
    notificationHandlers: {
      "textDocument/publishDiagnostics": (client, params: PublishParams) => {
        receive(client, rootUri, params);
        return true;
      },
    },
    editorExtension: [lintGutter(), theme],
  };
}

export function clearDiagnostics() {
  bases.clear();
  useDiagnostics.getState().clear();
}

onBufferEvent((path, e) => {
  if (!useDiagnostics.getState().files[path] && !bases.has(path)) return;
  if (e === "edit") {
    const f = useDiagnostics.getState().files[path];
    const doc = getBuffer(path)?.state.doc;
    if (f && !f.stale && doc && doc !== bases.get(path)?.doc) {
      useDiagnostics.getState().setStale(path, true);
      // Not from inside the editor update that reported the edit.
      queueMicrotask(() => applyMarks(path));
    }
  } else if (e === "open") {
    // A new buffer (opened, reloaded or replaced): its state has no marks yet.
    const basis = bases.get(path);
    const doc = getBuffer(path)?.state.doc;
    if (basis?.doc && doc && !basis.doc.eq(doc)) useDiagnostics.getState().setStale(path, true);
    applyMarks(path);
  } else if (e === "close") {
    // The buffer's text is gone: the server republishes from disk.
    const basis = bases.get(path);
    if (basis?.doc) {
      bases.set(path, { doc: null, version: null });
      useDiagnostics.getState().setStale(path, true);
    }
  }
});

// Diagnostics belong to one Project.
useWorkspace.subscribe((s, prev) => {
  if (s.current?.project.id !== prev.current?.project.id) clearDiagnostics();
});
