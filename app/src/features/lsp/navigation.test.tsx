import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { beforeEach, describe, expect, it } from "vitest";
import { useEditor } from "@/features/editor/editorStore";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { type Handlers, postToChannel } from "@/shared/ipc/mock-bridge";
import { renderWorkspace } from "@/test-utils";
import { lspConnection } from "./client";
import { clearHistory, displayUri, historyKey, normalizeLocations, useNavHistory, useNavNotice } from "./navigation";
import { clearReferences } from "./references";
import { sanitize } from "./sanitize";
import { toUri } from "./uri";

// jsdom has no layout: CodeMirror measures text when it scrolls a position into view.
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
Range.prototype.getBoundingClientRect ??= () => new DOMRect();

// The mock Project (mock-bridge.ts): main.tex line 4 is "\cite{knuth1984}", refs.bib line 0 is
// "@book{knuth1984,", capítulos/intro.tex line 0 is "\section{Introducción}".
const ROOT = "file:///Users/demo/Demo/";
const uri = (path: string) => toUri(ROOT, path);
const range = (line: number, from: number, to: number) => ({
  start: { line, character: from },
  end: { line, character: to },
});

interface Msg {
  id?: number;
  method?: string;
  params?: { textDocument?: { uri: string }; position?: { line: number; character: number } };
}
type Answer = (m: Msg) => unknown;

/** Plays TexLab with scripted answers to hover / definition / references. */
function scriptedServer(answers: Record<string, Answer>, capabilities?: Record<string, unknown>) {
  const log: Msg[] = [];
  let sink: unknown = null;
  const send = (v: unknown) => queueMicrotask(() => postToChannel(sink, JSON.stringify(v)));
  const handlers: Partial<Handlers> = {
    lsp_connect: ({ onMessage }) => {
      sink = onMessage;
      return { rootUri: ROOT };
    },
    lsp_send: ({ message }) => {
      const m = JSON.parse(message) as Msg;
      log.push(m);
      if (m.id === undefined || !m.method) return null;
      const caps = capabilities ?? {
        textDocumentSync: 2,
        hoverProvider: true,
        definitionProvider: true,
        referencesProvider: true,
      };
      const result = m.method === "initialize" ? { capabilities: caps } : (answers[m.method]?.(m) ?? null);
      send({ jsonrpc: "2.0", id: m.id, result });
      return null;
    },
  };
  return { log, handlers, requests: (method: string) => log.filter((m) => m.method === method) };
}

const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const connected = () => waitFor(() => expect(lspConnection()?.client.serverCapabilities).toBeTruthy());
const openFile = async (path: string) => {
  await act(async () => {
    await useEditor.getState().open(path);
  });
  await waitFor(() => expect(view().state.doc.toString().length).toBeGreaterThan(0));
  await screen.findByRole("textbox", { name: `Editor: ${path}` });
  // The pane restores the tab's scroll and focus a frame after showing it.
  await act(() => new Promise((r) => requestAnimationFrame(() => r(null))));
};
/** Puts the cursor on `line` (0-based) at `character`. */
const cursorAt = (line: number, character: number) =>
  act(() => {
    const v = view();
    v.focus();
    v.dispatch({ selection: { anchor: v.state.doc.line(line + 1).from + character } });
  });
const cursor = () => {
  const v = view();
  const head = v.state.selection.main.head;
  const line = v.state.doc.lineAt(head);
  return { line: line.number - 1, character: head - line.from };
};
const activePath = () => useEditor.getState().active;
const key = (target: Element, init: KeyboardEventInit & { keyCode?: number }) =>
  act(() => {
    fireEvent.keyDown(target, init);
  });
const F12 = { key: "F12", code: "F12", keyCode: 123 };
const back = { key: "[", code: "BracketLeft", ctrlKey: true, keyCode: 219 };
const forward = { key: "]", code: "BracketRight", ctrlKey: true, keyCode: 221 };

beforeEach(() => {
  clearHistory();
  clearReferences();
  useNavNotice.setState({ notice: null });
});

describe("Locations (M3-04)", () => {
  it("normalizes Location, Location[] and LocationLink[], dropping malformed entries", () => {
    const r = range(1, 2, 3);
    expect(normalizeLocations(null)).toEqual([]);
    expect(normalizeLocations({ uri: "file:///a.tex", range: r })).toEqual([{ uri: "file:///a.tex", range: r }]);
    expect(
      normalizeLocations([
        { targetUri: "file:///b.tex", targetRange: range(0, 0, 9), targetSelectionRange: r },
        { targetUri: "file:///c.tex", targetRange: r },
        { uri: "file:///bad.tex", range: { start: { line: -1, character: 0 }, end: { line: 0, character: 0 } } },
        { uri: 42 },
        "junk",
      ]),
    ).toEqual([
      { uri: "file:///b.tex", range: r },
      { uri: "file:///c.tex", range: r },
    ]);
    expect(displayUri("file:///Users/demo/otro/a%20b.tex")).toBe("/Users/demo/otro/a b.tex");
    expect(displayUri("file:///C:/Tesis/x.tex")).toBe("C:/Tesis/x.tex");
    expect(displayUri("untitled:1")).toBe("untitled:1");
  });

  it("maps back/forward keys: Mod+[ / Mod+] and Alt+←/→ outside macOS", () => {
    const k = (init: KeyboardEventInit) => historyKey(new KeyboardEvent("keydown", init));
    expect(k({ key: "[", ctrlKey: true })).toBe("back");
    expect(k({ key: "]", ctrlKey: true })).toBe("forward");
    expect(k({ key: "ArrowLeft", altKey: true })).toBe("back");
    expect(k({ key: "ArrowRight", altKey: true })).toBe("forward");
    expect(k({ key: "[", ctrlKey: true, shiftKey: true })).toBeNull();
    expect(k({ key: "[" })).toBeNull();
  });
});

describe("Sanitizer (M3-04)", () => {
  it("keeps inert markup only", () => {
    const out = sanitize(
      '<p onclick="x()">a <strong>b</strong> <a href="https://evil.example" target="_blank">l</a></p><script>alert(1)</script><img src="x" onerror="alert(2)"><span style="color:red" class="k">s</span><form><input></form>',
    );
    expect(out).toBe('<p>a <strong>b</strong> <a>l</a></p><span class="k">s</span>');
  });
});

describe("Hover (M3-04)", () => {
  const showHover = () => {
    const c = view().contentDOM;
    fireEvent.keyDown(c, { key: "k", code: "KeyK", ctrlKey: true, keyCode: 75 });
    fireEvent.keyDown(c, { key: "i", code: "KeyI", ctrlKey: true, keyCode: 73 });
  };

  it("shows TexLab's Markdown sanitized, at the cursor, without taking the focus (Ctrl+K Ctrl+I)", async () => {
    const server = scriptedServer({
      "textDocument/hover": () => ({
        contents: {
          kind: "markdown",
          value:
            '**knuth1984** — *The TeXbook*\n\n<script>alert(1)</script><img src="x" onerror="alert(2)">\n\n[sitio](https://evil.example) <span style="color:red" onmouseover="x()">rojo</span>',
        },
        range: range(4, 6, 15),
      }),
    });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    cursorAt(4, 8);
    act(showHover);
    const tip = await screen.findByRole("tooltip");
    expect(server.requests("textDocument/hover")[0]?.params?.position).toEqual({ line: 4, character: 8 });
    expect(within(tip).getByText("knuth1984").tagName).toBe("STRONG");
    expect(tip).toHaveTextContent("The TeXbook");
    expect(tip.querySelector("script, img, [onerror], [onmouseover], [style], [href]")).toBeNull();
    expect(within(tip).getByText("sitio").tagName).toBe("A");
    expect(tip).toHaveTextContent("rojo");
    // Described by the tooltip; the focus stays in the editor.
    expect(view().contentDOM).toHaveAttribute("aria-describedby", tip.id);
    expect(document.activeElement).toBe(view().contentDOM);
    // Escape closes it.
    await key(view().contentDOM, { key: "Escape", code: "Escape", keyCode: 27 });
    await waitFor(() => expect(screen.queryByRole("tooltip")).not.toBeInTheDocument());
  });

  it("shows plain text as text and code as code", async () => {
    const server = scriptedServer({
      "textDocument/hover": () => ({
        contents: [
          { language: "latex", value: "\\cite{<b>x</b>}" },
          { kind: "plaintext", value: "<i>no</i>" },
        ],
      }),
    });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    cursorAt(4, 8);
    act(showHover);
    const tip = await screen.findByRole("tooltip");
    expect(tip).toHaveTextContent("\\cite{<b>x</b>}");
    expect(tip).toHaveTextContent("<i>no</i>");
    expect(tip.querySelector("b, i")).toBeNull();
    expect(tip.querySelector("pre code")).not.toBeNull();
  });

  it("invents nothing: no tooltip for null, empty or fully stripped content", async () => {
    const answers: unknown[] = [
      null,
      { contents: "" },
      { contents: [] },
      { contents: { kind: "markdown", value: "<img src=x>" } },
    ];
    let i = 0;
    const server = scriptedServer({ "textDocument/hover": () => answers[i++] });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    for (let n = 0; n < answers.length; n++) {
      cursorAt(4, 7 + n);
      act(showHover);
      await waitFor(() => expect(server.requests("textDocument/hover")).toHaveLength(n + 1));
      await new Promise((r) => setTimeout(r, 20));
      expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
    }
  });

  it("never asks without the negotiated capability", async () => {
    const server = scriptedServer({ "textDocument/hover": () => ({ contents: "x" }) }, { textDocumentSync: 2 });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    cursorAt(4, 8);
    act(showHover);
    await new Promise((r) => setTimeout(r, 30));
    expect(server.requests("textDocument/hover")).toHaveLength(0);
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
  });
});

describe("Definition and history (M3-04)", () => {
  it("F12 from \\ref to a \\label in another file, then back and forward with the keyboard", async () => {
    const server = scriptedServer({
      // A LocationLink (normalized by the client too).
      "textDocument/definition": (m) =>
        m.params?.textDocument?.uri === uri("main.tex")
          ? [
              {
                targetUri: uri("capítulos/intro.tex"),
                targetRange: range(0, 0, 22),
                targetSelectionRange: range(0, 9, 21),
              },
            ]
          : null,
    });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    // "\ref{sec:intro}" typed on a new line 6.
    act(() => {
      const v = view();
      v.dispatch({ changes: { from: v.state.doc.length, insert: "\\ref{sec:intro}\n" }, userEvent: "input.type" });
    });
    cursorAt(6, 7);
    await key(view().contentDOM, F12);
    await waitFor(() => expect(activePath()).toBe("capítulos/intro.tex"));
    await waitFor(() => expect(cursor()).toEqual({ line: 0, character: 9 }));
    // The server saw the edit before the request.
    expect(server.requests("textDocument/definition")[0]?.params?.position).toEqual({ line: 6, character: 7 });
    expect(useNavHistory.getState().back).toHaveLength(1);

    await key(view().contentDOM, back);
    await waitFor(() => expect(activePath()).toBe("main.tex"));
    await waitFor(() => expect(cursor()).toEqual({ line: 6, character: 7 }));
    expect(view().state.doc.toString()).toContain("\\ref{sec:intro}");

    // Forward works from anywhere in the Workspace, not only the editor.
    await key(document.body, forward);
    await waitFor(() => expect(activePath()).toBe("capítulos/intro.tex"));
    await waitFor(() => expect(cursor()).toEqual({ line: 0, character: 9 }));
    // Alt+← is back too (Windows/Linux).
    await key(view().contentDOM, { key: "ArrowLeft", code: "ArrowLeft", altKey: true, keyCode: 37 });
    await waitFor(() => expect(activePath()).toBe("main.tex"));
    expect(useNavHistory.getState()).toMatchObject({ back: [], forward: [{ path: "capítulos/intro.tex" }] });
  });

  it("Ctrl+[ doesn't indent: it is the history key", async () => {
    const server = scriptedServer({});
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    const before = view().state.doc.toString();
    cursorAt(4, 2);
    await key(view().contentDOM, { key: "]", code: "BracketRight", ctrlKey: true, keyCode: 221 });
    expect(view().state.doc.toString()).toBe(before);
  });

  it.each([
    ["\\input{/abs}", "file:///abs/capitulo.tex", "/abs/capitulo.tex"],
    ["\\input{../outside}", `${ROOT}../outside/capitulo.tex`, "/Users/demo/outside/capitulo.tex"],
    ["an unmappable URI", "untitled:capitulo", "untitled:capitulo"],
  ])("blocks a definition outside the Project (%s) and shows its path as text", async (_name, target, shown) => {
    const server = scriptedServer({ "textDocument/definition": () => ({ uri: target, range: range(0, 0, 1) }) });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    cursorAt(3, 9);
    await key(view().contentDOM, F12);
    expect(await screen.findByText("The definition is outside the Project Folder and can't be opened:")).toBeVisible();
    const path = screen.getByText(shown);
    expect(path.tagName).toBe("CODE");
    expect(path.closest("a, button")).toBeNull();
    expect(useEditor.getState().tabs).toEqual(["main.tex"]);
    expect(useNavHistory.getState().back).toEqual([]);
  });

  it("says so when there is no definition, and asks nothing without the capability", async () => {
    const server = scriptedServer({ "textDocument/definition": () => [] });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    cursorAt(0, 3);
    await key(view().contentDOM, F12);
    expect(await screen.findByText("No definition found.")).toBeVisible();
    expect(activePath()).toBe("main.tex");
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByText("No definition found.")).not.toBeInTheDocument();
  });

  it("the editor's context menu offers definition, references and history", async () => {
    const server = scriptedServer({
      "textDocument/definition": () => ({ uri: uri("refs.bib"), range: range(0, 6, 15) }),
    });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    cursorAt(4, 8);
    fireEvent.contextMenu(view().dom);
    const menu = await screen.findByRole("menu", { name: "Code navigation" });
    expect(within(menu).getByRole("menuitem", { name: /Go back/ })).toHaveAttribute("data-disabled");
    fireEvent.click(within(menu).getByRole("menuitem", { name: /Go to definition/ }));
    await waitFor(() => expect(activePath()).toBe("refs.bib"));
    await waitFor(() => expect(cursor()).toEqual({ line: 0, character: 6 }));
    fireEvent.contextMenu(view().dom);
    const again = await screen.findByRole("menu", { name: "Code navigation" });
    fireEvent.click(within(again).getByRole("menuitem", { name: /Go back/ }));
    await waitFor(() => expect(activePath()).toBe("main.tex"));
  });
});

describe("References (M3-04)", () => {
  const answer = () => [
    { uri: uri("refs.bib"), range: range(0, 6, 15) }, // not open: read from disk
    { uri: "file:///Users/demo/otro/externo.tex", range: range(2, 0, 9) },
    { uri: uri("main.tex"), range: range(4, 6, 15) },
    { uri: uri("main.tex"), range: range(4, 6, 15) }, // duplicates are listed once
  ];

  it("lists references across files (unopened ones too) and navigates them with the keyboard only", async () => {
    const server = scriptedServer({ "textDocument/references": answer });
    await renderWorkspace({ handlers: server.handlers });
    useWorkspaceUi.setState({ bottomVisible: false });
    await connected();
    await openFile("main.tex");
    cursorAt(4, 8);
    await key(view().contentDOM, { key: "F12", code: "F12", shiftKey: true, keyCode: 123 });

    // The bottom panel opens on References and the focus moves to the results.
    const list = await screen.findByRole("listbox", { name: "References" });
    await waitFor(() => expect(document.activeElement).toBe(list));
    expect(screen.getByRole("tab", { name: "References", selected: true })).toBeVisible();
    expect(server.requests("textDocument/references")[0]?.params).toMatchObject({
      position: { line: 4, character: 8 },
      context: { includeDeclaration: true },
    });
    expect(screen.getByText("3 reference(s) to “knuth1984” in 3 file(s)")).toBeVisible();
    const groups = within(list).getAllByRole("group");
    expect(
      groups.map(
        (g) =>
          g.getAttribute("aria-labelledby") &&
          document.getElementById(g.getAttribute("aria-labelledby") as string)?.textContent,
      ),
    ).toEqual(["main.tex1", "refs.bib1", "/Users/demo/otro/externo.tex1outside the Project, can't be opened"]);
    const options = within(list).getAllByRole("option");
    expect(options.map((o) => o.textContent)).toEqual([
      "Line 55\\cite{knuth1984}",
      "Line 11@book{knuth1984,",
      "Line 33(line text unavailable)",
    ]);
    expect(options[1]?.querySelector("mark")).toHaveTextContent("knuth1984");
    expect(options[2]).toHaveAttribute("aria-disabled", "true");
    expect(list).toHaveAttribute("aria-activedescendant", options[0]?.id);

    // ↓ then Enter opens the unopened file at the reference and records it in the history.
    await key(list, { key: "ArrowDown" });
    expect(list).toHaveAttribute("aria-activedescendant", options[1]?.id);
    expect(options[1]).toHaveAttribute("aria-selected", "true");
    await key(list, { key: "Enter" });
    await waitFor(() => expect(activePath()).toBe("refs.bib"));
    await waitFor(() => expect(cursor()).toEqual({ line: 0, character: 6 }));
    await waitFor(() => expect(document.activeElement).toBe(view().contentDOM));

    // Back to where the search started.
    await key(view().contentDOM, back);
    await waitFor(() => expect(activePath()).toBe("main.tex"));
    await waitFor(() => expect(cursor()).toEqual({ line: 4, character: 8 }));

    // The external entry is reachable but not navigable: it only explains why.
    const list2 = screen.getByRole("listbox", { name: "References" });
    list2.focus();
    await key(list2, { key: "End" });
    await key(list2, { key: "Enter" });
    expect(await screen.findByText("This reference is outside the Project Folder and can't be opened:")).toBeVisible();
    expect(useEditor.getState().tabs).toEqual(["main.tex", "refs.bib"]);
    // Escape returns to the editor.
    await key(list2, { key: "Escape" });
    expect(document.activeElement).toBe(view().contentDOM);
  });

  it("a click on a reference jumps too", async () => {
    const server = scriptedServer({ "textDocument/references": answer });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    cursorAt(4, 8);
    await key(view().contentDOM, { key: "F12", code: "F12", shiftKey: true, keyCode: 123 });
    const list = await screen.findByRole("listbox", { name: "References" });
    fireEvent.click(within(list).getByText("@book{", { exact: false }));
    await waitFor(() => expect(activePath()).toBe("refs.bib"));
  });

  it("no results is a neutral message, the focus stays in the editor; the panel passes axe", async () => {
    let result: unknown = [];
    const server = scriptedServer({ "textDocument/references": () => result });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    cursorAt(0, 3);
    await key(view().contentDOM, { key: "F12", code: "F12", shiftKey: true, keyCode: 123 });
    expect(await screen.findByText("No references found.")).toBeVisible();
    expect(document.activeElement).toBe(view().contentDOM);
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();

    result = answer();
    cursorAt(4, 8);
    await key(view().contentDOM, { key: "F12", code: "F12", shiftKey: true, keyCode: 123 });
    await screen.findByRole("listbox", { name: "References" });
    // The bottom panel only (the editor's tab strip is out of scope here).
    const r = await axe.run(screen.getByRole("region", { name: "Bottom panel" }), {
      rules: { "color-contrast": { enabled: false } },
    });
    expect(r.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`)).toEqual([]);
  });
});
