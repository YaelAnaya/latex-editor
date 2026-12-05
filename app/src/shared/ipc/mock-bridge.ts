import { localStore } from "@/shared/storage/localStore";
import type { IpcBridge } from "./bridge";
import type { Args, Command, Result } from "./commands";
import type { AppError } from "./generated/AppError";
import type { EventEnvelope } from "./generated/EventEnvelope";
import type { Settings } from "./generated/Settings";
import { isSettings } from "./validate";

export type Handlers = { [C in Command]: (args: Args<C>) => Result<C> | Promise<Result<C>> };

const DEFAULT_SETTINGS: Settings = { theme: "system", language: "system", editorFontSize: 14 };
const SETTINGS_KEY = "latex-editor.mock.settings";

const invalid = (field: string, reason: string): AppError => ({
  code: "INVALID_ARGUMENT",
  messageKey: "error.invalidArgument",
  retryable: false,
  details: { field, reason },
});

/** Mirrors the backend's behaviour for each command; settings persist in localStorage for the plain-browser dev mode. */
export function defaultHandlers(): Handlers {
  const read = (): Settings => {
    try {
      const v: unknown = JSON.parse(localStore.getItem(SETTINGS_KEY) ?? "null");
      return isSettings(v) ? v : DEFAULT_SETTINGS;
    } catch {
      return DEFAULT_SETTINGS;
    }
  };
  return {
    app_info: () => ({ name: "LaTeX Editor", identifier: "io.github.yaelanaya.latex-editor", version: "0.0.0-mock" }),
    settings_get: () => read(),
    settings_update: ({ patch }) => {
      const size = patch.editorFontSize;
      if (size !== undefined && (!Number.isInteger(size) || size < 10 || size > 24)) {
        throw invalid("editorFontSize", `${size} is outside 10–24`);
      }
      const next = { ...read(), ...patch };
      localStore.setItem(SETTINGS_KEY, JSON.stringify(next));
      return next;
    },
    log_csp_violation: ({ violation }) => {
      console.warn("csp-violation", violation);
      return null;
    },
  };
}

export function createMockBridge(overrides: Partial<Handlers> = {}) {
  const handlers: Handlers = { ...defaultHandlers(), ...overrides };
  const listeners = new Map<string, Set<(env: EventEnvelope<unknown>) => void>>();
  const bridge: IpcBridge & { emit<T>(event: string, env: EventEnvelope<T>): void; handlers: Handlers } = {
    handlers,
    async invoke(command, args) {
      const handler = handlers[command] as (a: typeof args) => unknown;
      // Clone like a real IPC hop so callers can't share mutable state with the "backend".
      return structuredClone(await handler(structuredClone(args))) as never;
    },
    async listen(event, handler) {
      const set = listeners.get(event) ?? new Set();
      set.add(handler as (env: EventEnvelope<unknown>) => void);
      listeners.set(event, set);
      return () => set.delete(handler as (env: EventEnvelope<unknown>) => void);
    },
    emit(event, env) {
      for (const h of listeners.get(event) ?? []) h(env as EventEnvelope<unknown>);
    },
  };
  return bridge;
}
