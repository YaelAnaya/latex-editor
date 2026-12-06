import { create } from "zustand";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { type AppError, type DocumentSnapshot, IpcError, ipc, type SaveResult, toAppError } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import {
  type Buffer,
  clearBuffers,
  createBuffer,
  deleteBuffer,
  getBuffer,
  markSaved,
  publishStatus,
  saveInput,
} from "./registry";

const asAppError = (e: unknown) => (e instanceof IpcError ? e.appError : toAppError(e));

/** The disk no longer matches the buffer's base: the user picks Compare / Reload / Keep my copy. */
export interface Conflict {
  path: string;
  /** What is on disk now (null: deleted), read when the conflict was found. */
  disk: DocumentSnapshot | null;
}

export type Notice =
  | { key: "editor.eolNormalized"; file: string; eol: string }
  | { key: "editor.saveAllFailed"; count: number };

const inFlight = new Set<string>();

interface EditorStore {
  tabs: string[];
  active: string | null;
  /** Bumped when the active tab's buffer is replaced, so the view swaps state. */
  revision: number;
  loading: string | null;
  error: AppError | null;
  notice: Notice | null;
  conflicts: Conflict[];
  /** Opens (or focuses) a file in a tab. */
  open(path: string): Promise<boolean>;
  activate(path: string): void;
  /** Closes a tab; with unsaved changes it refuses unless `discard` is set and returns false. */
  close(path: string, discard?: boolean): boolean;
  /** "Convert to UTF-8" after confirmation; reloads the buffer as editable. */
  convertToUtf8(path: string): Promise<void>;
  /** Saves one buffer (the active one by default). True when it was written. */
  save(path?: string): Promise<boolean>;
  /** Saves every dirty, editable buffer; true only if all were written (a build needs that). */
  saveAll(): Promise<boolean>;
  /** Conflict resolution: replace the buffer with the disk version (undo history restarts). */
  reload(path: string): Promise<void>;
  /** Conflict resolution: write my copy over the disk version the user was shown. */
  keepMine(path: string): Promise<void>;
  dismissConflict(path: string): void;
  reset(): void;
  clearError(): void;
  clearNotice(): void;
}

const projectIdNow = () => useWorkspace.getState().current?.project.id;

async function readDisk(projectId: string, path: string): Promise<DocumentSnapshot | null> {
  try {
    return await ipc.fsReadText(projectId, path);
  } catch (e) {
    if (asAppError(e).code === "NOT_FOUND") return null;
    throw e;
  }
}

export const useEditor = create<EditorStore>((set, get) => ({
  tabs: [],
  active: null,
  revision: 0,
  loading: null,
  error: null,
  notice: null,
  conflicts: [],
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
      return { tabs, active, conflicts: s.conflicts.filter((c) => c.path !== path) };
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
  async save(path = get().active ?? undefined) {
    const projectId = projectIdNow();
    const b = path ? getBuffer(path) : undefined;
    if (!projectId || !b || b.snapshot.readOnly || inFlight.has(b.path)) return false;
    return saveBuffer(b, projectId, b.snapshot.diskHash);
  },
  async saveAll() {
    const projectId = projectIdNow();
    if (!projectId) return false;
    const dirty = useBuffers.getState().dirty;
    const targets = get()
      .tabs.map((p) => getBuffer(p))
      .filter((b): b is Buffer => !!b && dirty.has(b.path) && !b.snapshot.readOnly && !inFlight.has(b.path));
    if (targets.length === 0) return true;
    const docs = new Map(targets.map((b) => [b.path, b.state.doc]));
    const inputs = targets.map((b) => saveInput(b, projectId));
    for (const b of targets) inFlight.add(b.path);
    try {
      const outcomes = await ipc.fsSaveAll(inputs);
      let failed = 0;
      for (const o of outcomes) {
        const doc = docs.get(o.path);
        if (o.result && doc) {
          applySaved(o.path, doc, o.result);
        } else if (o.error) {
          failed += 1;
          if (o.error.code === "CONFLICT") await raiseConflict(projectId, o.path);
          else set({ error: o.error });
        }
      }
      if (failed > 0) set({ notice: { key: "editor.saveAllFailed", count: failed } });
      return failed === 0;
    } catch (e) {
      set({ error: asAppError(e) });
      return false;
    } finally {
      for (const b of targets) inFlight.delete(b.path);
    }
  },
  async reload(path) {
    const projectId = projectIdNow();
    if (!projectId) return;
    try {
      const snap = await readDisk(projectId, path);
      if (snap) {
        createBuffer(snap);
        set((s) => ({ revision: s.revision + 1 }));
      }
      get().dismissConflict(path);
    } catch (e) {
      set({ error: asAppError(e) });
    }
  },
  async keepMine(path) {
    const projectId = projectIdNow();
    const conflict = get().conflicts.find((c) => c.path === path);
    const b = getBuffer(path);
    if (!projectId || !conflict || !b) return;
    get().dismissConflict(path);
    // The explicit hash of the version the user was shown; never a blind overwrite.
    await saveBuffer(b, projectId, conflict.disk?.diskHash ?? null);
  },
  dismissConflict: (path) => set((s) => ({ conflicts: s.conflicts.filter((c) => c.path !== path) })),
  reset() {
    clearBuffers();
    inFlight.clear();
    set({ tabs: [], active: null, loading: null, error: null, notice: null, conflicts: [] });
  },
  clearError: () => set({ error: null }),
  clearNotice: () => set({ notice: null }),
}));

function applySaved(path: string, doc: Buffer["baseDoc"], result: SaveResult) {
  markSaved(path, doc, result);
  const b = getBuffer(path);
  if (b && useEditor.getState().active === path) publishStatus(b.state, b.snapshot);
  if (result.eolNormalized) {
    useEditor.setState({ notice: { key: "editor.eolNormalized", file: path, eol: result.eol } });
  }
}

async function raiseConflict(projectId: string, path: string) {
  try {
    const disk = await readDisk(projectId, path);
    useEditor.setState((s) => ({ conflicts: [...s.conflicts.filter((c) => c.path !== path), { path, disk }] }));
  } catch (e) {
    useEditor.setState({ error: asAppError(e) });
  }
}

async function saveBuffer(b: Buffer, projectId: string, expectedDiskHash: string | null): Promise<boolean> {
  const doc = b.state.doc;
  inFlight.add(b.path);
  try {
    applySaved(b.path, doc, await ipc.fsSave(saveInput(b, projectId, expectedDiskHash)));
    return true;
  } catch (e) {
    const err = asAppError(e);
    if (err.code === "CONFLICT") await raiseConflict(projectId, b.path);
    else useEditor.setState({ error: err });
    return false;
  } finally {
    inFlight.delete(b.path);
  }
}
