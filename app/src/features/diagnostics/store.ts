// Language server diagnostics (M3-05, FR-09 LSP part). Kept per file for every
// file the server reports on (not only the shown one), separate from Build
// diagnostics (M4-04): `source` is always "lsp" here.
import { create } from "zustand";

/** UTF-16, 0-based (BACKEND_SCHEMA §3). */
export interface Position {
  line: number;
  character: number;
}
export interface Range {
  start: Position;
  end: Position;
}
export type Severity = "error" | "warning" | "info" | "hint";

/** BACKEND_SCHEMA §3 `Diagnostic`, as the Problems panel shows it. */
export interface Diagnostic {
  id: string;
  source: "lsp" | "build";
  severity: Severity;
  message: string;
  code?: string;
  location?: { path: string; range: Range };
  /**
   * Potentially outdated: the buffer changed after the text these were
   * computed for (or they were published for an older version), and the
   * server hasn't refreshed them yet.
   */
  stale: boolean;
}

export interface FileDiagnostics {
  path: string;
  items: Diagnostic[];
  stale: boolean;
}

interface DiagnosticsStore {
  /** By Project-relative path; files without diagnostics are absent. */
  files: Record<string, FileDiagnostics>;
  set(path: string, items: Omit<Diagnostic, "id" | "stale">[], stale: boolean): void;
  setStale(path: string, stale: boolean): void;
  clear(): void;
}

let nextId = 0;

export const useDiagnostics = create<DiagnosticsStore>((set) => ({
  files: {},
  set: (path, items, stale) =>
    set((s) => {
      const files = { ...s.files };
      if (items.length === 0) delete files[path];
      else files[path] = { path, stale, items: items.map((d) => ({ ...d, id: `lsp-${++nextId}`, stale })) };
      return { files };
    }),
  setStale: (path, stale) =>
    set((s) => {
      const f = s.files[path];
      if (!f || f.stale === stale) return s;
      return { files: { ...s.files, [path]: { ...f, stale, items: f.items.map((d) => ({ ...d, stale })) } } };
    }),
  clear: () => set({ files: {} }),
}));

const RANK: Record<Severity, number> = { error: 0, warning: 1, info: 2, hint: 3 };

/** Every diagnostic, by path, then position, then severity. */
export function sortedDiagnostics(files: Record<string, FileDiagnostics>): Diagnostic[] {
  const pos = (d: Diagnostic) => d.location?.range.start ?? { line: -1, character: 0 };
  return Object.values(files)
    .sort((a, b) => a.path.localeCompare(b.path))
    .flatMap((f) =>
      [...f.items].sort(
        (a, b) =>
          pos(a).line - pos(b).line || pos(a).character - pos(b).character || RANK[a.severity] - RANK[b.severity],
      ),
    );
}

export interface Counts {
  error: number;
  warning: number;
  /** Information and hints. */
  info: number;
}

export function countBySeverity(items: Diagnostic[]): Counts {
  const c: Counts = { error: 0, warning: 0, info: 0 };
  for (const d of items) {
    if (d.severity === "error") c.error += 1;
    else if (d.severity === "warning") c.warning += 1;
    else c.info += 1;
  }
  return c;
}
