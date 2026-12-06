import { localStore } from "@/shared/storage/localStore";
import type { IpcBridge } from "./bridge";
import type { Args, Command, Result } from "./commands";
import type { AppError } from "./generated/AppError";
import type { Capabilities } from "./generated/Capabilities";
import type { DraftPut } from "./generated/DraftPut";
import type { EventEnvelope } from "./generated/EventEnvelope";
import type { FileEntry } from "./generated/FileEntry";
import type { ProjectSummary } from "./generated/ProjectSummary";
import type { RecoveryDraft } from "./generated/RecoveryDraft";
import type { SaveInput } from "./generated/SaveInput";
import type { SaveResult } from "./generated/SaveResult";
import type { SessionState } from "./generated/SessionState";
import type { Settings } from "./generated/Settings";
import type { ToolchainReport } from "./generated/ToolchainReport";
import type { WorkspaceState } from "./generated/WorkspaceState";
import { isSettings } from "./validate";

export type Handlers = { [C in Command]: (args: Args<C>) => Result<C> | Promise<Result<C>> };

/** Mock channels: `channel()` registers a handler under an id the "backend" can post to. */
const channels = new Map<number, (message: unknown) => void>();
let nextChannel = 0;
export function postToChannel(ref: unknown, message: unknown) {
  const id = (ref as { mockChannel?: number } | null)?.mockChannel;
  if (id !== undefined) channels.get(id)?.(message);
}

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
    };
  };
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
  return {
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
      const p: MockProject = {
        id: newId(),
        displayName: "Demo",
        rootPath: "/Users/demo/Demo",
        lastOpenedAt: "2026-12-05T10:00:00Z",
        trusted: false,
        missing: false,
        main: "main.tex",
        candidates: [],
      };
      projects.set(p.id, p);
      open = p.id;
      return state(p, true);
    },
    project_open_recent: ({ projectId }) => {
      const p = projects.get(projectId);
      if (!p) throw notFound();
      if (p.missing) throw notFound();
      open = p.id;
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
      open = p.id;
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
      open = p.id;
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
      if (open === projectId) open = null;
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
    channel(onMessage) {
      const id = ++nextChannel;
      channels.set(id, onMessage as (message: unknown) => void);
      return { mockChannel: id };
    },
  };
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
