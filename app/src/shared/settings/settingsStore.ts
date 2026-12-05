import { create } from "zustand";
import { type AppError, IpcError, ipc, type Settings, type SettingsPatch, toAppError } from "@/shared/ipc";

export type { LanguagePreference, ThemePreference } from "@/shared/ipc";
export type { Settings };

export const FONT_SIZE_MIN = 10;
export const FONT_SIZE_MAX = 24;
export const DEFAULT_SETTINGS: Settings = { theme: "system", language: "system", editorFontSize: 14 };

/** Port: where settings live. The backend owns them (settings_get / settings_update). */
export interface SettingsPort {
  load(): Promise<Settings>;
  update(patch: SettingsPatch): Promise<Settings>;
}

export const ipcSettingsPort: SettingsPort = { load: ipc.settingsGet, update: ipc.settingsUpdate };

export function clampFontSize(size: number): number {
  return Math.min(FONT_SIZE_MAX, Math.max(FONT_SIZE_MIN, Math.round(size)));
}

interface SettingsState extends Settings {
  /** Last failed update, shown inline; cleared by the next successful one. */
  error: AppError | null;
  hydrate(): Promise<void>;
  update(patch: SettingsPatch): Promise<void>;
}

export function createSettingsStore(port: SettingsPort) {
  return create<SettingsState>((set, get) => ({
    ...DEFAULT_SETTINGS,
    error: null,
    async hydrate() {
      try {
        set({ ...(await port.load()), error: null });
      } catch (e) {
        set({ error: e instanceof IpcError ? e.appError : toAppError(e) });
      }
    },
    async update(patch) {
      const before: Settings = { theme: get().theme, language: get().language, editorFontSize: get().editorFontSize };
      const clean: SettingsPatch =
        patch.editorFontSize === undefined ? patch : { ...patch, editorFontSize: clampFontSize(patch.editorFontSize) };
      set(clean); // optimistic: the UI follows the control immediately
      try {
        set({ ...(await port.update(clean)), error: null }); // the backend's answer is authoritative
      } catch (e) {
        set({ ...before, error: e instanceof IpcError ? e.appError : toAppError(e) });
      }
    },
  }));
}

export const useSettings = createSettingsStore(ipcSettingsPort);
