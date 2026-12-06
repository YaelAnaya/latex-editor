import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { ipc, type SaveInput, type SaveResult } from "@/shared/ipc";
import { defaultHandlers } from "@/shared/ipc/mock-bridge";
import { renderWorkspace } from "@/test-utils";
import { useEditor } from "./editorStore";
import { getBuffer } from "./registry";

const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const openFromTree = async (name: string) => {
  fireEvent.click(await screen.findByRole("treeitem", { name: new RegExp(`^${name}`) }));
  await screen.findByRole("tab", { name: new RegExp(name.replace(".", "\\.")), selected: true });
};
const type = (text: string) =>
  act(() => {
    const v = view();
    v.dispatch({ changes: { from: 0, insert: text }, userEvent: "input.type" });
  });
const saveKey = (shift = false) =>
  act(async () => {
    fireEvent.keyDown(window, { key: shift ? "S" : "s", metaKey: true, shiftKey: shift });
  });
const isDirty = (p: string) => useBuffers.getState().dirty.has(p);
const disk = async (p: string) => (await ipc.fsReadText(useProjectId(), p)).text;
let projectId = "";
const useProjectId = () => projectId;

describe("Saving (M2-04)", () => {
  it("Cmd+S writes the active file with its version, EOL and BOM and clears the dirty mark", async () => {
    const sent: SaveInput[] = [];
    const base = defaultHandlers();
    const r = await renderWorkspace({
      handlers: {
        ...base,
        fs_save: (args) => {
          sent.push(args.input);
          return base.fs_save(args);
        },
      },
    });
    projectId = r.id;
    await openFromTree("main.tex");
    type("% nuevo\n");
    expect(isDirty("main.tex")).toBe(true);
    await saveKey();
    await waitFor(() => expect(isDirty("main.tex")).toBe(false));
    expect(sent[0]).toMatchObject({ path: "main.tex", eol: "LF", bom: false, buffer: { version: 1 } });
    expect(sent[0]?.expectedDiskHash).toHaveLength(64);
    expect(await disk("main.tex")).toMatch(/^% nuevo\n\\documentclass/);
    // Saving again (even unchanged, e.g. after undo) still sends the new base hash.
    await saveKey();
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]?.expectedDiskHash).not.toBe(sent[0]?.expectedDiskHash);
  });

  it("keeps edits typed while a save is in flight as unsaved", async () => {
    let release: (r: SaveResult) => void = () => {};
    const base = defaultHandlers();
    // Editing only: an automatic Build would save-all the later edit (M4-01).
    await renderWorkspace({
      trust: false,
      handlers: {
        ...base,
        fs_save: (args) => {
          const result = base.fs_save(args) as SaveResult;
          return new Promise<SaveResult>((resolve) => {
            release = () => resolve(result);
          });
        },
      },
    });
    await openFromTree("main.tex");
    type("a");
    await saveKey();
    type("b");
    await act(async () => release({} as SaveResult));
    await waitFor(() => expect(getBuffer("main.tex")?.baseDoc.toString()).toMatch(/^a\\/));
    expect(isDirty("main.tex")).toBe(true);
  });

  it("detects an external edit and offers Compare / Reload / Keep my copy", async () => {
    const r = await renderWorkspace();
    projectId = r.id;
    await openFromTree("externo.tex");
    type("Mi cambio. ");
    await saveKey();
    const dialog = await screen.findByRole("dialog", { name: "File changed on disk" });
    expect(await disk("externo.tex")).toBe("Versión editada fuera\n");
    fireEvent.click(within(dialog).getByRole("button", { name: "Compare" }));
    const mine = await within(dialog).findByLabelText("Your copy");
    const theirs = within(dialog).getByLabelText("On disk");
    expect(mine).toHaveTextContent("Mi cambio. Versión original");
    expect(theirs).toHaveTextContent("Versión editada fuera");
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Keep my copy" })));
    await waitFor(() => expect(isDirty("externo.tex")).toBe(false));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(await disk("externo.tex")).toBe("Mi cambio. Versión original\n");
  });

  it("reloads the disk version when asked", async () => {
    await renderWorkspace();
    await openFromTree("externo.tex");
    type("Mi cambio. ");
    await saveKey();
    const dialog = await screen.findByRole("dialog", { name: "File changed on disk" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Reload from disk" })));
    await waitFor(() => expect(view().state.doc.toString()).toBe("Versión editada fuera\n"));
    expect(isDirty("externo.tex")).toBe(false);
  });

  it("save all reports per file: a conflict leaves that file dirty and saves the rest", async () => {
    const r = await renderWorkspace();
    projectId = r.id;
    await openFromTree("main.tex");
    type("% uno\n");
    await openFromTree("externo.tex");
    type("Mío. ");
    await saveKey(true);
    expect(await screen.findByRole("dialog", { name: "File changed on disk" })).toBeInTheDocument();
    expect(isDirty("main.tex")).toBe(false);
    expect(isDirty("externo.tex")).toBe(true);
    expect(await disk("main.tex")).toMatch(/^% uno/);
    expect(await disk("externo.tex")).toBe("Versión editada fuera\n");
    expect(screen.getByText("1 file(s) couldn't be saved. Their tabs keep your changes.")).toBeInTheDocument();
    expect(useEditor.getState().tabs).toEqual(["main.tex", "externo.tex"]);
  });

  it("a save error keeps the tab and its changes", async () => {
    await renderWorkspace({
      handlers: {
        fs_save: () => {
          throw { code: "IO_ERROR", messageKey: "error.io", retryable: true };
        },
      },
    });
    await openFromTree("main.tex");
    type("x");
    await saveKey();
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(useEditor.getState().tabs).toEqual(["main.tex"]);
    expect(isDirty("main.tex")).toBe(true);
  });

  it("warns when mixed line endings were normalized", async () => {
    const base = defaultHandlers();
    await renderWorkspace({
      handlers: {
        ...base,
        fs_read_text: async (args) => ({ ...(await base.fs_read_text(args)), eol: "MIXED" as const }),
        fs_save: (args) => ({ ...(base.fs_save(args) as SaveResult), eol: "CRLF" as const }),
      },
    });
    await openFromTree("main.tex");
    type("x");
    await saveKey();
    expect(
      await screen.findByText("main.tex had mixed line endings; it was saved with CRLF throughout."),
    ).toBeVisible();
    expect(getBuffer("main.tex")?.snapshot.eol).toBe("CRLF");
    expect(screen.getByRole("contentinfo")).toHaveTextContent("CRLF");
  });

  it("offers Save and close when closing a tab with unsaved changes", async () => {
    const r = await renderWorkspace();
    projectId = r.id;
    await openFromTree("main.tex");
    type("% cerrar\n");
    fireEvent.click(screen.getByRole("button", { name: "Close main.tex" }));
    const dialog = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Save and close" })));
    await waitFor(() => expect(useEditor.getState().tabs).toEqual([]));
    expect(await disk("main.tex")).toMatch(/^% cerrar/);
  });
});
