import { create } from "zustand";
import { localStore } from "@/shared/storage/localStore";

export type ThemePreference = "system" | "light" | "dark";
export type LanguagePreference = "system" | "en" | "es";

export interface Settings {
  theme: ThemePreference;
  language: LanguagePreference;
  editorFontSize: number;
}

export const FONT_SIZE_MIN = 10;
export const FONT_SIZE_MAX = 24;
export const DEFAULT_SETTINGS: Settings = { theme: "system", language: "system", editorFontSize: 14 };

/** Port: where settings are persisted. localStorage until the SQLite settings repository (M1-04). */
export interface SettingsPort {
  load(): Settings;
  save(settings: Settings): void;
}

const KEY = "latex-editor.settings.v1";

export const localSettingsPort: SettingsPort = {
  load() {
    try {
      const raw = localStore.getItem(KEY);
      return raw ? sanitize(JSON.parse(raw)) : DEFAULT_SETTINGS;
    } catch {
      return DEFAULT_SETTINGS;
    }
  },
  save(settings) {
    localStore.setItem(KEY, JSON.stringify(settings));
  },
};

export function sanitize(value: unknown): Settings {
  const v = (typeof value === "object" && value !== null ? value : {}) as Partial<Record<keyof Settings, unknown>>;
  const theme = v.theme === "light" || v.theme === "dark" ? v.theme : "system";
  const language = v.language === "en" || v.language === "es" ? v.language : "system";
  const size = typeof v.editorFontSize === "number" ? Math.round(v.editorFontSize) : DEFAULT_SETTINGS.editorFontSize;
  return { theme, language, editorFontSize: Math.min(FONT_SIZE_MAX, Math.max(FONT_SIZE_MIN, size)) };
}

interface SettingsState extends Settings {
  update(patch: Partial<Settings>): void;
}

export function createSettingsStore(port: SettingsPort) {
  return create<SettingsState>((set, get) => ({
    ...port.load(),
    update(patch) {
      const { theme, language, editorFontSize } = { ...get(), ...patch };
      const next = sanitize({ theme, language, editorFontSize });
      set(next);
      port.save(next);
    },
  }));
}

export const useSettings = createSettingsStore(localSettingsPort);
