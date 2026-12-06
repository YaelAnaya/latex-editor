// The outline of the active document (M3-05, FR-10): `documentSymbol` from
// TexLab, refreshed after a pause in typing (unsaved text: the request syncs
// first) and on tab switches; the limited section parser when TexLab's
// result is missing or insufficient. Runs only while the Outline is shown.
import { create } from "zustand";
import { useEditor } from "@/features/editor/editorStore";
import { getBuffer, onBufferEvent } from "@/features/editor/registry";
import { lspConnection } from "@/features/lsp/client";
import { languageOf } from "@/features/lsp/uri";
import { useLsp } from "@/features/workspace/useLspStatus";
import { fallbackOutline } from "./fallback";
import { activeSymbol, normalizeSymbols, type OutlineNode } from "./symbols";

/** Edits update the outline this long after typing stops. */
export const OUTLINE_DELAY = 400;
/** A documentSymbol answer slower than this falls back to the parser. */
export const OUTLINE_TIMEOUT = 4000;

/** Why the limited parser is shown instead of TexLab's symbols. */
export type FallbackReason = "unavailable" | "unsupported" | "insufficient" | "error";

interface OutlineState {
  path: string | null;
  /** False for files TexLab doesn't outline (BibTeX, images…). */
  supported: boolean;
  nodes: OutlineNode[];
  source: "lsp" | "fallback" | null;
  reason: FallbackReason | null;
  loading: boolean;
  /** The symbol the cursor is in. */
  activeId: string | null;
}

const initial: OutlineState = {
  path: null,
  supported: true,
  nodes: [],
  source: null,
  reason: null,
  loading: false,
  activeId: null,
};

export const useOutline = create<OutlineState>(() => initial);

let timer: ReturnType<typeof setTimeout> | undefined;
let seq = 0;
let retries = 0;

function updateActive() {
  const { path, nodes, activeId } = useOutline.getState();
  const b = path ? getBuffer(path) : undefined;
  if (!b) return;
  const head = b.state.selection.main.head;
  const line = b.state.doc.lineAt(head);
  const id = activeSymbol(nodes, { line: line.number - 1, character: head - line.from })?.id ?? null;
  if (id !== activeId) useOutline.setState({ activeId: id });
}

function withTimeout<T>(p: Promise<T>, ms: number): Promise<T> {
  return new Promise((resolve, reject) => {
    const t = setTimeout(() => reject(new Error("timeout")), ms);
    p.then(
      (v) => {
        clearTimeout(t);
        resolve(v);
      },
      (e) => {
        clearTimeout(t);
        reject(e);
      },
    );
  });
}

/** Asks TexLab for the active document's symbols; undefined + reason when it can't answer. */
async function serverSymbols(path: string): Promise<{ nodes: OutlineNode[] | null; reason: FallbackReason | null }> {
  const conn = lspConnection();
  const state = useLsp.getState().status?.state;
  if (!conn || state === "stopped" || state === "failed") return { nodes: null, reason: "unavailable" };
  try {
    // Unsaved edits reach the server before the request (requests read the synced text).
    conn.client.sync();
    await withTimeout(conn.client.initializing, OUTLINE_TIMEOUT);
    if (conn.client.serverCapabilities && !conn.client.serverCapabilities.documentSymbolProvider)
      return { nodes: null, reason: "unsupported" };
    const result = await withTimeout(
      conn.client.request("textDocument/documentSymbol", { textDocument: { uri: conn.workspace.uriOf(path) } }),
      OUTLINE_TIMEOUT,
    );
    return { nodes: normalizeSymbols(result), reason: "insufficient" };
  } catch {
    return { nodes: null, reason: "error" };
  }
}

/** Recomputes the outline of the active tab now. */
export async function refreshOutline(): Promise<void> {
  clearTimeout(timer);
  const mine = ++seq;
  const path = useEditor.getState().active;
  const b = path ? getBuffer(path) : undefined;
  if (!path || !b) {
    useOutline.setState({ ...initial });
    return;
  }
  const same = useOutline.getState().path === path;
  if (languageOf(path) !== "latex") {
    useOutline.setState({ ...initial, path, supported: false });
    return;
  }
  if (!same) useOutline.setState({ ...initial, path, loading: true });
  else useOutline.setState({ loading: true });
  // TexLab is ready but the client is still connecting: wait for it rather than flash the fallback.
  if (!lspConnection() && useLsp.getState().status?.state === "ready" && retries < 10) {
    retries += 1;
    timer = setTimeout(() => void refreshOutline(), 300);
    return;
  }
  retries = 0;
  const doc = b.state.doc;
  const { nodes, reason } = await serverSymbols(path);
  const now = getBuffer(path);
  // Superseded, or the text changed while waiting (that edit schedules another refresh).
  if (mine !== seq || useEditor.getState().active !== path || !now || now.state.doc !== doc) return;
  const local = nodes && nodes.length > 0 ? null : fallbackOutline(doc.toString());
  if (nodes && (nodes.length > 0 || local?.length === 0)) {
    useOutline.setState({ path, supported: true, nodes, source: "lsp", reason: null, loading: false });
  } else {
    useOutline.setState({ path, supported: true, nodes: local ?? [], source: "fallback", reason, loading: false });
  }
  updateActive();
}

export function scheduleOutline(delay = OUTLINE_DELAY) {
  clearTimeout(timer);
  timer = setTimeout(() => void refreshOutline(), delay);
}

let users = 0;
let stopAll: (() => void) | null = null;

/** Keeps the outline following the active tab while at least one caller needs it; returns the release. */
export function startOutline(): () => void {
  users += 1;
  if (users === 1) {
    const offEditor = useEditor.subscribe((s, prev) => {
      if (s.active !== prev.active || s.revision !== prev.revision) void refreshOutline();
    });
    const offBuffers = onBufferEvent((path, e) => {
      if (path !== useEditor.getState().active) return;
      if (e === "edit" || e === "open") {
        updateActive();
        scheduleOutline();
      } else if (e === "selection") updateActive();
    });
    const offLsp = useLsp.subscribe((s, prev) => {
      if (s.status?.state !== prev.status?.state) scheduleOutline(0);
    });
    stopAll = () => {
      offEditor();
      offBuffers();
      offLsp();
      clearTimeout(timer);
      seq += 1;
      retries = 0;
      useOutline.setState({ ...initial });
    };
    void refreshOutline();
  }
  return () => {
    users -= 1;
    if (users === 0) {
      stopAll?.();
      stopAll = null;
    }
  };
}
