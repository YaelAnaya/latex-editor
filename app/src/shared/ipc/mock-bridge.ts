import { allowedExternalUrl, normalizeExternalUrl } from "@/shared/lib/externalUrl";
import { localStore } from "@/shared/storage/localStore";
import type { IpcBridge } from "./bridge";
import type { Args, Command, Result } from "./commands";
import type { AppError } from "./generated/AppError";
import type { BuildRequest } from "./generated/BuildRequest";
import type { BuildRequestOutcome } from "./generated/BuildRequestOutcome";
import type { BuildStatus } from "./generated/BuildStatus";
import type { BuildTrigger } from "./generated/BuildTrigger";
import type { Capabilities } from "./generated/Capabilities";
import type { DraftPut } from "./generated/DraftPut";
import type { Engine } from "./generated/Engine";
import type { EventEnvelope } from "./generated/EventEnvelope";
import type { FileEntry } from "./generated/FileEntry";
import type { LogCursor } from "./generated/LogCursor";
import type { ProjectSettings } from "./generated/ProjectSettings";
import type { ProjectSummary } from "./generated/ProjectSummary";
import type { RecoveryDraft } from "./generated/RecoveryDraft";
import type { SaveInput } from "./generated/SaveInput";
import type { SaveResult } from "./generated/SaveResult";
import type { SessionState } from "./generated/SessionState";
import type { Settings } from "./generated/Settings";
import type { ToolchainReport } from "./generated/ToolchainReport";
import type { ViewerState } from "./generated/ViewerState";
import type { WorkspaceState } from "./generated/WorkspaceState";
import { createMockArtifacts } from "./mock-artifacts";
import { followLog, type MockCompile, type MockLog, mockCompile, mockLog, writeStep } from "./mock-build";
import { createMockSync } from "./mock-sync";
import { isSettings } from "./validate";

export type Handlers = { [C in Command]: (args: Args<C>) => Result<C> | Promise<Result<C>> };

/** Mock channels: `channel()` registers a handler under an id the "backend" can post to. */
const channels = new Map<number, (message: unknown) => void>();
let nextChannel = 0;
export function postToChannel(ref: unknown, message: unknown) {
  const id = (ref as { mockChannel?: number } | null)?.mockChannel;
  if (id !== undefined) channels.get(id)?.(message);
}

/** Events the mock "backend" emits go to the most recently created mock bridge. */
let mockEmit: (event: string, env: EventEnvelope<unknown>) => void = () => {};
/**
 * Bumped by every new mock bridge: timers a previous bridge's mock Build left
 * running (a test that ends mid-Build) must not emit into the next test.
 */
let bridgeEpoch = 0;

const BUILD_STATE = "workspace://build-state";
const DIAGNOSTICS = "workspace://diagnostics";
const FS_CHANGED = "workspace://fs-changed";

/**
 * `globalThis.__LATEX_EDITOR_MOCK_PROJECT__` (mock only, M5-04): "Open folder" opens a Project
 * holding exactly these files (path → text) with `main` as its Main Document, instead of the demo tree.
 */
interface MockProjectPreset {
  files: Record<string, string>;
  main: string;
}

/** `globalThis.__LATEX_EDITOR_MOCK_DISK__` (mock only): another program writes a Project file. */
interface MockDisk {
  write(path: string, text: string): void;
}

/**
 * True while `globalThis.__LATEX_EDITOR_MOCK_HOLD_BUILD__` is set: mock Builds
 * stay `running` until it is cleared (or they are canceled), so an e2e test
 * can act during a Build without racing its timing. Mock only.
 */
const mockHoldsBuilds = () =>
  (globalThis as { __LATEX_EDITOR_MOCK_HOLD_BUILD__?: boolean }).__LATEX_EDITOR_MOCK_HOLD_BUILD__ === true;

/** How long each phase of a mock Build lasts (ms); tests shorten them. */
export const mockBuildTiming = { preparing: 150, running: 1200, validating: 150, canceling: 100 };

const DEFAULT_PROJECT_SETTINGS: ProjectSettings = {
  engine: "pdflatex",
  autoBuild: true,
  autoSave: false,
  debounceMs: 800,
  timeoutSeconds: 120,
};
const ENGINES: Engine[] = ["pdflatex", "xelatex", "lualatex"];
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, Math.trunc(v)));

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
  // Workspace: the "native dialogs" pick the next folder in MockFolders (tests can override handlers).
  type MockProject = Omit<ProjectSummary, "recoveryDrafts"> & { main: string | null; candidates: string[] };
  const projects = new Map<string, MockProject>();
  let open: string | null = null;
  let convertedLegacy = false;
  let counter = 0;
  const newId = () => `00000000-0000-4000-8000-${String(++counter).padStart(12, "0")}`;
  // Recovery Drafts and sessions per Project (they outlive a "restart" that keeps these handlers).
  type MockDraft = RecoveryDraft & { generation: string; version: number };
  const drafts = new Map<string, Map<string, MockDraft>>();
  const sessions = new Map<string, SessionState>();
  const draftsOf = (id: string) => drafts.get(id) ?? drafts.set(id, new Map()).get(id) ?? new Map<string, MockDraft>();
  const summaryOf = ({ main: _m, candidates: _c, ...s }: MockProject): ProjectSummary => ({
    ...s,
    recoveryDrafts: draftsOf(s.id).size,
  });
  const state = (p: MockProject, trustPrompt: boolean): WorkspaceState => {
    const t = project(p.id);
    p.trusted = t.trusted;
    const { main, candidates } = p;
    return {
      project: summaryOf(p),
      mainDocument: main,
      candidates: main ? [] : candidates,
      trustPrompt,
      capabilities: caps(t),
      settings: settingsOf(p.id),
    };
  };
  const projectSettings = new Map<string, ProjectSettings>();
  const settingsOf = (id: string): ProjectSettings => ({ ...(projectSettings.get(id) ?? DEFAULT_PROJECT_SETTINGS) });
  const notFound = (): AppError => ({ code: "NOT_FOUND", messageKey: "error.folderNotFound", retryable: false });

  // A small in-memory Project tree for the Explorer (paths → "file" | "dir" | "symlink").
  const tree = new Map<string, FileEntry["kind"]>([
    ["main.tex", "file"],
    ["refs.bib", "file"],
    ["capítulos", "dir"],
    ["capítulos/intro.tex", "file"],
    ["capítulos/método.tex", "file"],
    ["figuras", "dir"],
    ["figuras/diagrama.png", "file"],
    ["enlace", "symlink"],
    ["antiguo.tex", "file"],
    ["externo.tex", "file"],
  ]);
  const contents = new Map<string, string>([
    [
      "main.tex",
      "\\documentclass{article}\n\\usepackage[spanish]{babel}\n\\begin{document}\n\\input{capítulos/intro}\n\\cite{knuth1984}\n\\end{document}\n",
    ],
    ["refs.bib", "@book{knuth1984,\n  author = {Donald E. Knuth},\n  title = {The TeXbook},\n  year = 1984\n}\n"],
    ["capítulos/intro.tex", "\\section{Introducción}\nTexto con acentos: canción, año.\n"],
    ["capítulos/método.tex", "\\section{Método}\n"],
    ["antiguo.tex", "Canción en Latin-1\n"],
    ["externo.tex", "Versión original\n"],
  ]);
  // Plays an external editor: externo.tex changes on disk right after it is first read.
  let externalEditDone = false;
  // M5-02: an e2e test plays another program writing a file of the open Project:
  // the disk changes and the watcher reports it (`workspace://fs-changed`).
  let fsSequence = { generation: -1, next: 0 };
  (globalThis as { __LATEX_EDITOR_MOCK_DISK__?: MockDisk }).__LATEX_EDITOR_MOCK_DISK__ = {
    write(path, text) {
      if (!open) return;
      contents.set(path, text);
      tree.set(path, "file");
      if (fsSequence.generation !== generation) fsSequence = { generation, next: 0 };
      mockEmit(FS_CHANGED, {
        projectId: open,
        workspaceGeneration: generation,
        sequence: fsSequence.next++,
        emittedAt: "2026-12-06T10:00:00Z",
        payload: { changes: [{ path, kind: "file", diskHash: hashOf(text) }], rescan: false },
      });
    },
  };
  let lspSink: unknown = null;
  const save = (input: SaveInput): SaveResult => {
    needOpen(input.projectId);
    checkPath(input.path);
    if (tree.get(input.path) === "symlink") throw fsErr("PATH_DENIED", "error.pathDenied");
    const exists = contents.has(input.path);
    const current = exists ? hashOf(contents.get(input.path) ?? "") : null;
    if (current !== input.expectedDiskHash) throw fsErr("CONFLICT", "error.fileChanged");
    const text = input.text.replace(/\r\n?/g, "\n");
    contents.set(input.path, text);
    tree.set(input.path, "file");
    const eol = input.eol === "CRLF" ? "CRLF" : "LF";
    return {
      path: input.path,
      diskHash: hashOf(text),
      buffer: input.buffer,
      eol,
      eolNormalized: input.eol === "MIXED",
    };
  };
  const hashOf = (text: string) =>
    [...text]
      .reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7)
      .toString(16)
      .padStart(64, "0");
  const fsErr = (code: AppError["code"], messageKey: string): AppError => ({ code, messageKey, retryable: false });
  const checkPath = (p: string) => {
    if (!p || p.startsWith("/") || p.split("/").some((c) => c === ".." || c === "" || c === ".git")) {
      throw fsErr("PATH_DENIED", "error.pathDenied");
    }
  };
  const needOpen = (projectId: string) => {
    if (open !== projectId) throw fsErr("PROJECT_BUSY", "error.projectNotOpen");
  };
  const under = (p: string) => [...tree.keys()].filter((k) => k === p || k.startsWith(`${p}/`));
  const parentOf = (p: string) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");

  // M4-01: a Build scheduler like the backend's (one active Build, one pending request,
  // debounced automatic requests), emitting `workspace://build-state` per Workspace generation.
  let generation = 0;
  // M4-05: Artifact candidates and Last Good Artifacts (see mock-artifacts.ts).
  const artifacts = createMockArtifacts({
    open: () => open,
    generation: () => generation,
    emit: (event, env) => mockEmit(event, env),
    text: (path) => contents.get(path),
    files: () => contents.entries(),
    mainDocument: (id) => projects.get(id)?.main ?? null,
    rejected: (buildId) => build.rejected(buildId),
  });
  // M5-03: SyncTeX forward/inverse and page boxes (see mock-sync.ts).
  const sync = createMockSync({
    open: () => open,
    text: (path) => contents.get(path),
    artifact: (projectId, artifactId) => artifacts.find(projectId, artifactId),
  });
  type Plan = { trigger: BuildTrigger; main: string; engine: Engine };
  const build = (() => {
    let status: BuildStatus = { state: "idle", active: null, pending: null, last: null, available: true };
    let pending: Plan | null = null;
    let sequence = 0;
    let counter = 0;
    let timers: ReturnType<typeof setTimeout>[] = [];
    let debounce: ReturnType<typeof setTimeout> | null = null;
    const live = (f: () => void) => {
      const epoch = bridgeEpoch;
      return () => {
        if (epoch === bridgeEpoch) f();
      };
    };
    const later = (ms: number, f: () => void) => timers.push(setTimeout(live(f), ms));
    const emit = () => {
      if (!open) return;
      status = { ...status, pending: pending?.trigger ?? null };
      mockEmit(BUILD_STATE, {
        projectId: open,
        workspaceGeneration: generation,
        sequence: sequence++,
        emittedAt: "2026-12-06T10:00:00Z",
        payload: structuredClone(status),
      });
    };
    const idleState = (): BuildStatus["state"] => (pending ? "queued" : "idle");
    // M4-04: what each Build compiled, and its log.
    const runs = new Map<string, MockCompile>();
    const logs = new Map<string, MockLog>();
    let diagnosticsSequence = 0;
    let stopFollow: (() => void) | null = null;
    const finish = (id: string, canceled = false) => {
      const a = status.active;
      if (!a || a.buildId !== id) return;
      const run = runs.get(id);
      const log = logs.get(id);
      if (log) {
        if (!canceled) writeStep(log, 1, 1);
        log.finished = true;
        for (const f of log.listeners) f();
      }
      const result = canceled ? "canceled" : (run?.result ?? "succeeded");
      status = {
        ...status,
        active: null,
        state: "idle",
        last: {
          ...a,
          status: result,
          errorCode: canceled ? null : (run?.errorCode ?? null),
          failedTool: canceled ? null : (run?.failedTool ?? null),
        },
      };
      // A Build that ends normally publishes its diagnostics; a canceled one doesn't.
      if (!canceled && run && open)
        mockEmit(DIAGNOSTICS, {
          projectId: open,
          workspaceGeneration: generation,
          sequence: diagnosticsSequence++,
          emittedAt: "2026-12-06T10:00:00Z",
          payload: structuredClone(run.diagnostics),
        });
      if (pending?.trigger === "manual") start(pending);
      else {
        status.state = idleState();
        emit();
      }
      if (result === "succeeded") artifacts.published(a.buildId, a.mainDocument);
    };
    const phase = (id: string, state: "running" | "validating") => {
      if (status.active?.buildId !== id || status.state === "canceling") return;
      status = { ...status, state };
      emit();
    };
    const start = (plan: Plan) => {
      pending = null;
      const buildId = `00000000-0000-4000-9000-${String(++counter).padStart(12, "0")}`;
      status = {
        ...status,
        state: "preparing",
        active: { buildId, trigger: plan.trigger, mainDocument: plan.main, engine: plan.engine },
      };
      emit();
      const t = mockBuildTiming;
      later(t.preparing, () => {
        if (status.active?.buildId !== buildId || status.state === "canceling") return;
        // latexmk starts: the run's transcript is written in steps while it runs (M4-04).
        const run = mockCompile(buildId, plan.main, contents, hashOf);
        runs.set(buildId, run);
        if (run.stdout || run.stderr) {
          const log = { ...mockLog(), stdout: run.stdout, stderr: run.stderr };
          logs.set(buildId, log);
          for (let step = 1; step <= 4; step += 1) later((t.running * step) / 5, () => writeStep(log, step, 5));
        }
        phase(buildId, "running");
      });
      // An e2e test may hold the mock Build in `running` (see `mockHoldsBuilds`).
      const leaveRunning = () => {
        if (mockHoldsBuilds() && status.active?.buildId === buildId && status.state === "running") {
          later(25, leaveRunning);
          return;
        }
        phase(buildId, "validating");
        later(t.validating, () => {
          if (status.state !== "canceling") finish(buildId);
        });
      };
      later(t.preparing + t.running, leaveRunning);
    };
    return {
      status: () => structuredClone({ ...status, pending: pending?.trigger ?? null }),
      request(plan: Plan, debounceMs: number): "accepted" | "queued" {
        if (plan.trigger === "manual" && !status.active) {
          if (debounce) clearTimeout(debounce);
          start(plan);
          return "accepted";
        }
        pending = plan.trigger === "auto" && pending?.trigger === "manual" ? { ...plan, trigger: "manual" } : plan;
        if (plan.trigger === "auto" && !status.active && pending.trigger === "auto") {
          if (debounce) clearTimeout(debounce);
          debounce = setTimeout(
            live(() => {
              debounce = null;
              if (pending && !status.active) start(pending);
            }),
            debounceMs,
          );
        }
        if (!status.active) status.state = "queued";
        emit();
        return "queued";
      },
      cancel(buildId?: string) {
        // A stale cancel (that Build already ended) changes nothing, like the backend.
        if (buildId && status.active?.buildId !== buildId) return this.status();
        const dropped = pending !== null;
        pending = null;
        if (debounce) clearTimeout(debounce);
        const a = status.active;
        if (a && status.state !== "canceling" && (!buildId || buildId === a.buildId)) {
          status = { ...status, state: "canceling" };
          later(mockBuildTiming.canceling, () => finish(a.buildId, true));
          emit();
        } else if (dropped) {
          if (!a) status.state = "idle";
          emit();
        }
        return structuredClone({ ...status, pending: null });
      },
      /** The viewer rejected this Build's candidate (M4-05): it reads as failed. */
      rejected(buildId: string) {
        if (status.last?.buildId !== buildId) return;
        status = {
          ...status,
          last: { ...status.last, status: "failed", errorCode: "ARTIFACT_INVALID", failedTool: null },
        };
        emit();
      },
      /** Auto build turned off: a waiting automatic request is dropped. */
      dropPendingAuto() {
        if (pending?.trigger !== "auto") return;
        pending = null;
        if (debounce) clearTimeout(debounce);
        if (!status.active) status.state = "idle";
        emit();
      },
      /** Streams a Build's log (M4-04); a new call supersedes the previous stream. */
      followLog(buildId: string, cursor: LogCursor | undefined, onChunk: unknown) {
        const log = logs.get(buildId);
        if (!log) throw buildErr("NOT_FOUND", "error.notFound", { what: "buildLog" });
        stopFollow?.();
        stopFollow = followLog(log, cursor, (c) => postToChannel(onChunk, c));
        return null;
      },
      reset() {
        for (const t of timers) clearTimeout(t);
        if (debounce) clearTimeout(debounce);
        timers = [];
        debounce = null;
        pending = null;
        sequence = 0;
        diagnosticsSequence = 0;
        stopFollow?.();
        stopFollow = null;
        runs.clear();
        logs.clear();
        status = { state: "idle", active: null, pending: null, last: null, available: true };
      },
    };
  })();
  const activate = (id: string) => {
    if (open) artifacts.closed(open);
    build.reset();
    generation += 1;
    open = id;
  };
  const buildErr = (code: AppError["code"], messageKey: string, details?: AppError["details"]): AppError => ({
    code,
    messageKey,
    retryable: false,
    ...(details ? { details } : {}),
  });
  /** `% !TEX key = value` in the leading comment block, like `domain::magic`. */
  const magic = (text: string, key: "root" | "program") => {
    for (const line of text.split("\n").slice(0, 20)) {
      const l = line.trim();
      if (!l.startsWith("%")) {
        if (l) break;
        continue;
      }
      const m = /^%+\s*!tex\s+(?:ts-)?(\w+)\s*=\s*(.*)$/i.exec(l);
      if (m?.[1]?.toLowerCase() === key) return m[2]?.trim() ?? "";
    }
    return null;
  };
  const resolveFrom = (from: string, ref: string) => {
    const parts = parentOf(from) ? parentOf(from).split("/") : [];
    for (const c of ref.split("/")) {
      if (c === "..") {
        if (parts.length === 0) return null;
        parts.pop();
      } else if (c && c !== ".") parts.push(c);
    }
    return parts.join("/");
  };
  const requestBuild = ({ input }: { input: BuildRequest }): BuildRequestOutcome => {
    if (input.clean && input.trigger !== "manual")
      throw buildErr("INVALID_ARGUMENT", "error.invalidArgument", { field: "clean" });
    needOpen(input.projectId);
    const p = projects.get(input.projectId);
    if (!p) throw notFound();
    if (!project(p.id).trusted) throw buildErr("NOT_TRUSTED", "error.notTrusted");
    const s = settingsOf(p.id);
    if (input.trigger === "auto" && !s.autoBuild)
      return {
        requestId: input.requestId,
        disposition: "ignored",
        mainDocument: null,
        mainDocumentChanged: false,
        engine: null,
        rejectedProgram: null,
        status: build.status(),
      };
    let main = p.main && contents.has(p.main) ? p.main : null;
    let changed = false;
    const active = input.activePath;
    const rootRef = active?.endsWith(".tex") ? magic(contents.get(active) ?? "", "root") : null;
    if (active && rootRef !== null) {
      const ref = rootRef.toLowerCase().endsWith(".tex") ? rootRef : `${rootRef}.tex`;
      const root = resolveFrom(active, ref);
      if (!root || !contents.has(root))
        throw buildErr("INVALID_ARGUMENT", "build.invalidRoot", { root: root ?? rootRef });
      changed = root !== p.main;
      main = root;
    }
    if (!main) throw buildErr("NOT_FOUND", "build.noMainDocument", { action: "chooseMainDocument" });
    const program = magic(contents.get(main) ?? "", "program");
    const allowed = ENGINES.find((e) => e === program?.toLowerCase());
    const engine = allowed ?? s.engine;
    if (changed) p.main = main;
    const disposition = build.request({ trigger: input.trigger, main, engine }, s.debounceMs);
    return {
      requestId: input.requestId,
      disposition,
      mainDocument: main,
      mainDocumentChanged: changed,
      engine,
      rejectedProgram: program !== null && !allowed ? program : null,
      status: build.status(),
    };
  };
  return {
    ...artifacts.handlers,
    ...sync.handlers,
    build_request: requestBuild,
    build_cancel: ({ input }) => {
      needOpen(input.projectId);
      return build.cancel(input.buildId);
    },
    build_status: ({ projectId }) => {
      needOpen(projectId);
      return build.status();
    },
    build_logs: ({ input, onChunk }) => {
      needOpen(input.projectId);
      return build.followLog(input.buildId, input.cursor, onChunk);
    },
    project_update_settings: ({ input }) => {
      const p = projects.get(input.projectId);
      if (!p) throw notFound();
      const cur = settingsOf(p.id);
      const { engine, autoBuild, autoSave, debounceMs, timeoutSeconds } = input.patch;
      if (engine !== undefined && !ENGINES.includes(engine)) throw invalid("engine", "not on the allowlist");
      const next: ProjectSettings = {
        engine: engine ?? cur.engine,
        autoBuild: autoBuild ?? cur.autoBuild,
        autoSave: autoSave ?? cur.autoSave,
        debounceMs: clamp(debounceMs ?? cur.debounceMs, 300, 3000),
        timeoutSeconds: clamp(timeoutSeconds ?? cur.timeoutSeconds, 30, 600),
      };
      projectSettings.set(p.id, next);
      if (!next.autoBuild && open === p.id) build.dropPendingAuto();
      return next;
    },
    fs_list: ({ input }) => {
      needOpen(input.projectId);
      if (input.path && tree.get(input.path) !== "dir") throw fsErr("PATH_DENIED", "error.pathDenied");
      const kids = [...tree.entries()].filter(([k]) => parentOf(k) === input.path);
      return kids
        .map(([path, kind]) => ({ name: path.slice(path.lastIndexOf("/") + 1), path, kind }))
        .sort((a, b) => Number(a.kind !== "dir") - Number(b.kind !== "dir") || a.name.localeCompare(b.name));
    },
    fs_create: ({ input }) => {
      needOpen(input.projectId);
      checkPath(input.path);
      if (tree.has(input.path)) throw fsErr("CONFLICT", "error.alreadyExists");
      tree.set(input.path, input.kind);
      return { name: input.path.slice(input.path.lastIndexOf("/") + 1), path: input.path, kind: input.kind };
    },
    fs_rename: ({ input }) => {
      needOpen(input.projectId);
      checkPath(input.from);
      checkPath(input.to);
      if (tree.get(input.from) === "symlink") throw fsErr("PATH_DENIED", "error.pathDenied");
      if (tree.has(input.to)) throw fsErr("CONFLICT", "error.alreadyExists");
      for (const k of under(input.from)) {
        const kind = tree.get(k);
        const text = contents.get(k);
        tree.delete(k);
        contents.delete(k);
        if (kind) tree.set(input.to + k.slice(input.from.length), kind);
        if (text !== undefined) contents.set(input.to + k.slice(input.from.length), text);
      }
      return null;
    },
    fs_delete_preview: ({ input }) => {
      needOpen(input.projectId);
      checkPath(input.path);
      if (tree.get(input.path) === "symlink") throw fsErr("PATH_DENIED", "error.pathDenied");
      const paths = under(input.path).sort();
      if (paths.length === 0) throw fsErr("NOT_FOUND", "error.notFound");
      return { paths, total: paths.length };
    },
    fs_delete: ({ input }) => {
      needOpen(input.projectId);
      const paths = under(input.path);
      if (paths.length !== input.expectedEntries) throw fsErr("CONFLICT", "error.contentsChanged");
      for (const k of paths) {
        tree.delete(k);
        contents.delete(k);
      }
      return paths.length;
    },
    fs_reveal: ({ input }) => {
      needOpen(input.projectId);
      return null;
    },
    fs_read_text: ({ input }) => {
      needOpen(input.projectId);
      checkPath(input.path);
      const kind = tree.get(input.path);
      if (kind === "symlink") throw fsErr("PATH_DENIED", "error.pathDenied");
      if (kind !== "file") throw fsErr("NOT_FOUND", "error.notFound");
      if (input.path.endsWith(".png")) throw fsErr("ENCODING_UNSUPPORTED", "error.binaryFile");
      const text = contents.get(input.path) ?? "";
      if (input.path === "externo.tex" && !externalEditDone) {
        externalEditDone = true;
        contents.set(input.path, "Versión editada fuera\n");
      }
      const legacy = input.path === "antiguo.tex" && !convertedLegacy;
      return {
        path: input.path,
        text,
        diskHash: hashOf(text),
        eol: "LF",
        bom: false,
        encoding: legacy ? "windows-1252" : "UTF-8",
        ...(legacy ? { readOnly: "non-utf8" as const } : {}),
      };
    },
    fs_convert_utf8: ({ input }) => {
      needOpen(input.projectId);
      const text = contents.get(input.path) ?? "";
      if (input.expectedDiskHash !== hashOf(text)) throw fsErr("CONFLICT", "error.fileChanged");
      convertedLegacy = true;
      return { path: input.path, text, diskHash: hashOf(text), eol: "LF", bom: false, encoding: "UTF-8" };
    },
    fs_save: ({ input }) => save(input),
    fs_save_all: ({ inputs }) =>
      inputs.map((input) => {
        try {
          return { path: input.path, result: save(input) };
        } catch (e) {
          return { path: input.path, error: e as AppError };
        }
      }),
    project_list: () => [...projects.values()].map(summaryOf).reverse(),
    session_get: ({ projectId }) => {
      needOpen(projectId);
      return sessions.get(projectId) ?? null;
    },
    session_put: ({ input }) => {
      needOpen(input.projectId);
      for (const t of input.tabs) checkPath(t.path);
      sessions.set(input.projectId, input);
      return null;
    },
    draft_put: ({ input }: { input: DraftPut }) => {
      needOpen(input.projectId);
      checkPath(input.path);
      const all = draftsOf(input.projectId);
      const old = all.get(input.path);
      const stored = !(old && old.generation === input.buffer.generation && old.version > input.buffer.version);
      if (stored)
        all.set(input.path, {
          path: input.path,
          text: input.text,
          baseHash: input.baseHash,
          eol: input.eol,
          bom: input.bom,
          updatedAt: "2026-12-05T10:00:00Z",
          generation: input.buffer.generation,
          version: input.buffer.version,
        });
      return { path: input.path, buffer: input.buffer, stored };
    },
    draft_list: ({ projectId }) => {
      needOpen(projectId);
      return [...draftsOf(projectId).values()]
        .map(({ generation: _g, version: _v, ...d }) => d)
        .sort((a, b) => a.path.localeCompare(b.path));
    },
    draft_discard: ({ input }) => {
      needOpen(input.projectId);
      const all = draftsOf(input.projectId);
      const d = all.get(input.path);
      if (!d) return false;
      if (input.saved && (d.generation !== input.saved.generation || d.version > input.saved.version)) return false;
      return all.delete(input.path);
    },
    app_close_resolve: () => null,
    // No language server in the mock: it reports ready so the UI flows can be exercised.
    lsp_start: ({ projectId }) => {
      needOpen(projectId);
      return { state: "ready" };
    },
    lsp_stop: ({ projectId }) => {
      needOpen(projectId);
      return { state: "stopped" };
    },
    lsp_restart: ({ projectId }) => {
      needOpen(projectId);
      return { state: "starting" };
    },
    // A minimal server: initialize (incremental sync, completion) and a few LaTeX completions; other requests get null.
    lsp_connect: ({ projectId, onMessage }) => {
      needOpen(projectId);
      lspSink = onMessage;
      return { rootUri: "file:///Users/demo/Demo/" };
    },
    lsp_send: ({ projectId, message }) => {
      needOpen(projectId);
      const m = JSON.parse(message) as { id?: number; method?: string; params?: MockLspParams };
      if (m.id === undefined || !m.method) return null;
      const result =
        m.method === "initialize"
          ? {
              capabilities: {
                textDocumentSync: 2,
                completionProvider: { triggerCharacters: ["\\", "{"] },
                ...MOCK_NAV_CAPABILITIES,
              },
            }
          : m.method === "textDocument/completion"
            ? MOCK_COMPLETION
            : mockNavigation(m.method, m.params, contents);
      queueMicrotask(() => postToChannel(lspSink, JSON.stringify({ jsonrpc: "2.0", id: m.id, result })));
      return null;
    },
    project_open_dialog: () => {
      // M5-04: an e2e test may open a Project of its own files instead of the demo tree.
      const preset = (globalThis as { __LATEX_EDITOR_MOCK_PROJECT__?: MockProjectPreset })
        .__LATEX_EDITOR_MOCK_PROJECT__;
      if (preset) {
        tree.clear();
        contents.clear();
        for (const [path, text] of Object.entries(preset.files)) {
          const parts = path.split("/");
          for (let i = 1; i < parts.length; i++) tree.set(parts.slice(0, i).join("/"), "dir");
          tree.set(path, "file");
          contents.set(path, text);
        }
      }
      const p: MockProject = {
        id: newId(),
        displayName: "Demo",
        rootPath: "/Users/demo/Demo",
        lastOpenedAt: "2026-12-05T10:00:00Z",
        trusted: false,
        missing: false,
        main: preset?.main ?? "main.tex",
        candidates: [],
      };
      projects.set(p.id, p);
      activate(p.id);
      return state(p, true);
    },
    project_open_recent: ({ projectId }) => {
      const p = projects.get(projectId);
      if (!p) throw notFound();
      if (p.missing) throw notFound();
      activate(p.id);
      return state(p, false);
    },
    project_create_dialog: ({ input }) => {
      const p: MockProject = {
        id: newId(),
        displayName: input.title || "Untitled",
        rootPath: `/Users/demo/${input.title || "Untitled"}`,
        lastOpenedAt: "2026-12-05T10:00:00Z",
        trusted: true,
        missing: false,
        main: "main.tex",
        candidates: [],
      };
      projects.set(p.id, p);
      project(p.id).trusted = true;
      activate(p.id);
      return state(p, false);
    },
    project_locate_dialog: ({ projectId }) => {
      const p = projects.get(projectId);
      if (!p) throw notFound();
      p.missing = false;
      p.rootPath = `${p.rootPath} (located)`;
      const t = project(p.id);
      t.trusted = false;
      t.restricted = false;
      activate(p.id);
      return state(p, true);
    },
    project_set_main_document: ({ input }) => {
      const p = projects.get(input.projectId);
      if (!p) throw notFound();
      if (!input.path.endsWith(".tex") || input.path.includes("..")) {
        throw {
          code: "INVALID_ARGUMENT",
          messageKey: "error.invalidMainDocument",
          retryable: false,
        } satisfies AppError;
      }
      p.main = input.path;
      return state(p, false);
    },
    project_close: ({ projectId }) => {
      if (open === projectId) {
        artifacts.closed(projectId);
        open = null;
        build.reset();
      }
      return null;
    },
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
          if (open === input.projectId) build.cancel();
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
    // M5-02: the viewer state per Main Document, kept in localStorage per Project
    // so a reload of the page ("restart") finds it, validated like the backend.
    viewer_state_get: ({ projectId }) => {
      needOpen(projectId);
      try {
        const v: unknown = JSON.parse(localStore.getItem(`${VIEWER_KEY}.${projectId}`) ?? "{}");
        return { viewers: isViewerMap(v) ? v : {} };
      } catch {
        return { viewers: {} };
      }
    },
    viewer_state_put: ({ input }) => {
      needOpen(input.projectId);
      if (!isViewerMap(input.viewers)) throw invalid("viewers", "not a valid viewer state map");
      localStore.setItem(`${VIEWER_KEY}.${input.projectId}`, JSON.stringify(input.viewers));
      return null;
    },
    // M5-02: records what would be opened (the backend opens it in the system's handler).
    system_open_url: ({ input }) => {
      // Like the backend: allowed, and already normalized (exactly what the confirmation showed).
      if (allowedExternalUrl(input.url) === null || normalizeExternalUrl(input.url)?.href !== input.url)
        throw { code: "INVALID_ARGUMENT", messageKey: "link.notAllowed", retryable: false } satisfies AppError;
      (globalThis as { __LATEX_EDITOR_MOCK_OPENED_URLS__?: string[] }).__LATEX_EDITOR_MOCK_OPENED_URLS__?.push(
        input.url,
      );
      return null;
    },
  };
}

const VIEWER_KEY = "latex-editor.mock.viewer";
const MAX_VIEWERS = 256;

/** The `viewer_state_put` rules of the backend: `.tex` keys, page 1..100000, offset 0..1, zoom 25–400 % or a fit mode. */
function isViewerMap(v: unknown): v is ViewerState["viewers"] {
  if (!v || typeof v !== "object" || Array.isArray(v)) return false;
  const entries = Object.entries(v);
  if (entries.length > MAX_VIEWERS) return false;
  const finite = (n: unknown): n is number => typeof n === "number" && Number.isFinite(n);
  return entries.every(([k, p]) => {
    if (!k.toLowerCase().endsWith(".tex") || k.startsWith("/") || k.split("/").some((c) => c === "" || c === ".."))
      return false;
    const { page, offset, zoom } = (p ?? {}) as Record<string, unknown>;
    return (
      typeof page === "number" &&
      Number.isInteger(page) &&
      page >= 1 &&
      page <= 100_000 &&
      finite(offset) &&
      offset >= 0 &&
      offset <= 1 &&
      (zoom === "fitWidth" || zoom === "fitPage" || (finite(zoom) && zoom >= 0.25 && zoom <= 4))
    );
  });
}

export function createMockBridge(overrides: Partial<Handlers> = {}) {
  bridgeEpoch += 1;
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
    channel(onMessage) {
      const id = ++nextChannel;
      channels.set(id, onMessage as (message: unknown) => void);
      return { mockChannel: id };
    },
  };
  mockEmit = (event, env) => bridge.emit(event, env);
  return bridge;
}

// M3-03: a fixed completion list (commands, a citation key, an environment snippet).
const MOCK_COMPLETION = {
  isIncomplete: false,
  items: [
    { label: "section", kind: 3, detail: "command", insertText: "section" },
    { label: "subsection", kind: 3, detail: "command", insertText: "subsection" },
    { label: "knuth1984", kind: 18, detail: "@book", insertText: "knuth1984" },
    {
      label: "itemize",
      filterText: "begin itemize",
      kind: 15,
      insertTextFormat: 2,
      insertText: "begin{itemize}\n\t\\item $0\n\\end{itemize}",
    },
  ],
};

// M3-04: scripted navigation answers so the plain-browser dev mode and the e2e
// tests can exercise hover, definition and references without TexLab. Only the
// mock Project's citation key `knuth1984` (main.tex `\cite`, refs.bib entry)
// has answers; everything else gets null, as a server with nothing to say.
const MOCK_NAV_CAPABILITIES = { hoverProvider: true, definitionProvider: true, referencesProvider: true };
const MOCK_ROOT = "file:///Users/demo/Demo/";
type MockLspParams = { textDocument?: { uri?: string }; position?: { line: number; character: number } };

function mockNavigation(method: string, params: MockLspParams | undefined, files: Map<string, string>): unknown {
  const uri = params?.textDocument?.uri ?? "";
  const pos = params?.position;
  if (!uri.startsWith(MOCK_ROOT) || !pos) return null;
  const line = files.get(decodeURIComponent(uri.slice(MOCK_ROOT.length)))?.split("\n")[pos.line] ?? "";
  const at = line.indexOf("knuth1984");
  if (at < 0 || pos.character < at || pos.character > at + 9) return null;
  const range = (l: number, c: number) => ({ start: { line: l, character: c }, end: { line: l, character: c + 9 } });
  const bib = { uri: `${MOCK_ROOT}refs.bib`, range: range(0, 6) };
  switch (method) {
    case "textDocument/hover":
      return {
        // Untrusted Markdown: the client must strip the script, the image and the link target.
        contents: {
          kind: "markdown",
          value:
            '**knuth1984** — *The TeXbook* (Knuth, 1984)\n\n<script>alert(1)</script><img src="x" onerror="alert(2)">\n\n[source](https://example.com)',
        },
        range: range(pos.line, at),
      };
    case "textDocument/definition":
      return [bib];
    case "textDocument/references":
      return [{ uri: `${MOCK_ROOT}main.tex`, range: range(4, 6) }, bib];
    default:
      return null;
  }
}
