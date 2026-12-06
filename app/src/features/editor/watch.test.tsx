import { undo } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useExplorer } from "@/features/explorer/explorerStore";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { FS_CHANGED_EVENT, type FsChange, type SaveResult } from "@/shared/ipc";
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
    view().dispatch({ changes: { from: 0, insert: text }, userEvent: "input.type" });
  });
const isDirty = (p: string) => useBuffers.getState().dirty.has(p);
const MAIN = "\\documentclass{article}\n";

type Rendered = Awaited<ReturnType<typeof renderWorkspace>>;

/** Plays the backend watcher on top of the mock's files. */
function watcher(r: Rendered) {
  let sequence = 0;
  const h = r.bridge.handlers;
  const emit = (changes: FsChange[], opts: { rescan?: boolean; seq?: number; projectId?: string; gen?: number } = {}) =>
    act(async () => {
      r.bridge.emit(FS_CHANGED_EVENT, {
        projectId: opts.projectId ?? r.id,
        workspaceGeneration: opts.gen ?? 1,
        sequence: opts.seq ?? sequence++,
        emittedAt: "2026-12-05T10:00:00Z",
        payload: { changes, rescan: opts.rescan ?? false },
      });
    });
  const hashOf = async (path: string) => (await h.fs_read_text({ input: { projectId: r.id, path } })).diskHash;
  /** Another program writes `path` (no event: call `emit` for that). */
  const write = async (path: string, text: string): Promise<FsChange> => {
    const saved = (await h.fs_save({
      input: {
        projectId: r.id,
        path,
        text,
        expectedDiskHash: await hashOf(path),
        buffer: { generation: "external", version: 0 },
        eol: "LF",
        bom: false,
      },
    })) as SaveResult;
    return { path, kind: "file", diskHash: saved.diskHash };
  };
  return { emit, write, hashOf };
}

describe("Watcher reconciliation (M2-05)", () => {
  it("reloads a clean buffer in place, keeping the cursor and undo", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    act(() => view().dispatch({ selection: { anchor: MAIN.length + 5 } }));
    await w.emit([await w.write("main.tex", `% cabecera\n${view().state.doc.toString()}`)]);
    await waitFor(() => expect(view().state.doc.toString()).toMatch(/^% cabecera\n\\documentclass/));
    expect(view().state.selection.main.head).toBe("% cabecera\n".length + MAIN.length + 5);
    expect(isDirty("main.tex")).toBe(false);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    // Undo brings back what was replaced, as an unsaved change.
    act(() => {
      undo(view());
    });
    expect(view().state.doc.toString()).toMatch(/^\\documentclass/);
    expect(isDirty("main.tex")).toBe(true);
  });

  it("recognizes its own save by hash, even while the save is still in flight: no reload, no loop", async () => {
    const base = defaultHandlers();
    const saves = vi.fn();
    let release: () => void = () => {};
    let written = "";
    const r = await renderWorkspace({
      handlers: {
        ...base,
        // The disk is written at once; the answer comes back later.
        fs_save: (args) => {
          saves();
          const result = base.fs_save(args) as SaveResult;
          written = result.diskHash;
          return new Promise<SaveResult>((resolve) => {
            release = () => resolve(result);
          });
        },
      },
    });
    const w = watcher(r);
    await openFromTree("main.tex");
    type("% mío\n");
    const generation = getBuffer("main.tex")?.generation;
    await act(async () => {
      fireEvent.keyDown(window, { key: "s", metaKey: true });
    });
    // The watcher reports our write before the save call returns…
    await w.emit([{ path: "main.tex", kind: "file", diskHash: written }]);
    await act(async () => release());
    await waitFor(() => expect(isDirty("main.tex")).toBe(false));
    // …and once more, late.
    await w.emit([{ path: "main.tex", kind: "file", diskHash: written }]);
    expect(saves).toHaveBeenCalledTimes(1);
    expect(getBuffer("main.tex")?.generation).toBe(generation);
    expect(view().state.doc.toString()).toMatch(/^% mío\n/);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("an external change under unsaved edits opens the conflict with a diff; Keep my copy uses the new hash", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    type("% mío\n");
    const change = await w.write("main.tex", "% suyo\n");
    await w.emit([change]);
    const dialog = await screen.findByRole("dialog", { name: "File changed on disk" });
    expect(view().state.doc.toString()).toMatch(/^% mío\n/);
    fireEvent.click(within(dialog).getByRole("button", { name: "Compare" }));
    expect(await within(dialog).findByLabelText("Your copy")).toHaveTextContent("% mío");
    expect(within(dialog).getByLabelText("On disk")).toHaveTextContent("% suyo");
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Keep my copy" })));
    await waitFor(() => expect(isDirty("main.tex")).toBe(false));
    const disk = await r.bridge.handlers.fs_read_text({ input: { projectId: r.id, path: "main.tex" } });
    expect(disk.text).toMatch(/^% mío\n\\documentclass/);
  });

  it("Reload from disk in a conflict replaces the buffer and undo can bring my edits back", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    type("% mío\n");
    await w.emit([await w.write("main.tex", "% suyo\n")]);
    const dialog = await screen.findByRole("dialog", { name: "File changed on disk" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Reload from disk" })));
    await waitFor(() => expect(view().state.doc.toString()).toBe("% suyo\n"));
    expect(isDirty("main.tex")).toBe(false);
    act(() => {
      undo(view());
    });
    expect(view().state.doc.toString()).toMatch(/^% mío\n/);
  });

  it("a deleted file opens the deleted dialog; Close tab closes it", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    await r.bridge.handlers.fs_delete({ input: { projectId: r.id, path: "main.tex", expectedEntries: 1 } });
    await w.emit([{ path: "main.tex", kind: "removed" }]);
    const dialog = await screen.findByRole("dialog", { name: "File deleted on disk" });
    expect(within(dialog).queryByRole("button", { name: "Compare" })).not.toBeInTheDocument();
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Close tab" })));
    expect(useEditor.getState().tabs).toEqual([]);
    await waitFor(() => expect(screen.queryByRole("treeitem", { name: /^main\.tex/ })).not.toBeInTheDocument());
  });

  it("a deleted file with unsaved edits can be written again with Keep my copy", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    type("% mío\n");
    await r.bridge.handlers.fs_delete({ input: { projectId: r.id, path: "main.tex", expectedEntries: 1 } });
    await w.emit([{ path: "main.tex", kind: "removed" }]);
    const dialog = await screen.findByRole("dialog", { name: "File deleted on disk" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Keep my copy" })));
    await waitFor(() => expect(isDirty("main.tex")).toBe(false));
    expect(await w.hashOf("main.tex")).toBe(getBuffer("main.tex")?.snapshot.diskHash);
  });

  it("a clean file moved outside the editor keeps its tab at the new path", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    const hash = await w.hashOf("main.tex");
    await r.bridge.handlers.fs_rename({ input: { projectId: r.id, from: "main.tex", to: "tesis.tex" } });
    await w.emit([
      { path: "main.tex", kind: "removed" },
      { path: "tesis.tex", kind: "file", diskHash: hash },
    ]);
    await screen.findByRole("tab", { name: /tesis\.tex/, selected: true });
    expect(useEditor.getState().tabs).toEqual(["tesis.tex"]);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(await screen.findByRole("treeitem", { name: /^tesis\.tex/ })).toBeInTheDocument();
  });

  it("files inside a moved folder follow it", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    fireEvent.click(await screen.findByRole("treeitem", { name: /^capítulos/ }));
    await openFromTree("intro.tex");
    await r.bridge.handlers.fs_rename({ input: { projectId: r.id, from: "capítulos", to: "partes" } });
    await w.emit([
      { path: "capítulos", kind: "removed" },
      { path: "partes", kind: "dir" },
    ]);
    await waitFor(() => expect(useEditor.getState().tabs).toEqual(["partes/intro.tex"]));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("a rescan or a sequence gap re-checks every open buffer and listing", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    await w.emit([]); // sequence 0
    await w.write("main.tex", "% tras overflow\n");
    await r.bridge.handlers.fs_create({ input: { projectId: r.id, path: "nuevo.tex", kind: "file" } });
    await w.emit([], { rescan: true });
    await waitFor(() => expect(view().state.doc.toString()).toBe("% tras overflow\n"));
    expect(await screen.findByRole("treeitem", { name: /^nuevo\.tex/ })).toBeInTheDocument();

    await w.write("main.tex", "% tras un hueco\n");
    await w.emit([], { seq: 7 }); // events 2–6 never arrived
    await waitFor(() => expect(view().state.doc.toString()).toBe("% tras un hueco\n"));
  });

  it("drops events of another Project or an older Workspace", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    await w.emit([], { gen: 2, seq: 0 });
    const change = await w.write("main.tex", "% otro\n");
    await w.emit([change], { projectId: "00000000-0000-4000-8000-000000000000", gen: 2, seq: 1 });
    await w.emit([change], { gen: 1, seq: 5 });
    expect(view().state.doc.toString()).toMatch(/^\\documentclass/);
  });

  it("Explorer rename and delete move or close the open tabs instead of raising conflicts", async () => {
    const r = await renderWorkspace();
    const w = watcher(r);
    await openFromTree("main.tex");
    const item = screen.getByRole("treeitem", { name: /^main\.tex/ });
    item.focus();
    fireEvent.keyDown(item, { key: "F2" });
    const rename = await screen.findByRole("dialog", { name: "Rename" });
    fireEvent.change(within(rename).getByLabelText("Name"), { target: { value: "tesis.tex" } });
    await act(async () => fireEvent.click(within(rename).getByRole("button", { name: "Rename" })));
    await screen.findByRole("tab", { name: /tesis\.tex/, selected: true });
    // The watcher then reports the rename: nothing left to do.
    await w.emit([
      { path: "main.tex", kind: "removed" },
      { path: "tesis.tex", kind: "file", diskHash: await w.hashOf("tesis.tex") },
    ]);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(useEditor.getState().tabs).toEqual(["tesis.tex"]);
    expect(useExplorer.getState().error).toBeNull();

    const tesis = screen.getByRole("treeitem", { name: /^tesis\.tex/ });
    tesis.focus();
    fireEvent.keyDown(tesis, { key: "Delete" });
    const del = await screen.findByRole("dialog", { name: "Delete?" });
    await act(async () => fireEvent.click(await within(del).findByRole("button", { name: "Delete 1 item(s)" })));
    await waitFor(() => expect(useEditor.getState().tabs).toEqual([]));
    await w.emit([{ path: "tesis.tex", kind: "removed" }]);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
