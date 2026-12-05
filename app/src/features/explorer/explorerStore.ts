import { create } from "zustand";
import { type AppError, type FileEntry, IpcError, ipc, toAppError } from "@/shared/ipc";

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
  setError(e: unknown): void;
  clearError(): void;
}

export const useExplorer = create<ExplorerState>((set, get) => ({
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
  setError: (e) => set({ error: asAppError(e) }),
  clearError: () => set({ error: null }),
}));
