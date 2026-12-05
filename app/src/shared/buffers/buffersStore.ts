import { create } from "zustand";

/**
 * Open editor buffers known to the UI. M2-03 fills it from CodeMirror; until
 * then it only carries the dirty set the Explorer's guard checks before
 * renaming or deleting (APP_FLOW §3: resolve unsaved changes first).
 */
interface BuffersState {
  dirty: Set<string>;
  setDirty(path: string, dirty: boolean): void;
}

export const useBuffers = create<BuffersState>((set) => ({
  dirty: new Set(),
  setDirty: (path, dirty) =>
    set((s) => {
      const next = new Set(s.dirty);
      if (dirty) next.add(path);
      else next.delete(path);
      return { dirty: next };
    }),
}));

/** Dirty buffers at `path` or inside it. */
export function dirtyUnder(dirty: Set<string>, path: string): string[] {
  return [...dirty].filter((p) => p === path || p.startsWith(`${path}/`));
}
