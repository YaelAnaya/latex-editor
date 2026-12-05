import { EditorSelection } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { startCompletion, currentCompletions, closeCompletion, completionStatus } from "@codemirror/autocomplete";
import { diagnosticCount } from "@codemirror/lint";
import { LSPPlugin, jumpToDefinition, type LSPClient } from "@codemirror/lsp-client";
import { log, lspKill, lspStatus } from "./tauri";

export interface TestResult { id: string; pass: boolean; detail: string }

interface Api {
  client: LSPClient;
  rootUri: string;
  openUri: (uri: string) => Promise<EditorView>;
  currentUri: () => string | null;
  view: () => EditorView | null;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function waitFor<T>(f: () => T | null | undefined | false, ms = 8000): Promise<T | null> {
  const end = performance.now() + ms;
  while (performance.now() < end) {
    const v = f();
    if (v) return v;
    await sleep(50);
  }
  return null;
}

function append(view: EditorView, text: string) {
  const end = view.state.doc.length;
  view.dispatch({ changes: { from: end, insert: text }, selection: EditorSelection.cursor(end + text.length), userEvent: "input.type" });
}

async function completionHas(view: EditorView, label: string): Promise<{ ok: boolean; labels: string[] }> {
  closeCompletion(view);
  startCompletion(view);
  const shown = (c: { label: string; displayLabel?: string }) => c.displayLabel ?? c.label;
  const hit = await waitFor(() => currentCompletions(view.state).some((c) => shown(c) === label));
  const labels = currentCompletions(view.state).map(shown).slice(0, 8);
  if (!hit) {
    // Diagnose: ask the server directly at the same position.
    const plugin = LSPPlugin.get(view)!;
    plugin.client.sync();
    const raw = await plugin.client.request<unknown, { items?: { label: string }[] } | { label: string }[] | null>("textDocument/completion", {
      textDocument: { uri: plugin.uri }, position: plugin.toPosition(view.state.selection.main.head) });
    const items = Array.isArray(raw) ? raw : raw?.items ?? [];
    log(`diag completion ${label}: status=${completionStatus(view.state)} direct=${items.length} hasLabel=${items.some((i) => i.label === label)} pos=${JSON.stringify(plugin.toPosition(view.state.selection.main.head))} line=${JSON.stringify(view.state.doc.lineAt(view.state.selection.main.head).text)}`);
  }
  closeCompletion(view);
  return { ok: !!hit, labels };
}

const offsetOf = (view: EditorView, needle: string, delta = 0) => {
  const i = view.state.doc.toString().indexOf(needle);
  if (i < 0) throw new Error(`${needle} not found`);
  return i + delta;
};

type Test = (api: Api) => Promise<Omit<TestResult, "id">>;

const tests: Record<string, Test> = {
  "completion-user-macro": async ({ openUri, rootUri }) => {
    const view = await openUri(`${rootUri}chapters/intro.tex`);
    append(view, "\n\\my");
    const r = await completionHas(view, "myvec");
    return { pass: r.ok, detail: `myvec offered=${r.ok} first=${r.labels.join(",")}` };
  },
  "completion-citation-key": async ({ view }) => {
    const v = view()!;
    append(v, "\n\\cite{");
    const r = await completionHas(v, "knuth1984");
    return { pass: r.ok, detail: `knuth1984 offered=${r.ok} first=${r.labels.join(",")}` };
  },
  "completion-label-other-file": async ({ view }) => {
    const v = view()!;
    append(v, "}\n\\ref{");
    const r = await completionHas(v, "eq:energy");
    return { pass: r.ok, detail: `eq:energy (method.tex) offered=${r.ok}` };
  },
  "hover-and-sanitizer": async ({ openUri, rootUri, client }) => {
    const view = await openUri(`${rootUri}chapters/intro.tex`);
    const plugin = LSPPlugin.get(view)!;
    client.sync();
    const res = await client.request<unknown, { contents: unknown } | null>("textDocument/hover", {
      textDocument: { uri: plugin.uri }, position: plugin.toPosition(offsetOf(view, "knuth1984", 2)),
    });
    const html = res ? plugin.docToHTML(res.contents as string) : "";
    const xss = plugin.docToHTML({ kind: "markdown", value: '**b** <img src=x onerror="alert(1)"><script>alert(2)</script> [link](https://example.com)' });
    const clean = !/onerror|<script|href=|<img/i.test(xss);
    return { pass: !!res && html.length > 0 && clean, detail: `hoverChars=${html.length} sanitized=${clean} xssOut=${JSON.stringify(xss).slice(0, 80)}` };
  },
  "definition-cross-file": async ({ openUri, rootUri, currentUri }) => {
    const view = await openUri(`${rootUri}chapters/intro.tex`);
    view.dispatch({ selection: EditorSelection.cursor(offsetOf(view, "sec:method", 3)) });
    {
      const plugin = LSPPlugin.get(view)!;
      plugin.client.sync();
      const raw = await plugin.client.request("textDocument/definition", { textDocument: { uri: plugin.uri }, position: plugin.toPosition(view.state.selection.main.head) });
      log(`diag definition direct=${JSON.stringify(raw).slice(0, 300)}`);
    }
    jumpToDefinition(view);
    const landed = await waitFor(() => currentUri()?.endsWith("chapters/method.tex"));
    await sleep(300);
    return { pass: !!landed, detail: `landedIn=${currentUri()?.split("/").slice(-2).join("/")}` };
  },
  "references-multi-file": async ({ openUri, rootUri, client }) => {
    // The product renders references in its own bottom panel (UX brief §2).
    // lsp-client's in-editor panel can't show references in files that are not
    // open: its workspace mapping throws "Cannot map from a file that's not in
    // the workspace" (M0-02 finding), so only the request itself is validated here.
    const view = await openUri(`${rootUri}chapters/method.tex`);
    const plugin = LSPPlugin.get(view)!;
    client.sync();
    const refs = await client.request<unknown, { uri: string }[] | null>("textDocument/references", {
      textDocument: { uri: plugin.uri }, position: plugin.toPosition(offsetOf(view, "\\label{sec:method}", 9)), context: { includeDeclaration: true } });
    const files = [...new Set((refs ?? []).map((r) => r.uri.slice(rootUri.length)))];
    return { pass: files.includes("chapters/intro.tex") && files.includes("chapters/method.tex"), detail: `locations=${refs?.length ?? 0} files=${files.join(",")}` };
  },
  "diagnostics-published": async ({ openUri, rootUri }) => {
    const view = await openUri(`${rootUri}chapters/intro.tex`);
    append(view, "\n\\ref{sec:does-not-exist}\n\\begin{itemize}\n");
    const n = await waitFor(() => diagnosticCount(view.state) || false, 10000);
    return { pass: !!n, detail: `diagnostics=${diagnosticCount(view.state)}` };
  },
  "policy-blocks-execute-command": async ({ client }) => {
    const out = await client.request("workspace/executeCommand", { command: "texlab.cleanAuxiliary", arguments: [] })
      .then(() => "resolved", (e) => String(e?.message ?? e));
    return { pass: /not allowed/.test(out), detail: out.slice(0, 100) };
  },
  "restart-replays-unsaved-buffer": async ({ openUri, rootUri }) => {
    const view = await openUri(`${rootUri}chapters/intro.tex`);
    append(view, "\n\\newcommand{\\unsavedmacro}{x}\n\\unsa");
    const before = await completionHas(view, "unsavedmacro");
    const gen = await lspKill();
    let status: [string, number, string[]] = ["", 0, []];
    for (let i = 0; i < 100; i++) {
      status = await lspStatus();
      if (status[0] === "Ready" && status[1] > gen) break;
      await sleep(100);
    }
    const after = await completionHas(view, "unsavedmacro");
    return { pass: before.ok && after.ok && status[1] > gen, detail: `before=${before.ok} generation ${gen}->${status[1]} afterRestart=${after.ok}` };
  },
  "completion-latency": async ({ openUri, rootUri, client }) => {
    const view = await openUri(`${rootUri}chapters/intro.tex`);
    append(view, "\n\\my");
    const plugin = LSPPlugin.get(view)!;
    client.sync();
    const samples: number[] = [];
    for (let i = 0; i < 30; i++) {
      const t0 = performance.now();
      await client.request("textDocument/completion", { textDocument: { uri: plugin.uri }, position: plugin.toPosition(view.state.doc.length) });
      samples.push(performance.now() - t0);
    }
    samples.sort((a, b) => a - b);
    const q = (p: number) => samples[Math.min(samples.length - 1, Math.floor(p * samples.length))]!;
    return { pass: q(0.95) <= 500, detail: `n=30 p50=${q(0.5).toFixed(1)}ms p95=${q(0.95).toFixed(1)}ms (IPC→bridge→TexLab→back; NFR-02 ≤500ms)` };
  },
};

export async function runSelfTest(api: Api): Promise<TestResult[]> {
  const out: TestResult[] = [];
  for (const [id, t] of Object.entries(tests)) {
    log(`test start ${id}`);
    try {
      out.push({ id, ...(await t(api)) });
    } catch (e) {
      out.push({ id, pass: false, detail: `threw: ${e instanceof Error ? e.message : String(e)}` });
    }
  }
  return out;
}
