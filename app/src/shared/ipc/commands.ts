// Typed command map: one entry per backend command (crates/contract COMMANDS).
import type { AppInfo } from "./generated/AppInfo";
import type { CspViolation } from "./generated/CspViolation";
import type { Settings } from "./generated/Settings";
import type { SettingsPatch } from "./generated/SettingsPatch";

type NoArgs = Record<string, never>;

export interface CommandMap {
  app_info: { args: NoArgs; result: AppInfo };
  settings_get: { args: NoArgs; result: Settings };
  settings_update: { args: { patch: SettingsPatch }; result: Settings };
  log_csp_violation: { args: { violation: CspViolation }; result: null };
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
} satisfies Record<Command, true>;
