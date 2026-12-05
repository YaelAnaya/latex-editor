import { invoke } from "@tauri-apps/api/core";

export interface WebviewInfo { tauriVersion: string; webviewVersion: string | null; os: string; arch: string }

export const inTauri = () => "__TAURI_INTERNALS__" in window;

export async function webviewInfo(): Promise<WebviewInfo | null> {
  return inTauri() ? invoke<WebviewInfo>("webview_info") : null;
}

export async function autorunRequested(): Promise<boolean> {
  if (new URLSearchParams(location.search).has("autorun")) return true;
  return inTauri() ? invoke<boolean>("autorun_requested") : false;
}

export function log(line: string): void {
  console.info("SPIKE_LOG", line);
  if (inTauri()) void invoke("spike_log", { line }).catch(() => {});
}

export async function reportSelfTest(report: unknown): Promise<void> {
  const json = JSON.stringify(report);
  console.info("SELFTEST_REPORT", json);
  if (inTauri()) await invoke("report_selftest", { report: json });
}
