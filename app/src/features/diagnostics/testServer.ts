// Test double for TexLab behind the mock bridge (M3-05 tests): mirrors the
// open documents like the M3-02 tests' server, answers documentSymbol from
// its own copy of the text, and pushes publishDiagnostics like TexLab does
// (without a version by default) after didOpen/didChange.
import { type Handlers, postToChannel } from "@/shared/ipc/mock-bridge";

export const ROOT = "file:///Users/demo/Mi%20Tesis/";

interface Msg {
  id?: number;
  method?: string;
  params?: Record<string, unknown> & {
    textDocument?: { uri: string; version?: number; text?: string };
  };
}
export interface LspDiag {
  range: { start: { line: number; character: number }; end: { line: number; character: number } };
  severity?: number;
  message: string;
  code?: string | number;
}

export interface ServerOptions {
  /** Diagnostics for a document's text, published after each open/change (null: none published). */
  diagnose?: (uri: string, text: string) => LspDiag[] | null;
  /** Tag publishes with the document version (TexLab doesn't). */
  versioned?: boolean;
  /** documentSymbol result for a document's text. */
  symbols?: (text: string, uri: string) => unknown;
  /** Advertise documentSymbolProvider (default true). */
  documentSymbolProvider?: boolean;
}

/** TexLab-like hierarchical DocumentSymbols for \section and \subsection (ranges run to the next heading). */
export function texlabSymbols(text: string): unknown {
  const lines = text.split("\n");
  const heads: { level: number; name: string; line: number }[] = [];
  lines.forEach((l, line) => {
    const m = /^\\(section|subsection)\*?\{([^}]*)\}/.exec(l);
    if (m) heads.push({ level: m[1] === "section" ? 1 : 2, name: m[2] as string, line });
  });
  const last = { line: lines.length - 1, character: (lines.at(-1) ?? "").length };
  const roots: Record<string, unknown>[] = [];
  let parent: { children: unknown[] } | null = null;
  heads.forEach((h, i) => {
    const next = heads.slice(i + 1).find((n) => n.level <= h.level);
    const end = next ? { line: next.line - 1, character: 0 } : last;
    const sym = {
      name: h.name,
      kind: 2,
      deprecated: false,
      range: { start: { line: h.line, character: 0 }, end },
      selectionRange: { start: { line: h.line, character: 0 }, end: { line: h.line, character: 1 } },
      children: [] as unknown[],
    };
    if (h.level === 1 || !parent) {
      roots.push(sym);
      parent = h.level === 1 ? sym : parent;
    } else parent.children.push(sym);
  });
  return roots;
}

/** The same symbols as flat SymbolInformation (TexLab without hierarchical support). */
export function flatSymbols(text: string, uri: string): unknown {
  const out: unknown[] = [];
  const walk = (list: { name: string; kind: number; range: unknown; children: unknown[] }[]) => {
    for (const s of list) {
      out.push({ name: s.name, kind: s.kind, location: { uri, range: s.range } });
      walk(s.children as typeof list);
    }
  };
  walk(texlabSymbols(text) as Parameters<typeof walk>[0]);
  // Servers don't promise any order.
  return out.reverse();
}

export function testServer(opts: ServerOptions = {}) {
  const docs = new Map<string, { text: string; version: number }>();
  const log: Msg[] = [];
  let sink: unknown = null;
  /** While true, publishes wait (the server hasn't checked the latest edit yet). */
  let held = false;
  const waiting = new Map<string, () => void>();
  const send = (v: unknown) => queueMicrotask(() => postToChannel(sink, JSON.stringify(v)));
  const publish = (uri: string, diagnostics: LspDiag[], version?: number) =>
    send({
      jsonrpc: "2.0",
      method: "textDocument/publishDiagnostics",
      params: version === undefined ? { uri, diagnostics } : { uri, version, diagnostics },
    });
  const check = (uri: string) => {
    const run = () => {
      const d = docs.get(uri);
      const diags = d && opts.diagnose?.(uri, d.text);
      if (d && diags) publish(uri, diags, opts.versioned ? d.version : undefined);
    };
    if (held) waiting.set(uri, run);
    else run();
  };
  const offset = (text: string, p: { line: number; character: number }) => {
    const lines = text.split("\n");
    let o = 0;
    for (let i = 0; i < p.line; i++) o += (lines[i]?.length ?? 0) + 1;
    return o + p.character;
  };
  const handlers: Partial<Handlers> = {
    lsp_connect: ({ onMessage }) => {
      sink = onMessage;
      return { rootUri: ROOT };
    },
    lsp_send: ({ message }) => {
      const m = JSON.parse(message) as Msg;
      log.push(m);
      const td = m.params?.textDocument;
      switch (m.method) {
        case "initialize":
          send({
            jsonrpc: "2.0",
            id: m.id,
            result: {
              capabilities: { textDocumentSync: 2, documentSymbolProvider: opts.documentSymbolProvider ?? true },
            },
          });
          break;
        case "textDocument/didOpen":
          if (td) {
            docs.set(td.uri, { text: td.text ?? "", version: td.version ?? 0 });
            check(td.uri);
          }
          break;
        case "textDocument/didChange": {
          const d = td && docs.get(td.uri);
          if (!d || !td) break;
          const changes = m.params?.contentChanges as {
            text: string;
            range?: { start: { line: number; character: number }; end: { line: number; character: number } };
          }[];
          for (const c of changes) {
            d.text = c.range
              ? d.text.slice(0, offset(d.text, c.range.start)) + c.text + d.text.slice(offset(d.text, c.range.end))
              : c.text;
          }
          d.version = td.version ?? d.version;
          check(td.uri);
          break;
        }
        case "textDocument/didClose":
          if (td) docs.delete(td.uri);
          break;
        case "textDocument/documentSymbol": {
          const d = td && docs.get(td.uri);
          send({ jsonrpc: "2.0", id: m.id, result: d && opts.symbols ? opts.symbols(d.text, td.uri) : null });
          break;
        }
        default:
          if (m.id !== undefined) send({ jsonrpc: "2.0", id: m.id, result: null });
      }
      return null;
    },
  };
  return {
    docs,
    log,
    handlers,
    publish,
    hold() {
      held = true;
    },
    /** Lets the held publishes through. */
    release() {
      held = false;
      for (const run of waiting.values()) run();
      waiting.clear();
    },
  };
}
