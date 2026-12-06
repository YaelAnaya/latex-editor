import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { describe, expect, it } from "vitest";
import { flatSymbols, testServer, texlabSymbols } from "@/features/diagnostics/testServer";
import { useEditor } from "@/features/editor/editorStore";
import { lspConnection } from "@/features/lsp/client";
import { useLsp } from "@/features/workspace/useLspStatus";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { defaultHandlers } from "@/shared/ipc/mock-bridge";
import { renderWorkspace } from "@/test-utils";
import { OUTLINE_DELAY } from "./outlineStore";

// jsdom has no layout: scrolling a position into view measures text ranges.
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
Range.prototype.getBoundingClientRect ??= () => new DOMRect();

const INTRO = "capítulos/intro.tex"; // "\section{Introducción}\nTexto con acentos: canción, año.\n"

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
const showOutline = () => fireEvent.click(screen.getByRole("button", { name: "Outline" }));
const item = (name: string) => screen.getByRole("treeitem", { name });
const findItem = (name: string) => screen.findByRole("treeitem", { name }, { timeout: 3000 });
const head = () => view().state.selection.main.head;
const moveCursor = (pos: number) => act(() => view().dispatch({ selection: { anchor: pos } }));

describe("Outline (M3-05)", () => {
  it("shows TexLab's hierarchy, follows unsaved edits after a pause, navigates and tracks the cursor", async () => {
    const server = testServer({ symbols: texlabSymbols });
    await renderWorkspace({ handlers: server.handlers });
    await waitFor(() => expect(lspConnection()).not.toBeNull());
    showOutline();
    expect(screen.getByText("The outline shows the sections of the active file.")).toBeInTheDocument();
    await openFile(INTRO);
    const tree = await screen.findByRole("tree", { name: "Outline of intro.tex" });
    expect(within(tree).getByRole("treeitem", { name: "Introducción" })).toHaveAttribute("aria-level", "1");
    expect(screen.queryByText(/Limited outline/)).not.toBeInTheDocument();

    // A section in the unsaved buffer: not before the debounce, then it appears.
    type("\\subsection{Nueva}\nmás texto\n");
    expect(useBuffers.getState().dirty.has(INTRO)).toBe(true);
    await new Promise((r) => setTimeout(r, OUTLINE_DELAY / 2));
    expect(screen.queryByRole("treeitem", { name: "Nueva" })).not.toBeInTheDocument();
    const nueva = await findItem("Nueva");
    expect(nueva).toHaveAttribute("aria-level", "2");
    expect(item("Introducción")).toHaveAttribute("aria-expanded", "true");
    const a11y = await axe.run(screen.getByRole("complementary", { name: "Outline" }), {
      rules: { "color-contrast": { enabled: false } },
    });
    expect(a11y.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`)).toEqual([]);
    expect(server.log.some((m) => m.method === "textDocument/documentSymbol")).toBe(true);

    // Click navigates; the active symbol follows the cursor.
    moveCursor(0);
    expect(item("Introducción")).toHaveAttribute("aria-selected", "true");
    await act(async () => fireEvent.click(nueva));
    await waitFor(() => expect(head()).toBe(view().state.doc.line(3).from));
    await waitFor(() => expect(item("Nueva")).toHaveAttribute("aria-selected", "true"));
    expect(item("Introducción")).toHaveAttribute("aria-selected", "false");
    moveCursor(3);
    expect(item("Introducción")).toHaveAttribute("aria-selected", "true");

    // Keyboard: one tab stop (the active symbol), arrows move and fold, Enter navigates.
    const intro = item("Introducción");
    expect(intro).toHaveAttribute("tabindex", "0");
    expect(item("Nueva")).toHaveAttribute("tabindex", "-1");
    intro.focus();
    fireEvent.keyDown(intro, { key: "ArrowDown" });
    expect(item("Nueva")).toHaveFocus();
    fireEvent.keyDown(item("Nueva"), { key: "ArrowLeft" });
    expect(intro).toHaveFocus();
    fireEvent.keyDown(intro, { key: "ArrowLeft" });
    expect(intro).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("treeitem", { name: "Nueva" })).not.toBeInTheDocument();
    fireEvent.keyDown(intro, { key: "ArrowRight" });
    expect(intro).toHaveAttribute("aria-expanded", "true");
    fireEvent.keyDown(intro, { key: "ArrowRight" });
    expect(item("Nueva")).toHaveFocus();
    await act(async () => fireEvent.keyDown(item("Nueva"), { key: "Enter" }));
    await waitFor(() => expect(head()).toBe(view().state.doc.line(3).from));
    expect(view().hasFocus).toBe(true);
  });

  it("follows the active tab and explains files without an outline", async () => {
    const server = testServer({ symbols: texlabSymbols });
    await renderWorkspace({ handlers: server.handlers });
    await waitFor(() => expect(lspConnection()).not.toBeNull());
    showOutline();
    await openFile("main.tex");
    expect(await screen.findByText("No sections in this file yet.")).toBeInTheDocument();
    await openFile(INTRO);
    await screen.findByRole("tree", { name: "Outline of intro.tex" });
    await openFile("refs.bib");
    expect(await screen.findByText("The outline is available for LaTeX files.")).toBeInTheDocument();
  });

  it("nests flat SymbolInformation results", async () => {
    const server = testServer({ symbols: flatSymbols });
    await renderWorkspace({ handlers: server.handlers });
    await waitFor(() => expect(lspConnection()).not.toBeNull());
    showOutline();
    await openFile(INTRO);
    type("\\subsection{Plana}\n\\section{Otra}\n");
    const plana = await findItem("Plana");
    expect(plana).toHaveAttribute("aria-level", "2");
    expect(item("Otra")).toHaveAttribute("aria-level", "1");
    expect(screen.getAllByRole("treeitem").map((e) => e.textContent)).toEqual(["Introducción", "Plana", "Otra"]);
  });

  it("falls back to the labeled section parser when TexLab gives no structure", async () => {
    const server = testServer(); // documentSymbol answers null
    await renderWorkspace({ handlers: server.handlers });
    await waitFor(() => expect(lspConnection()).not.toBeNull());
    showOutline();
    await openFile(INTRO);
    await findItem("Introducción");
    const note = screen.getByRole("note");
    expect(note).toHaveTextContent("Limited outline: only the sectioning commands of this file, found locally.");
    expect(note).toHaveTextContent("TexLab returned no structure for this file.");
    // The parser follows unsaved edits too, skipping comments and verbatim.
    type("% \\section{Oculta}\n\\begin{verbatim}\n\\section{Literal}\n\\end{verbatim}\n\\section*{Visible}\n");
    await findItem("Visible");
    expect(screen.queryByRole("treeitem", { name: "Oculta" })).not.toBeInTheDocument();
    expect(screen.queryByRole("treeitem", { name: "Literal" })).not.toBeInTheDocument();
    await act(async () => fireEvent.click(item("Visible")));
    await waitFor(() => expect(head()).toBe(view().state.doc.line(7).from));
  });

  it("labels the fallback when the server has no document symbols", async () => {
    const server = testServer({ documentSymbolProvider: false, symbols: texlabSymbols });
    await renderWorkspace({ handlers: server.handlers });
    await waitFor(() => expect(lspConnection()).not.toBeNull());
    showOutline();
    await openFile(INTRO);
    await findItem("Introducción");
    expect(screen.getByRole("note")).toHaveTextContent("TexLab doesn't provide document symbols.");
    expect(server.log.some((m) => m.method === "textDocument/documentSymbol")).toBe(false);
  });

  it("labels the fallback when TexLab isn't running", async () => {
    await renderWorkspace({
      handlers: { ...defaultHandlers(), lsp_start: () => ({ state: "failed", reason: "lsp.missing" }) },
    });
    showOutline();
    await openFile(INTRO);
    await findItem("Introducción");
    expect(screen.getByRole("note")).toHaveTextContent("TexLab isn't running.");
  });

  it("switches to the labeled fallback at once when TexLab is stopped while connected", async () => {
    const server = testServer({ symbols: texlabSymbols });
    await renderWorkspace({ handlers: server.handlers });
    await waitFor(() => expect(lspConnection()).not.toBeNull());
    showOutline();
    await openFile(INTRO);
    await screen.findByRole("tree", { name: "Outline of intro.tex" });
    expect(screen.queryByRole("note")).not.toBeInTheDocument();
    act(() => useLsp.setState({ status: { state: "stopped" } }));
    // Not after the request timeout: the client is still connected, but nobody will answer.
    await waitFor(() => expect(screen.getByRole("note")).toHaveTextContent("TexLab isn't running."), { timeout: 1000 });
    expect(item("Introducción")).toBeInTheDocument();
  });
});
