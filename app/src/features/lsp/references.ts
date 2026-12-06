// Find references (M3-04, FR-05). lsp-client's own panel can't show files that
// aren't open (M0-02 finding 6), so results go to the bottom panel's
// References tab: each with its line text (read from the buffer, or from disk
// for files that aren't open). Locations outside the Project Folder are listed
// as informational paths and are never opened.
import type { Text } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { create } from "zustand";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { displayUri, type LspLocation, lspFor, normalizeLocations, notify } from "./navigation";

export interface Reference {
  uri: string;
  /** Project-relative path; null when the location is outside the Project (not navigable). */
  path: string | null;
  /** Readable path for external locations. */
  display: string;
  line: number;
  character: number;
  /** Highlighted part of `text` (end clamped to the line). */
  from: number;
  to: number;
  /** The line's text, or null when the file couldn't be read. */
  text: string | null;
}

export type ReferencesStatus = "idle" | "loading" | "done" | "error" | "unsupported";

interface ReferencesState {
  status: ReferencesStatus;
  /** The symbol the results are for (the text of a reference), when known. */
  symbol: string | null;
  items: Reference[];
  /** Bumped per search, so a late answer to an older one is dropped. */
  seq: number;
  /** A search was started: the panel moves the focus to its results (if any) once. */
  focusPending: boolean;
}

export const useReferences = create<ReferencesState>(() => ({
  status: "idle",
  symbol: null,
  items: [],
  seq: 0,
  focusPending: false,
}));

export function clearReferences() {
  useReferences.setState((s) => ({ status: "idle", symbol: null, items: [], seq: s.seq + 1, focusPending: false }));
}

// Results belong to one Project.
useWorkspace.subscribe((s, prev) => {
  if (s.current?.project.id !== prev.current?.project.id) clearReferences();
});

function showPanel() {
  useWorkspaceUi.setState({ bottomVisible: true, bottomTab: "refs" });
}

/** Sorted by file (Project files first, then external ones), then position. */
export function sortReferences(items: Reference[]): Reference[] {
  return [...items].sort(
    (a, b) =>
      Number(a.path === null) - Number(b.path === null) ||
      (a.path ?? a.display).localeCompare(b.path ?? b.display) ||
      a.line - b.line ||
      a.character - b.character,
  );
}

/** Shift+F12 / context menu: lists every reference to the symbol at the cursor. */
export function findReferences(view: EditorView): boolean {
  const lsp = lspFor(view, "referencesProvider");
  if (!lsp) return false;
  const seq = useReferences.getState().seq + 1;
  showPanel();
  if (!lsp.enabled) {
    useReferences.setState({ status: "unsupported", symbol: null, items: [], seq, focusPending: false });
    return true;
  }
  notify(null);
  useReferences.setState({ status: "loading", symbol: null, items: [], seq, focusPending: true });
  const { plugin, workspace } = lsp;
  plugin.client.sync();
  const current = (s: ReferencesState) => s.seq === seq;
  plugin.client
    .request<unknown, unknown>("textDocument/references", {
      textDocument: { uri: plugin.uri },
      position: plugin.toPosition(view.state.selection.main.head),
      context: { includeDeclaration: true },
    })
    .then(async (result) => {
      const locations = normalizeLocations(result);
      // One read per file; open files answer with the text the server has (positions match it).
      const docs = new Map<string, Promise<Text | null>>();
      const docOf = (uri: string) => {
        let d = docs.get(uri);
        if (!d) {
          d = workspace.requestFile(uri).then(
            (f) => f?.doc ?? null,
            () => null,
          );
          docs.set(uri, d);
        }
        return d;
      };
      const seen = new Set<string>();
      const unique = locations.filter((l) => {
        const key = `${l.uri}:${l.range.start.line}:${l.range.start.character}`;
        return !seen.has(key) && !!seen.add(key);
      });
      const items = await Promise.all(
        unique.map(async (l) => {
          const path = workspace.pathOf(l.uri);
          return reference(l, path, path === null ? null : await docOf(l.uri));
        }),
      );
      if (!current(useReferences.getState())) return;
      const sorted = sortReferences(items);
      const named = sorted.find((r) => r.text !== null && r.to > r.from);
      useReferences.setState({
        status: "done",
        items: sorted,
        symbol: named?.text?.slice(named.from, named.to) ?? null,
      });
    })
    .catch(() => {
      if (current(useReferences.getState())) useReferences.setState({ status: "error", items: [] });
    });
  return true;
}

function reference(l: LspLocation, path: string | null, doc: Text | null): Reference {
  const { start, end } = l.range;
  const line = doc && start.line < doc.lines ? doc.line(start.line + 1).text : null;
  const from = line === null ? 0 : Math.min(start.character, line.length);
  const to =
    line === null ? 0 : end.line === start.line ? Math.min(Math.max(end.character, from), line.length) : line.length;
  return {
    uri: l.uri,
    path,
    display: path ?? displayUri(l.uri),
    line: start.line,
    character: start.character,
    from,
    to,
    text: line,
  };
}
