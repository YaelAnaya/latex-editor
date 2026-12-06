// biome-ignore-all lint/suspicious/noTemplateCurlyInString: LSP snippet syntax (`${1:x}`) in plain strings.
import { acceptCompletion, completionStatus, currentCompletions, startCompletion } from "@codemirror/autocomplete";
import { undo } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { act, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useEditor } from "@/features/editor/editorStore";
import { type Handlers, postToChannel } from "@/shared/ipc/mock-bridge";
import { renderWorkspace } from "@/test-utils";
import { lspConnection } from "./client";
import { guardCompletion, guardItem, MAX_INSERT, MAX_ITEMS, snippetToPlain } from "./completion";
import { argCount, userMacroArgs } from "./latexArgs";
import { sanitize } from "./sanitize";

const ROOT = "file:///Users/demo/Demo/";
const r0 = (line: number, a: number, b = a) => ({ start: { line, character: a }, end: { line, character: b } });

describe("completion guard (M3-03)", () => {
  it("drops items whose extra edits overlap the main edit or each other; touching is fine", () => {
    const main = { range: r0(5, 2, 5), newText: "\\myvec" };
    expect(
      guardItem({ label: "a", textEdit: main, additionalTextEdits: [{ range: r0(5, 4, 6), newText: "x" }] }),
    ).toBeNull();
    expect(
      guardItem({
        label: "b",
        additionalTextEdits: [
          { range: r0(0, 0, 3), newText: "x" },
          { range: r0(0, 2, 4), newText: "y" },
        ],
      }),
    ).toBeNull();
    expect(
      guardItem({ label: "c", textEdit: main, additionalTextEdits: [{ range: r0(5, 5, 5), newText: "}" }] }),
    ).not.toBeNull();
    expect(guardItem({ label: "d", textEdit: { range: r0(2, 5, 1), newText: "x" } })).toBeNull(); // reversed
    expect(guardItem({ label: "e", additionalTextEdits: [{ range: r0(-1, 0), newText: "x" }] })).toBeNull();
  });

  it("enforces size limits, strips commands and caps the list (marked incomplete)", () => {
    expect(guardItem({ label: "big", insertText: "x".repeat(MAX_INSERT + 1) })).toBeNull();
    expect(guardItem({ label: "cmd", command: { command: "texlab.cleanAuxiliary" } })).toEqual({ label: "cmd" });
    const many = { isIncomplete: false, items: Array.from({ length: MAX_ITEMS + 10 }, (_, i) => ({ label: `x${i}` })) };
    const out = guardCompletion(many) as { isIncomplete: boolean; items: unknown[] };
    expect([out.items.length, out.isIncomplete]).toEqual([MAX_ITEMS, true]);
    expect(guardCompletion([{ label: "a" }])).toEqual({ items: [{ label: "a" }], isIncomplete: false });
    expect(guardCompletion(null)).toBeNull();
  });

  it("a snippet that also needs extra edits becomes plain text (so all edits apply together)", () => {
    expect(snippetToPlain("\\begin{${1:itemize}}\n\t\\item $0\n\\end{${1:itemize}}")).toBe(
      "\\begin{itemize}\n\t\\item \n\\end{itemize}",
    );
    expect(snippetToPlain("${1:a ${2:b}} \\$x ${3|one,two|}")).toBe("a b $x one");
    const it = guardItem({
      label: "env",
      insertTextFormat: 2,
      insertText: "\\begin{${1:x}}$0",
      additionalTextEdits: [{ range: r0(0, 0), newText: "\\usepackage{y}\n" }],
    });
    expect(it).toMatchObject({ insertText: "\\begin{x}", insertTextFormat: 1 });
  });

  it("knows which commands take braces, including user macros from their definitions", () => {
    const user = userMacroArgs(
      [
        "\\newcommand{\\myvec}[1]{\\mathbf{#1}}",
        "\\newcommand\\pair[2]{(#1,#2)}",
        "\\renewcommand{\\vec}{\\overrightarrow}",
        "\\NewDocumentCommand{\\norm}{O{2} m}{\\|#2\\|_{#1}}",
        "% \\newcommand{\\commented}[3]{}",
        "\\newcommand{\\projectname}{Editor}",
      ].join("\n"),
    );
    expect(Object.fromEntries(user)).toEqual({ myvec: 1, pair: 2, vec: 0, norm: 1, projectname: 0 });
    expect([argCount("section", user), argCount("section*", user), argCount("frac", user)]).toEqual([1, 1, 2]);
    expect([
      argCount("maketitle", user),
      argCount("item", user),
      argCount("vec", user),
      argCount("pair", user),
    ]).toEqual([0, 0, 0, 2]);
  });

  it("sanitizes documentation HTML", () => {
    const html = sanitize(
      '<p>ok <a href="https://evil" onclick="x()">link</a></p><img src=x onerror=alert(1)><script>alert(2)</script><b style="color:red">b</b>',
    );
    expect(html).toBe("<p>ok <a>link</a></p><b>b</b>");
  });
});

/** A TexLab stand-in: answers completion with scripted items (optionally late). */
function completionServer(items: unknown[] | (() => unknown[])) {
  let sink: unknown = null;
  const pending: (() => void)[] = [];
  const state = { hold: false, requests: 0 };
  const send = (v: unknown) => queueMicrotask(() => postToChannel(sink, JSON.stringify(v)));
  const handlers: Partial<Handlers> = {
    lsp_connect: ({ onMessage }) => {
      sink = onMessage;
      return { rootUri: ROOT };
    },
    lsp_send: ({ message }) => {
      const m = JSON.parse(message) as { id?: number; method?: string };
      if (m.id === undefined) return null;
      if (m.method === "initialize")
        send({
          jsonrpc: "2.0",
          id: m.id,
          result: { capabilities: { textDocumentSync: 2, completionProvider: { triggerCharacters: ["\\", "{"] } } },
        });
      else if (m.method === "textDocument/completion") {
        state.requests += 1;
        const reply = () => {
          send({
            jsonrpc: "2.0",
            id: m.id,
            result: { isIncomplete: false, items: typeof items === "function" ? items() : items },
          });
        };
        if (state.hold) pending.push(reply);
        else reply();
      } else send({ jsonrpc: "2.0", id: m.id, result: null });
      return null;
    },
  };
  return {
    handlers,
    state,
    release: () => {
      for (const f of pending.splice(0)) f();
    },
  };
}

const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const atEnd = (text: string) =>
  act(() => {
    const v = view();
    v.dispatch({
      changes: { from: v.state.doc.length, insert: text },
      selection: { anchor: v.state.doc.length + text.length },
    });
  });
const labels = () => currentCompletions(view().state).map((c) => c.displayLabel ?? c.label);
/** Moves the selection to `label` with the keyboard and accepts it. */
const accept = (label: string) => {
  const index = labels().indexOf(label);
  expect(index).toBeGreaterThanOrEqual(0);
  act(() => {
    for (let i = 0; i < index; i++) view().contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown" }));
  });
  act(() => {
    acceptCompletion(view());
  });
};

async function openMain(handlers: Partial<Handlers>) {
  await renderWorkspace({ handlers });
  await waitFor(() => expect(lspConnection()).not.toBeNull());
  await act(async () => {
    await useEditor.getState().open("main.tex");
  });
  await screen.findByRole("tab", { name: /main\.tex/, selected: true });
}

async function complete() {
  act(() => {
    startCompletion(view());
  });
  await waitFor(() => expect(completionStatus(view().state)).toBe("active"));
  // CodeMirror ignores an accept right after the list opens (interactionDelay).
  await act(() => new Promise((r) => setTimeout(r, 100)));
}

describe("completion in the editor (M3-03)", () => {
  it("commands with arguments get their braces with the cursor inside; Tab accepts; others stay bare", async () => {
    const server = completionServer([
      { label: "section", textEdit: undefined, insertText: "section" },
      { label: "maketitle", insertText: "maketitle" },
    ]);
    await openMain(server.handlers);
    atEnd("\n\\se");
    await complete();
    act(() => {
      view().contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    });
    expect(view().state.doc.toString()).toMatch(/\n\\section\{\}$/);
    expect(view().state.selection.main.head).toBe(view().state.doc.length - 1);
    atEnd("\n\\ma");
    await complete();
    accept("maketitle");
    expect(view().state.doc.toString()).toMatch(/\n\\maketitle$/);
  });

  it("an argument that has completions (\\cite, \\include…) opens them right away; braces already there are kept", async () => {
    const server = completionServer(() => {
      const pos = view().state.selection.main.head;
      // Inside the braces: citation keys; after a backslash: commands.
      return view().state.sliceDoc(pos - 1, pos) === "{"
        ? [{ label: "knuth1984", insertText: "knuth1984" }]
        : [{ label: "cite", insertText: "cite" }];
    });
    await openMain(server.handlers);
    atEnd("\n\\ci");
    await complete();
    accept("cite");
    expect(view().state.doc.toString()).toMatch(/\n\\cite\{\}$/);
    await waitFor(() => expect(labels()).toContain("knuth1984"));
    await act(() => new Promise((r) => setTimeout(r, 100)));
    accept("knuth1984");
    expect(view().state.doc.toString()).toMatch(/\n\\cite\{knuth1984\}$/);

    // Editing a command name in front of existing braces doesn't add a second pair.
    act(() => {
      const v = view();
      const end = v.state.doc.length;
      v.dispatch({ changes: { from: end, insert: "\n\\ci{x}" }, selection: { anchor: end + 4 } });
    });
    await complete();
    accept("cite");
    expect(view().state.doc.toString()).toMatch(/\n\\cite\{x\}$/);
  });

  it("file names complete inside \\include{…} without braces of their own", async () => {
    const server = completionServer(() => {
      const pos = view().state.selection.main.head;
      const line = view().state.doc.lineAt(pos);
      const range = r0(line.number - 1, pos - line.from);
      return [
        { label: "chapters", textEdit: { range, newText: "chapters" } },
        { label: "main", textEdit: { range, newText: "main" } },
      ];
    });
    await openMain(server.handlers);
    atEnd("\n\\include{");
    await complete();
    expect(labels()).toEqual(expect.arrayContaining(["chapters", "main"]));
    accept("chapters");
    expect(view().state.doc.toString()).toMatch(/\n\\include\{chapters$/);
  });

  it("offers the server's items in context and accepting inserts the edit (displayLabel shown)", async () => {
    const server = completionServer([
      { label: "myvec", filterText: "myvec", kind: 3, detail: "user macro", insertText: "myvec" },
      { label: "maketitle", kind: 3, insertText: "maketitle" },
    ]);
    await openMain(server.handlers);
    atEnd("\n\\my");
    await complete();
    accept("myvec");
    expect(view().state.doc.toString()).toMatch(/\n\\myvec$/);
  });

  it("snippets insert with fields; extra edits apply in the same transaction and undo together", async () => {
    const server = completionServer(() => {
      const line = view().state.doc.lines - 1;
      return [
        {
          label: "itemize",
          filterText: "begin itemize",
          insertTextFormat: 2,
          insertText: "begin{itemize}\n\t\\item $0\n\\end{itemize}",
        },
        {
          label: "align",
          filterText: "begin align",
          insertText: "begin{align}",
          textEdit: { range: r0(line, 1, 3), newText: "begin{align}" },
          additionalTextEdits: [{ range: r0(0, 0), newText: "% needs amsmath\n" }],
        },
      ];
    });
    await openMain(server.handlers);
    const before = view().state.doc.toString();
    atEnd("\n\\be");
    await complete();
    accept("align");
    const after = view().state.doc.toString();
    expect(after.startsWith("% needs amsmath\n")).toBe(true);
    expect(after.endsWith("\n\\begin{align}")).toBe(true);
    act(() => {
      undo(view());
    });
    expect(view().state.doc.toString()).toBe(`${before}\n\\be`);

    await complete();
    accept("itemize");
    // The snippet's tab is reindented with the editor's indent unit.
    expect(view().state.doc.toString()).toMatch(/\n\\begin\{itemize\}\n\s+\\item \n\\end\{itemize\}$/);
  });

  it("an item whose extra edit overlaps its main edit is not offered", async () => {
    const server = completionServer(() => {
      const line = view().state.doc.lines - 1;
      return [
        { label: "bar", insertText: "bar" },
        {
          label: "bad",
          textEdit: { range: r0(line, 1, 3), newText: "bad" },
          additionalTextEdits: [{ range: r0(line, 2, 4), newText: "x" }],
        },
      ];
    });
    await openMain(server.handlers);
    atEnd("\n\\ba");
    await complete();
    expect(labels()).toEqual(["bar"]);
  });

  it("a response that arrives after the context moved on is not shown", async () => {
    const server = completionServer([{ label: "myvec", insertText: "myvec" }]);
    await openMain(server.handlers);
    server.state.hold = true;
    atEnd("\n\\my");
    act(() => {
      startCompletion(view());
    });
    await waitFor(() => expect(server.state.requests).toBe(1));
    atEnd(" "); // leaves the word: the pending query is abandoned
    await act(async () => {
      server.release();
      await new Promise((r) => setTimeout(r, 50));
    });
    expect(completionStatus(view().state)).not.toBe("active");
    expect(view().state.doc.toString()).toMatch(/\n\\my $/);
  });
});
