import { localStore } from "@/shared/storage/localStore";
import type { IpcBridge } from "./bridge";
import type { Args, Command, Result } from "./commands";
import type { AppError } from "./generated/AppError";
import type { Capabilities } from "./generated/Capabilities";
import type { EventEnvelope } from "./generated/EventEnvelope";
import type { Settings } from "./generated/Settings";
import type { ToolchainReport } from "./generated/ToolchainReport";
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

const MOCK_TEXBIN = "/Library/TeX/texbin";
const mockTools = (): ToolchainReport["tools"] => [
  { name: "latexmk", state: "ready", version: "Latexmk 4.88 (mock)" },
  { name: "pdflatex", state: "ready", version: "pdfTeX 3.14 (mock)" },
  { name: "xelatex", state: "ready", version: "XeTeX (mock)" },
  { name: "lualatex", state: "ready", version: "LuaHBTeX (mock)" },
  { name: "bibtex", state: "ready", version: "BibTeX 0.99e (mock)" },
  { name: "biber", state: "invalid", reason: "usage: lipo <input_file> <command> (mock)" },
  { name: "synctex", state: "ready", version: "SyncTeX 1.5 (mock)" },
  { name: "kpsewhich", state: "ready", version: "kpathsea 6.4 (mock)" },
];

type MockTrust = { trusted: boolean; restricted: boolean };
const caps = (t: MockTrust): Capabilities =>
  t.trusted
    ? { build: true, git: true, shellEscape: t.restricted ? "restricted" : "off", texlabPath: true }
    : { build: false, git: false, shellEscape: null, texlabPath: false };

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
  let texbin: string | null = null; // null = platform default
  const trust = new Map<string, MockTrust>();
  const report = (): ToolchainReport => ({
    texbinDir: texbin ?? MOCK_TEXBIN,
    source: texbin ? "configured" : "default",
    tools: mockTools(),
  });
  const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
  const project = (id: string): MockTrust => {
    if (!uuid.test(id)) throw invalid("projectId", "not a UUID");
    const t = trust.get(id) ?? { trusted: false, restricted: false };
    trust.set(id, t);
    return t;
  };
  return {
    toolchain_detect: () => report(),
    toolchain_set_path: ({ input }) => {
      if (input.path !== null && !input.path.startsWith("/")) throw invalid("path", "must be an absolute path");
      texbin = input.path;
      return report();
    },
    project_capabilities: ({ projectId }) => caps(project(projectId)),
    project_set_trust: ({ input }) => {
      const t = project(input.projectId);
      switch (input.change) {
        case "grant":
          t.trusted = true;
          break;
        case "revoke":
          t.trusted = false;
          t.restricted = false;
          break;
        case "enableRestrictedShellEscape":
          if (!t.trusted)
            throw { code: "NOT_TRUSTED", messageKey: "error.notTrusted", retryable: false } satisfies AppError;
          if (!input.confirmed)
            throw {
              code: "INVALID_ARGUMENT",
              messageKey: "error.needsConfirmation",
              retryable: false,
            } satisfies AppError;
          t.restricted = true;
          break;
        case "disableRestrictedShellEscape":
          t.restricted = false;
          break;
      }
      return caps(t);
    },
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
