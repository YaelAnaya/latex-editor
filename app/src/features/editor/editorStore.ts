import { create } from "zustand";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { type AppError, IpcError, ipc, toAppError } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { clearBuffers, createBuffer, deleteBuffer, getBuffer } from "./registry";

const asAppError = (e: unknown) => (e instanceof IpcError ? e.appError : toAppError(e));

interface EditorStore {
  tabs: string[];
  active: string | null;
  /** Bumped when the active tab's buffer is replaced, so the view swaps state. */
  revision: number;
  loading: string | null;
  error: AppError | null;
  /** Opens (or focuses) a file in a tab. */
  open(path: string): Promise<boolean>;
  activate(path: string): void;
  /** Closes a tab; with unsaved changes it refuses unless `discard` is set and returns false. */
  close(path: string, discard?: boolean): boolean;
  /** "Convert to UTF-8" after confirmation; reloads the buffer as editable. */
  convertToUtf8(path: string): Promise<void>;
  reset(): void;
  clearError(): void;
}

export const useEditor = create<EditorStore>((set, get) => ({
  tabs: [],
  active: null,
  revision: 0,
  loading: null,
  error: null,
  async open(path) {
    if (get().tabs.includes(path)) {
      set({ active: path });
      return true;
    }
    const projectId = useWorkspace.getState().current?.project.id;
    if (!projectId) return false;
    set({ loading: path, error: null });
    try {
      createBuffer(await ipc.fsReadText(projectId, path));
      set((s) => ({ tabs: [...s.tabs, path], active: path }));
      return true;
    } catch (e) {
      set({ error: asAppError(e) });
      return false;
    } finally {
      set({ loading: null });
    }
  },
  activate: (path) => set({ active: path }),
  close(path, discard = false) {
    if (useBuffers.getState().dirty.has(path) && !discard) return false;
    deleteBuffer(path);
    set((s) => {
      const i = s.tabs.indexOf(path);
      const tabs = s.tabs.filter((p) => p !== path);
      const active = s.active === path ? (tabs[Math.min(i, tabs.length - 1)] ?? null) : s.active;
      return { tabs, active };
    });
    return true;
  },
  async convertToUtf8(path) {
    const projectId = useWorkspace.getState().current?.project.id;
    const b = getBuffer(path);
    if (!projectId || !b) return;
    try {
      createBuffer(await ipc.fsConvertUtf8(projectId, path, b.snapshot.diskHash));
      set((s) => ({ active: path, revision: s.revision + 1, error: null }));
    } catch (e) {
      set({ error: asAppError(e) });
    }
  },
  reset() {
    clearBuffers();
    set({ tabs: [], active: null, loading: null, error: null });
  },
  clearError: () => set({ error: null }),
}));
