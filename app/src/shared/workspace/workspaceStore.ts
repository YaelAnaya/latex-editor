import { create } from "zustand";
import {
  type AppError,
  type CreateProjectInput,
  IpcError,
  ipc,
  type ProjectSettingsPatch,
  type ProjectSummary,
  toAppError,
  type WorkspaceState,
} from "@/shared/ipc";

const asAppError = (e: unknown) => (e instanceof IpcError ? e.appError : toAppError(e));

interface WorkspaceStore {
  current: WorkspaceState | null;
  recents: ProjectSummary[];
  busy: boolean;
  error: AppError | null;
  loadRecents(): Promise<void>;
  /** Each returns the opened Workspace, or null if the dialog was canceled or the call failed (see `error`). */
  openDialog(title: string): Promise<WorkspaceState | null>;
  openRecent(id: string): Promise<WorkspaceState | null>;
  create(input: CreateProjectInput, title: string): Promise<WorkspaceState | null>;
  locate(id: string, title: string): Promise<WorkspaceState | null>;
  setMainDocument(path: string): Promise<void>;
  /** A Build resolved `% !TEX root` to another Main Document (already persisted by the backend). */
  adoptMainDocument(path: string): void;
  /** `project_update_settings` (engine, Auto build, auto-save, debounce, timeout; clamped by the backend). */
  updateSettings(patch: ProjectSettingsPatch): Promise<void>;
  /** Answers the first-open Trust question (APP_FLOW §2.5). */
  decideTrust(trust: boolean): Promise<void>;
  /** Restricted shell-escape (ADR-0015): enabling sends the second confirmation the user just gave. */
  setRestrictedShellEscape(on: boolean): Promise<void>;
  close(): Promise<void>;
  clearError(): void;
}

export const useWorkspace = create<WorkspaceStore>((set, get) => {
  async function run<T>(f: () => Promise<T>): Promise<T | null> {
    set({ busy: true, error: null });
    try {
      return await f();
    } catch (e) {
      set({ error: asAppError(e) });
      return null;
    } finally {
      set({ busy: false });
    }
  }
  const adopt = async (s: WorkspaceState | null) => {
    if (s) set({ current: s });
    return s;
  };
  return {
    current: null,
    recents: [],
    busy: false,
    error: null,
    // Background refresh: never blocks the Create/Open buttons.
    async loadRecents() {
      try {
        set({ recents: await ipc.projectList() });
      } catch (e) {
        set({ error: asAppError(e) });
      }
    },
    openDialog: async (title) => adopt(await run(() => ipc.projectOpenDialog(title))),
    openRecent: async (id) => adopt(await run(() => ipc.projectOpenRecent(id))),
    create: async (input, title) => adopt(await run(() => ipc.projectCreateDialog(input, title))),
    locate: async (id, title) => adopt(await run(() => ipc.projectLocateDialog(id, title))),
    async setMainDocument(path) {
      const cur = get().current;
      if (!cur) return;
      await adopt(await run(() => ipc.projectSetMainDocument(cur.project.id, path)));
    },
    adoptMainDocument(path) {
      const cur = get().current;
      if (!cur || cur.mainDocument === path) return;
      set({ current: { ...cur, mainDocument: path, candidates: [] } });
    },
    async updateSettings(patch) {
      const cur = get().current;
      if (!cur) return;
      try {
        const settings = await ipc.projectUpdateSettings(cur.project.id, patch);
        const now = get().current;
        if (now?.project.id === cur.project.id) set({ current: { ...now, settings } });
      } catch (e) {
        set({ error: asAppError(e) });
      }
    },
    async decideTrust(trust) {
      const cur = get().current;
      if (!cur) return;
      if (!trust) {
        set({ current: { ...cur, trustPrompt: false } });
        return;
      }
      const caps = await run(() =>
        ipc.projectSetTrust({ projectId: cur.project.id, change: "grant", confirmed: false }),
      );
      if (caps)
        set({
          current: { ...cur, trustPrompt: false, capabilities: caps, project: { ...cur.project, trusted: true } },
        });
    },
    async setRestrictedShellEscape(on) {
      const cur = get().current;
      if (!cur) return;
      try {
        const capabilities = await ipc.projectSetTrust({
          projectId: cur.project.id,
          change: on ? "enableRestrictedShellEscape" : "disableRestrictedShellEscape",
          confirmed: on,
        });
        const now = get().current;
        if (now?.project.id === cur.project.id) set({ current: { ...now, capabilities } });
      } catch (e) {
        set({ error: asAppError(e) });
      }
    },
    async close() {
      const cur = get().current;
      if (cur) await run(() => ipc.projectClose(cur.project.id));
      set({ current: null });
    },
    clearError: () => set({ error: null }),
  };
});
