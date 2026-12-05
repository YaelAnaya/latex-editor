import { create } from "zustand";

/** What the status bar shows about the active editor. */
interface EditorStatus {
  line: number | null;
  col: number | null;
  encoding: string | null;
  eol: string | null;
  readOnly: boolean;
  set(s: Omit<EditorStatus, "set" | "clear">): void;
  clear(): void;
}

export const useEditorStatus = create<EditorStatus>((set) => ({
  line: null,
  col: null,
  encoding: null,
  eol: null,
  readOnly: false,
  set: (s) => set(s),
  clear: () => set({ line: null, col: null, encoding: null, eol: null, readOnly: false }),
}));
