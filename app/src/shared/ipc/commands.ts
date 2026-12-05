// Typed command map: one entry per backend command (crates/contract COMMANDS).
import type { AppInfo } from "./generated/AppInfo";
import type { Capabilities } from "./generated/Capabilities";
import type { CreateProjectInput } from "./generated/CreateProjectInput";
import type { CspViolation } from "./generated/CspViolation";
import type { ProjectSetTrust } from "./generated/ProjectSetTrust";
import type { ProjectSummary } from "./generated/ProjectSummary";
import type { SetMainDocumentInput } from "./generated/SetMainDocumentInput";
import type { Settings } from "./generated/Settings";
import type { SettingsPatch } from "./generated/SettingsPatch";
import type { ToolchainReport } from "./generated/ToolchainReport";
import type { ToolchainSetPath } from "./generated/ToolchainSetPath";
import type { WorkspaceState } from "./generated/WorkspaceState";

type NoArgs = Record<string, never>;

export interface CommandMap {
  app_info: { args: NoArgs; result: AppInfo };
  settings_get: { args: NoArgs; result: Settings };
  settings_update: { args: { patch: SettingsPatch }; result: Settings };
  log_csp_violation: { args: { violation: CspViolation }; result: null };
  toolchain_detect: { args: NoArgs; result: ToolchainReport };
  toolchain_set_path: { args: { input: ToolchainSetPath }; result: ToolchainReport };
  project_capabilities: { args: { projectId: string }; result: Capabilities };
  project_set_trust: { args: { input: ProjectSetTrust }; result: Capabilities };
  project_list: { args: NoArgs; result: ProjectSummary[] };
  project_open_dialog: { args: { title: string }; result: WorkspaceState | null };
  project_open_recent: { args: { projectId: string }; result: WorkspaceState };
  project_create_dialog: { args: { input: CreateProjectInput; title: string }; result: WorkspaceState | null };
  project_locate_dialog: { args: { projectId: string; title: string }; result: WorkspaceState | null };
  project_set_main_document: { args: { input: SetMainDocumentInput }; result: WorkspaceState };
  project_close: { args: { projectId: string }; result: null };
}

export type Command = keyof CommandMap;
export type Args<C extends Command> = CommandMap[C]["args"];
export type Result<C extends Command> = CommandMap[C]["result"];

/** Runtime list of the commands above; a test checks it against the Rust contract. */
export const COMMANDS = {
  app_info: true,
  settings_get: true,
  settings_update: true,
  log_csp_violation: true,
  toolchain_detect: true,
  toolchain_set_path: true,
  project_capabilities: true,
  project_set_trust: true,
  project_list: true,
  project_open_dialog: true,
  project_open_recent: true,
  project_create_dialog: true,
  project_locate_dialog: true,
  project_set_main_document: true,
  project_close: true,
} satisfies Record<Command, true>;
