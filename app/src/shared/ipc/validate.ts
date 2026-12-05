// Runtime guards for values crossing the IPC boundary (responses and fixtures).
import type { AppInfo } from "./generated/AppInfo";
import type { Settings } from "./generated/Settings";

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

export function isSettings(v: unknown): v is Settings {
  return (
    isObject(v) &&
    ["system", "light", "dark"].includes(v.theme as string) &&
    ["system", "en", "es"].includes(v.language as string) &&
    Number.isInteger(v.editorFontSize)
  );
}

export function isAppInfo(v: unknown): v is AppInfo {
  return isObject(v) && typeof v.name === "string" && typeof v.identifier === "string" && typeof v.version === "string";
}
