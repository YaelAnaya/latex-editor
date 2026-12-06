import { create } from "zustand";
import { type AppError, type FileEntry, type FsChange, IpcError, ipc, toAppError } from "@/shared/ipc";

const asAppError = (e: unknown) => (e instanceof IpcError ? e.appError : toAppError(e));
export const parentOf = (p: string) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");

interface ExplorerState {
  projectId: string | null;
  /** Loaded directory listings by directory path ("" = root). */
  children: Map<string, FileEntry[]>;
  expanded: Set<string>;
  selected: string | null;
  error: AppError | null;
  reset(projectId: string): Promise<void>;
  load(dir: string): Promise<void>;
  toggle(dir: string): Promise<void>;
  select(path: string | null): void;
  /** Reloads the listings affected by a change at `path` (its parent, and itself if it was a loaded folder). */
  refreshAround(path: string): Promise<void>;
  /** Watcher batch: forget listings under removed paths, reload the loaded listings that changed. */
  applyChanges(changes: FsChange[]): Promise<void>;
  /** Events were lost: reload every loaded listing. */
  refreshAll(): Promise<void>;
  setError(e: unknown): void;
  clearError(): void;
}

const below = (k: string, path: string) => k === path || k.startsWith(`${path}/`);

export const useExplorer = create<ExplorerState>((set, get) => {
  /** Drops listings (and expanded marks) at or below each path. */
  const forget = (paths: string[]) => {
    if (paths.length === 0) return;
    const children = new Map(get().children);
    for (const k of [...children.keys()]) if (paths.some((p) => below(k, p))) children.delete(k);
    set({ children, expanded: new Set([...get().expanded].filter((k) => !paths.some((p) => below(k, p)))) });
  };
  /** Reloads one listing; a folder that is gone is forgotten instead of reported. */
  const reload = async (dir: string) => {
    const id = get().projectId;
    if (!id) return;
    try {
      const entries = await ipc.fsList(id, dir);
      if (get().projectId === id) set((s) => ({ children: new Map(s.children).set(dir, entries) }));
    } catch {
      if (dir) forget([dir]);
    }
  };
  return {
    projectId: null,
    children: new Map(),
    expanded: new Set(),
    selected: null,
    error: null,
    async reset(projectId) {
      set({ projectId, children: new Map(), expanded: new Set(), selected: null, error: null });
      await get().load("");
    },
    async load(dir) {
      const id = get().projectId;
      if (!id) return;
      try {
        const entries = await ipc.fsList(id, dir);
        set((s) => ({ children: new Map(s.children).set(dir, entries) }));
      } catch (e) {
        set({ error: asAppError(e) });
      }
    },
    async toggle(dir) {
      const expanded = new Set(get().expanded);
      if (expanded.has(dir)) {
        expanded.delete(dir);
        set({ expanded });
        return;
      }
      expanded.add(dir);
      set({ expanded });
      if (!get().children.has(dir)) await get().load(dir);
    },
    select: (selected) => set({ selected }),
    async refreshAround(path) {
      const children = new Map(get().children);
      // Drop stale listings at or below the changed path.
      for (const k of [...children.keys()]) if (k === path || k.startsWith(`${path}/`)) children.delete(k);
      const expanded = new Set([...get().expanded].filter((k) => k !== path && !k.startsWith(`${path}/`)));
      set({ children, expanded });
      await get().load(parentOf(path));
    },
    async applyChanges(changes) {
      forget(changes.filter((c) => c.kind === "removed" && c.path !== "").map((c) => c.path));
      const dirs = new Set<string>();
      for (const c of changes) {
        dirs.add(parentOf(c.path));
        if (c.kind === "dir") dirs.add(c.path);
      }
      await Promise.all([...dirs].filter((d) => get().children.has(d)).map(reload));
    },
    async refreshAll() {
      await Promise.all([...get().children.keys()].map(reload));
    },
    setError: (e) => set({ error: asAppError(e) }),
    clearError: () => set({ error: null }),
  };
});
