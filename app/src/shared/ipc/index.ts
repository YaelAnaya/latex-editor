// The only module allowed to import @tauri-apps/api (enforced by Biome).
// Typed commands, generated DTOs and the mock bridge arrive in M1-03.
import { invoke as tauriInvoke } from "@tauri-apps/api/core";

export function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return tauriInvoke<T>(command, args);
}

/** Forwards CSP violations to the backend log (outside Tauri, e.g. Vitest, it is a no-op). */
export function reportCspViolations(): void {
  addEventListener("securitypolicyviolation", (e) => {
    invoke("log_csp_violation", {
      directive: e.violatedDirective,
      blocked: e.blockedURI,
      source: `${e.sourceFile}:${e.lineNumber}:${e.columnNumber}`,
    }).catch(() => {});
  });
}
