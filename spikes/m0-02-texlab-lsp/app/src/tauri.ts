import { invoke } from "@tauri-apps/api/core";

export interface ProjectInfo { rootUri: string; files: string[] }

export const projectInfo = () => invoke<ProjectInfo>("project_info");
export const readFile = (uri: string) => invoke<string>("read_file", { uri });
export const lspKill = () => invoke<number>("lsp_kill");
export const lspStatus = () => invoke<[string, number, string[]]>("lsp_status");
export const autorunRequested = () => invoke<boolean>("autorun_requested");

export function log(line: string): void {
  console.info("SPIKE_LOG", line);
  void invoke("spike_log", { line }).catch(() => {});
}

export async function reportSelfTest(report: unknown): Promise<void> {
  await invoke("report_selftest", { report: JSON.stringify(report) });
}
