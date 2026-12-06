import { EditorView } from "@codemirror/view";
import { act, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useEditor } from "@/features/editor/editorStore";
import { getBuffer, recoverText } from "@/features/editor/registry";
import { closeProject } from "@/features/workspace/closeFlow";
import { type Handlers, postToChannel } from "@/shared/ipc/mock-bridge";
import { renderWorkspace } from "@/test-utils";
import { lspConnection } from "./client";
import { languageOf, toPath, toUri } from "./uri";

const ROOT = "file:///Users/demo/Mi%20Tesis/";

interface Msg {
  id?: number;
  method?: string;
  params?: Record<string, unknown> & {
    textDocument?: { uri: string; version?: number; text?: string; languageId?: string };
  };
}

/** Plays TexLab: keeps every open document by applying didOpen/didChange/didClose. */
function mirrorServer(sync: 1 | 2 = 2) {
  const docs = new Map<string, { text: string; version: number }>();
  const log: Msg[] = [];
  let sink: unknown = null;
  const send = (v: unknown) => queueMicrotask(() => postToChannel(sink, JSON.stringify(v)));
  const offset = (text: string, p: { line: number; character: number }) => {
    const lines = text.split("\n");
    let o = 0;
    for (let i = 0; i < p.line; i++) o += (lines[i]?.length ?? 0) + 1;
    return o + p.character; // JS strings are UTF-16: characters are code units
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
          send({ jsonrpc: "2.0", id: m.id, result: { capabilities: { textDocumentSync: sync } } });
          break;
        case "textDocument/didOpen":
          if (td) docs.set(td.uri, { text: td.text ?? "", version: td.version ?? 0 });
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
          break;
        }
        case "textDocument/didClose":
          if (td) docs.delete(td.uri);
          break;
        default:
          if (m.id !== undefined) send({ jsonrpc: "2.0", id: m.id, result: null });
      }
      return null;
    },
  };
  return { docs, log, handlers, request: (v: unknown) => send(v) };
}

const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const type = (text: string, at?: number) =>
  act(() => {
    const v = view();
    v.dispatch({ changes: { from: at ?? v.state.doc.length, insert: text }, userEvent: "input.type" });
  });
const openFile = async (path: string) => {
  await act(async () => {
    await useEditor.getState().open(path);
  });
  await screen.findByRole("tab", {
    name: new RegExp(path.slice(path.lastIndexOf("/") + 1).replace(".", "\\.")),
    selected: true,
  });
};
const uri = (path: string) => toUri(ROOT, path);
const docOf = (path: string) => getBuffer(path)?.state.doc.toString();
const connected = () => waitFor(() => expect(lspConnection()).not.toBeNull());

describe("URIs and languages (M3-02)", () => {
  it("percent-encodes spaces and Unicode and round-trips, refusing anything outside the root", () => {
    expect(toUri(ROOT, "capítulos/método.tex")).toBe(`${ROOT}cap%C3%ADtulos/m%C3%A9todo.tex`);
    expect(toUri(ROOT, "a b#c?.tex")).toBe(`${ROOT}a%20b%23c%3F.tex`);
    expect(toPath(ROOT, `${ROOT}cap%C3%ADtulos/m%C3%A9todo.tex`)).toBe("capítulos/método.tex");
    expect(toPath(ROOT, toUri(ROOT, "a b#c?.tex"))).toBe("a b#c?.tex");
    expect(toPath(ROOT, "file:///Users/demo/otro/x.tex")).toBeNull();
    expect(toPath(ROOT, `${ROOT}../x.tex`)).toBeNull();
    // The URL parser normalizes encoded dot segments before the check.
    expect(toPath(ROOT, `${ROOT}a/%2E%2E/x.tex`)).toBe("x.tex");
    expect(toPath(ROOT, `${ROOT}%2E%2E/x.tex`)).toBeNull();
    expect(toPath(ROOT, "untitled:1")).toBeNull();
    const win = "file:///C:/Users/me/T%C3%A9sis/";
    expect(toUri(win, "main.tex")).toBe("file:///C:/Users/me/T%C3%A9sis/main.tex");
    expect(toPath(win, "file:///C:/Users/me/T%C3%A9sis/sub/main.tex")).toBe("sub/main.tex");
    expect([languageOf("a.tex"), languageOf("refs.BIB"), languageOf("x.sty"), languageOf("notes.txt")]).toEqual([
      "latex",
      "bibtex",
      "latex",
      null,
    ]);
  });
});

describe("Document synchronization (M3-02)", () => {
  it("opens buffers with their text and keeps the server copy exact with incremental changes", async () => {
    const server = mirrorServer(2);
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    await waitFor(() => expect(server.docs.get(uri("main.tex"))?.text).toBe(docOf("main.tex")));
    // Past 1 KiB the client sends ranges instead of the whole text.
    type(`% ${"relleno ".repeat(200)}\n`);
    await waitFor(() => expect(server.docs.get(uri("main.tex"))?.text).toBe(docOf("main.tex")));
    type("% fin\n");
    type("% inicio ", 0);
    await waitFor(() => expect(server.docs.get(uri("main.tex"))?.text).toBe(docOf("main.tex")));
    const last = server.log.filter((m) => m.method === "textDocument/didChange").at(-1);
    const ranges = (last?.params?.contentChanges ?? []) as { range?: unknown }[];
    expect(ranges.length > 0 && ranges.every((c) => c.range)).toBe(true);
    const versions = server.log
      .filter((m) => m.params?.textDocument?.uri === uri("main.tex"))
      .map((m) => m.params?.textDocument?.version ?? 0);
    expect(versions).toEqual([...versions].sort((a, b) => a - b));
  });

  it("sends whole texts when the server only supports full sync", async () => {
    const server = mirrorServer(1);
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    type("x", 3);
    await waitFor(() => expect(server.docs.get(uri("main.tex"))?.text).toBe(docOf("main.tex")));
    const last = server.log.filter((m) => m.method === "textDocument/didChange").at(-1);
    const whole = (last?.params?.contentChanges ?? []) as { range?: unknown }[];
    expect(whole).toHaveLength(1);
    expect(whole[0]?.range).toBeUndefined();
  });

  it("hidden buffers and tab switches before a sync keep every copy exact (Unicode, emoji)", async () => {
    const server = mirrorServer(2);
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    type("Año 👩‍🔬 ñ\n", 0);
    await openFile("refs.bib"); // switch before the sync delay
    type("% bib 😀\n", 0);
    // An edit to the hidden main.tex (as a watcher reload or a recovery would make).
    act(() => recoverText("main.tex", `${docOf("main.tex")}% oculto ✓\n`));
    await openFile("main.tex");
    type("tras 👩‍🔬", 4);
    await waitFor(() => {
      expect(server.docs.get(uri("main.tex"))?.text).toBe(docOf("main.tex"));
      expect(server.docs.get(uri("refs.bib"))?.text).toBe(docOf("refs.bib"));
    });
    expect(docOf("main.tex")).toMatch(/% oculto ✓\n$/);
  });

  it("uses percent-encoded URIs for Unicode paths, and close/reopen is a new version", async () => {
    const server = mirrorServer(2);
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("capítulos/método.tex");
    const u = `${ROOT}cap%C3%ADtulos/m%C3%A9todo.tex`;
    await waitFor(() => expect(server.docs.has(u)).toBe(true));
    const first = server.docs.get(u)?.version ?? 0;
    act(() => {
      useEditor.getState().close("capítulos/método.tex");
    });
    await waitFor(() => expect(server.docs.has(u)).toBe(false));
    await openFile("capítulos/método.tex");
    await waitFor(() => expect(server.docs.get(u)?.version).toBeGreaterThan(first));
    // Files the server doesn't handle are not sent.
    expect(server.log.some((m) => m.params?.textDocument?.uri?.endsWith(".png"))).toBe(false);
  });

  it("never applies edits proposed by the server", async () => {
    const server = mirrorServer(2);
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    const before = docOf("main.tex");
    const range = { start: { line: 0, character: 0 }, end: { line: 0, character: 1 } };
    server.request({
      jsonrpc: "2.0",
      id: 77,
      method: "workspace/applyEdit",
      params: { edit: { changes: { [uri("main.tex")]: [{ range, newText: "HACK" }] } } },
    });
    lspConnection()?.workspace.updateFile(uri("main.tex"), { changes: { from: 0, insert: "HACK" } });
    await new Promise((r) => setTimeout(r, 50));
    expect(docOf("main.tex")).toBe(before);
  });

  it("closing the Project disconnects the client and stops sending", async () => {
    const server = mirrorServer(2);
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    await act(async () => {
      await closeProject();
    });
    expect(lspConnection()).toBeNull();
    const n = server.log.length;
    await new Promise((r) => setTimeout(r, 400));
    expect(server.log.length).toBe(n);
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
  });
});
