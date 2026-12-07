// Language server diagnostics (M3-05, FR-09 LSP part). Kept per file for every
// file the server reports on (not only the shown one), separate from Build
// diagnostics (M4-04, `buildDiagnostics.ts`): `source` is always "lsp" here.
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
   * server hasn't refreshed them yet. Build: the file differs from what was compiled.
   */
  stale: boolean;
  /** Build diagnostics (M4-04): how far the location can be trusted. */
  accuracy?: "exact" | "approximate";
  buildId?: string;
  /** A Build failure the log doesn't explain (a missing tool, a timeout…): shown localized. */
  outcome?: { errorCode: string | null; failedTool: string | null };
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
  return sortDiagnostics(Object.values(files).flatMap((f) => f.items));
}

/**
 * By path (unlocated ones first: they can't be found by looking at a file),
 * then position, then severity; the sort is stable, so sources keep their order.
 */
export function sortDiagnostics(items: Diagnostic[]): Diagnostic[] {
  const pos = (d: Diagnostic) => d.location?.range.start ?? { line: -1, character: 0 };
  const path = (d: Diagnostic) => d.location?.path ?? "";
  return [...items].sort(
    (a, b) =>
      path(a).localeCompare(path(b)) ||
      pos(a).line - pos(b).line ||
      pos(a).character - pos(b).character ||
      RANK[a.severity] - RANK[b.severity],
  );
}

/**
 * Presentation-only dedupe (TRD §5): the same problem reported twice (same
 * severity, place, column included, and text, e.g. by both sources) is shown
 * once. The stored diagnostics of each source are never merged; apply it after
 * the source filter, so hiding one source never hides the other's report.
 */
export function dedupeDiagnostics(items: Diagnostic[]): Diagnostic[] {
  const seen = new Set<string>();
  return items.filter((d) => {
    const s = d.location?.range.start;
    const key = [
      d.severity,
      d.location?.path ?? "",
      s?.line ?? "",
      s?.character ?? "",
      d.message.trim().toLowerCase(),
    ].join("\u0000");
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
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
