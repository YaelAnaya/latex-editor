// Typed command map: one entry per backend command (crates/contract COMMANDS).
import type { AppInfo } from "./generated/AppInfo";
import type { Capabilities } from "./generated/Capabilities";
import type { CspViolation } from "./generated/CspViolation";
import type { ProjectSetTrust } from "./generated/ProjectSetTrust";
import type { Settings } from "./generated/Settings";
import type { SettingsPatch } from "./generated/SettingsPatch";
import type { ToolchainReport } from "./generated/ToolchainReport";
import type { ToolchainSetPath } from "./generated/ToolchainSetPath";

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
} satisfies Record<Command, true>;
