import { create } from "zustand";
import type { DocumentSnapshot, RecoveryDraft } from "@/shared/ipc";

/**
 * A Recovery Draft that can't be restored silently (APP_FLOW §7): the file
 * changed on disk since the draft's base, or it was deleted.
 */
export interface RecoveryItem {
  draft: RecoveryDraft;
  /** What is on disk now (null: deleted). */
  disk: DocumentSnapshot | null;
}

interface RecoveryStore {
  /** Waiting for a decision, shown one at a time. */
  queue: RecoveryItem[];
  /** "Later": kept (the draft stays stored) until reviewed again. */
  postponed: RecoveryItem[];
  add(items: RecoveryItem[]): void;
  /** The item at `path` is decided (recovered or discarded). */
  resolve(path: string): void;
  postpone(path: string): void;
  /** Brings postponed items back (all, or the one at `path`). */
  review(path?: string): void;
  reset(): void;
}

export const useRecovery = create<RecoveryStore>((set) => ({
  queue: [],
  postponed: [],
  add: (items) => set((s) => ({ queue: [...s.queue, ...items] })),
  resolve: (path) =>
    set((s) => ({
      queue: s.queue.filter((i) => i.draft.path !== path),
      postponed: s.postponed.filter((i) => i.draft.path !== path),
    })),
  postpone: (path) =>
    set((s) => {
      const item = s.queue.find((i) => i.draft.path === path);
      return item ? { queue: s.queue.filter((i) => i !== item), postponed: [...s.postponed, item] } : {};
    }),
  review: (path) =>
    set((s) => {
      const back = s.postponed.filter((i) => path === undefined || i.draft.path === path);
      return { queue: [...s.queue, ...back], postponed: s.postponed.filter((i) => !back.includes(i)) };
    }),
  reset: () => set({ queue: [], postponed: [] }),
}));

/** Recovered text equal to the disk (line endings aside) recovers nothing. */
export const sameText = (a: string, b: string) => a.replace(/\r\n?/g, "\n") === b.replace(/\r\n?/g, "\n");
