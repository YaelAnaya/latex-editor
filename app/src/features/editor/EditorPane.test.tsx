import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { renderWorkspace } from "@/test-utils";
import { useEditor } from "./editorStore";
import { getBuffer } from "./registry";

const content = () => document.querySelector(".cm-content") as HTMLElement;
const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const openFromTree = async (name: string) =>
  fireEvent.click(await screen.findByRole("treeitem", { name: new RegExp(`^${name}`) }));
const type = (text: string) =>
  act(() => {
    const v = view();
    v.dispatch({ changes: { from: v.state.doc.length, insert: text }, userEvent: "input.type" });
  });

describe("Editor (M2-03)", () => {
  it("opens a file from the Explorer into a tab with the document and status", async () => {
    await renderWorkspace();
    await openFromTree("main.tex");
    expect(await screen.findByRole("tab", { name: /main\.tex/, selected: true })).toBeInTheDocument();
    expect(content()).toHaveTextContent("\\documentclass{article}");
    expect(content()).toHaveAttribute("aria-label", "Editor: main.tex");
    expect(screen.getByRole("contentinfo")).toHaveTextContent("Ln 1, Col 1");
    expect(screen.getByRole("contentinfo")).toHaveTextContent("UTF-8");
  });

  it("keeps edits, undo and the dirty mark per tab while switching", async () => {
    await renderWorkspace();
    await openFromTree("main.tex");
    await screen.findByRole("tab", { name: /main\.tex/ });
    type("% editado\n");
    expect(useBuffers.getState().dirty.has("main.tex")).toBe(true);
    expect(
      within(screen.getByRole("tab", { name: /main\.tex/ })).getByRole("img", { name: "unsaved changes" }),
    ).toBeInTheDocument();
    await openFromTree("refs.bib");
    expect(await screen.findByRole("tab", { name: /refs\.bib/, selected: true })).toBeInTheDocument();
    expect(content()).toHaveTextContent("@book{knuth1984");
    fireEvent.click(screen.getByRole("tab", { name: /main\.tex/ }));
    expect(content()).toHaveTextContent("% editado");
    // Typing back to the original text clears the dirty mark.
    act(() => {
      const v = view();
      v.dispatch({ changes: { from: v.state.doc.length - "% editado\n".length, to: v.state.doc.length } });
    });
    expect(useBuffers.getState().dirty.has("main.tex")).toBe(false);
  });

  it("asks before closing a tab with unsaved changes", async () => {
    await renderWorkspace();
    await openFromTree("main.tex");
    await screen.findByRole("tab", { name: /main\.tex/ });
    type("x");
    fireEvent.click(screen.getByRole("button", { name: "Close main.tex" }));
    const dialog = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("tab", { name: /main\.tex/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Close main.tex" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Discard changes" }));
    expect(screen.queryByRole("tab", { name: /main\.tex/ })).not.toBeInTheDocument();
    expect(useBuffers.getState().dirty.size).toBe(0);
  });

  it("opens non-UTF-8 files read-only and converts them after confirmation", async () => {
    await renderWorkspace();
    await openFromTree("antiguo.tex");
    expect(await screen.findByRole("status")).toHaveTextContent("isn't UTF-8 (windows-1252)");
    expect(view().state.readOnly).toBe(true);
    expect(screen.getByRole("contentinfo")).toHaveTextContent("windows-1252 · read-only");
    fireEvent.click(screen.getByRole("button", { name: "Convert to UTF-8" }));
    const dialog = await screen.findByRole("dialog", { name: "Convert this file to UTF-8?" });
    expect(dialog).toHaveTextContent("inputenc");
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Convert to UTF-8" })));
    expect(screen.queryByText(/isn't UTF-8/)).not.toBeInTheDocument();
    expect(view().state.readOnly).toBe(false);
    expect(getBuffer("antiguo.tex")?.snapshot.encoding).toBe("UTF-8");
  });

  it("refuses binaries with a clear message", async () => {
    await renderWorkspace();
    await openFromTree("figuras");
    await openFromTree("diagrama.png");
    expect(await screen.findByRole("alert")).toHaveTextContent("This is a binary file");
    expect(useEditor.getState().tabs).toEqual([]);
  });
});
