// Public IPC API for features. Backend access goes through these typed functions only.
import { type IpcBridge, inTauri } from "./bridge";
import type { Args, Command, Result } from "./commands";
import { IpcError, toAppError } from "./errors";
import type { CspViolation } from "./generated/CspViolation";
import type { SettingsPatch } from "./generated/SettingsPatch";
import { createMockBridge } from "./mock-bridge";
import { tauriBridge } from "./tauri-bridge";

let bridge: IpcBridge = inTauri() ? tauriBridge : createMockBridge();

/** Tests and the dev browser can swap the transport. */
export function setBridge(next: IpcBridge): void {
  bridge = next;
}

async function call<C extends Command>(command: C, args: Args<C>): Promise<Result<C>> {
  try {
    return await bridge.invoke(command, args);
  } catch (e) {
    throw new IpcError(toAppError(e));
  }
}

const none = {} as Record<string, never>;

export const ipc = {
  appInfo: () => call("app_info", none),
  settingsGet: () => call("settings_get", none),
  settingsUpdate: (patch: SettingsPatch) => call("settings_update", { patch }),
  logCspViolation: (violation: CspViolation) => call("log_csp_violation", { violation }),
};

/** Forwards CSP violations to the backend log. */
export function reportCspViolations(): void {
  addEventListener("securitypolicyviolation", (e) => {
    ipc
      .logCspViolation({
        directive: e.violatedDirective,
        blocked: e.blockedURI,
        source: `${e.sourceFile}:${e.lineNumber}:${e.columnNumber}`,
      })
      .catch(() => {});
  });
}

export { IpcError, isAppError, toAppError } from "./errors";
export type { AppError } from "./generated/AppError";
export type { ErrorCode } from "./generated/ErrorCode";
export type { LanguagePreference } from "./generated/LanguagePreference";
export type { Settings } from "./generated/Settings";
export type { SettingsPatch } from "./generated/SettingsPatch";
export type { ThemePreference } from "./generated/ThemePreference";
