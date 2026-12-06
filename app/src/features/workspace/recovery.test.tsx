import { EditorView } from "@codemirror/view";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "@/app/App";
import { DRAFT_DELAY } from "@/features/editor/drafts";
import { useEditor } from "@/features/editor/editorStore";
import { getBuffer } from "@/features/editor/registry";
import { useExplorer } from "@/features/explorer/explorerStore";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { CLOSE_REQUESTED_EVENT, type SaveResult, setBridge } from "@/shared/ipc";
import { defaultHandlers } from "@/shared/ipc/mock-bridge";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { renderWorkspace } from "@/test-utils";
import { endSession } from "./session";
import { useWorkspaceUi } from "./workspaceStore";

const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const openFromTree = async (name: string) => {
  fireEvent.click(await screen.findByRole("treeitem", { name: new RegExp(`^${name}`) }));
  await screen.findByRole("tab", { name: new RegExp(name.replace(".", "\\.")), selected: true });
};
const type = (text: string, at = 0) =>
  act(() => {
    view().dispatch({ changes: { from: at, insert: text }, userEvent: "input.type" });
  });
const isDirty = (p: string) => useBuffers.getState().dirty.has(p);
// The mock's main.tex.
const MAIN =
  "\\documentclass{article}\n\\usepackage[spanish]{babel}\n\\begin{document}\n\\input{capítulos/intro}\n\\cite{knuth1984}\n\\end{document}\n";
const REFS_HEAD = "@book{knuth1984,";
const openProjectMenu = () => fireEvent.keyDown(screen.getByRole("button", { name: /Demo/ }), { key: "Enter" });
const initialUi = useWorkspaceUi.getState();

type Rendered = Awaited<ReturnType<typeof renderWorkspace>>;

const drafts = (r: Rendered) => r.bridge.handlers.draft_list({ projectId: r.id });
const disk = (r: Rendered, path: string) => r.bridge.handlers.fs_read_text({ input: { projectId: r.id, path } });

/** Reads the disk once the Project is closed (the mock only serves the open Project). */
async function diskAfterClose(r: Rendered, path: string) {
  await r.bridge.handlers.project_open_recent({ projectId: r.id });
  return disk(r, path);
}

/** Another program writes `path` while the app is not running. */
async function writeOutside(r: Rendered, path: string, text: string) {
  await r.bridge.handlers.fs_save({
    input: {
      projectId: r.id,
      path,
      text,
      expectedDiskHash: (await disk(r, path)).diskHash,
      buffer: { generation: "external", version: 0 },
      eol: "LF",
      bom: false,
    },
  });
}

/**
 * The process dies (no close flow, nothing flushed) and the app starts again on
 * the same backend: Welcome offers the kept changes; Restore reopens the Project.
 */
async function crashAndRestart(r: Rendered, { restore = true } = {}) {
  cleanup();
  endSession();
  useWorkspace.setState({ current: null, recents: [], busy: false, error: null });
  useWorkspaceUi.setState(initialUi, true);
  useBuffers.setState({ dirty: new Set() });
  useExplorer.setState({ projectId: null, children: new Map(), expanded: new Set(), selected: null, error: null });
  setBridge(r.bridge);
  render(<App initialPath="/" />);
  const banner = await screen.findByText(/Unsaved changes from your last session were kept for “Demo”/);
  if (restore) {
    await act(async () =>
      fireEvent.click(within(banner.parentElement as HTMLElement).getByRole("button", { name: "Restore" })),
    );
    await waitFor(() => expect(useWorkspace.getState().current?.project.displayName).toBe("Demo"));
  }
}

afterEach(() => {
  vi.useRealTimers();
});

describe("Recovery Drafts and session restore (M2-06)", () => {
  it("writes a draft at most 1 s after the first unsaved edit, even while typing continuously", async () => {
    const r = await renderWorkspace();
    await openFromTree("main.tex");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const put = vi.spyOn(r.bridge.handlers, "draft_put");
    type("a");
    await act(() => vi.advanceTimersByTimeAsync(400));
    type("b");
    await act(() => vi.advanceTimersByTimeAsync(400));
    type("c");
    await act(() => vi.advanceTimersByTimeAsync(199));
    expect(put).not.toHaveBeenCalled();
    await act(() => vi.advanceTimersByTimeAsync(1));
    // Typing never pushed the write back: 1 s after "a", with everything typed so far.
    expect(put).toHaveBeenCalledTimes(1);
    expect(put.mock.calls[0]?.[0].input.text).toBe(`cba${MAIN}`);
    type("d");
    await act(() => vi.advanceTimersByTimeAsync(DRAFT_DELAY));
    expect(put).toHaveBeenCalledTimes(2);
    expect((await drafts(r))[0]?.text).toBe(`dcba${MAIN}`);
  });

  it("killing the app mid-edit and restarting restores the text as unsaved changes (≤ 1 s lost)", async () => {
    const r = await renderWorkspace();
    await openFromTree("main.tex");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    type("% primera línea\n");
    await act(() => vi.advanceTimersByTimeAsync(DRAFT_DELAY));
    type("% escrito justo antes del fallo\n");
    const cursor = "% escrito justo antes del fallo\n% primera línea\n".length + 3; // inside \documentclass
    act(() => view().dispatch({ selection: { anchor: cursor } }));
    await act(() => vi.advanceTimersByTimeAsync(DRAFT_DELAY));
    type("% perdido: menos de un segundo\n");
    vi.useRealTimers();

    await crashAndRestart(r);
    await screen.findByRole("tab", { name: /main\.tex/, selected: true });
    expect(view().state.doc.toString()).toBe(`% escrito justo antes del fallo\n% primera línea\n${MAIN}`);
    // The cursor comes back where it was on the edited text.
    expect(view().state.selection.main.head).toBe(cursor);
    expect(isDirty("main.tex")).toBe(true);
    expect(await screen.findByText(/Recovered unsaved changes from your last session in 1 file/)).toBeInTheDocument();
    // Never written to disk by recovering; saving is the user's call.
    expect((await disk(r, "main.tex")).text).toBe(MAIN);
    await act(async () => fireEvent.keyDown(window, { key: "s", metaKey: true }));
    await waitFor(() => expect(isDirty("main.tex")).toBe(false));
    expect((await disk(r, "main.tex")).text).toMatch(/^% escrito justo antes del fallo\n/);
    await waitFor(async () => expect(await drafts(r)).toEqual([]));
  });

  it("a save racing later edits keeps the draft; it goes only when the saved version is the last one", async () => {
    const base = defaultHandlers();
    let release: () => void = () => {};
    // Editing only: an automatic Build would save-all the later edit (M4-01).
    const r = await renderWorkspace({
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
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    type("A");
    await act(() => vi.advanceTimersByTimeAsync(DRAFT_DELAY));
    expect((await drafts(r))[0]?.text).toBe(`A${MAIN}`);
    await act(async () => fireEvent.keyDown(window, { key: "s", metaKey: true }));
    type("B"); // while the save is in flight
    await act(async () => release());
    await act(() => vi.advanceTimersByTimeAsync(DRAFT_DELAY));
    expect(isDirty("main.tex")).toBe(true);
    expect((await drafts(r))[0]?.text).toBe(`BA${MAIN}`);
    // A stale "saved at version 1" discard can't delete the later draft.
    const generation = getBuffer("main.tex")?.generation ?? "";
    expect(
      await r.bridge.handlers.draft_discard({
        input: { projectId: r.id, path: "main.tex", saved: { generation, version: 1 } },
      }),
    ).toBe(false);
    r.bridge.handlers.fs_save = base.fs_save;
    await act(async () => fireEvent.keyDown(window, { key: "s", metaKey: true }));
    await act(() => vi.advanceTimersByTimeAsync(0));
    vi.useRealTimers();
    await waitFor(async () => expect(await drafts(r)).toEqual([]));
  });

  it("a file changed outside after the crash: compare, then recover my copy as unsaved changes", async () => {
    const r = await renderWorkspace();
    await openFromTree("main.tex");
    type("% mío\n");
    await waitFor(async () => expect(await drafts(r)).toHaveLength(1), { timeout: 2000 });
    await writeOutside(r, "main.tex", "% suyo\n");

    await crashAndRestart(r);
    const dialog = await screen.findByRole("dialog", { name: "Recovered changes don't match the file" });
    expect((await disk(r, "main.tex")).text).toBe("% suyo\n");
    fireEvent.click(within(dialog).getByRole("button", { name: "Compare" }));
    expect(await within(dialog).findByLabelText("Recovered copy")).toHaveTextContent("% mío");
    expect(within(dialog).getByLabelText("On disk")).toHaveTextContent("% suyo");
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Recover my copy" })));
    await screen.findByRole("tab", { name: /main\.tex/, selected: true });
    expect(view().state.doc.toString()).toBe(`% mío\n${MAIN}`);
    expect(isDirty("main.tex")).toBe(true);
    // Its base is the current disk version: saving overwrites "% suyo" only because the user chose to.
    expect(getBuffer("main.tex")?.snapshot.diskHash).toBe((await disk(r, "main.tex")).diskHash);
    expect((await disk(r, "main.tex")).text).toBe("% suyo\n");
  });

  it("Use disk version asks for confirmation, deletes the draft and opens the file as it is", async () => {
    const r = await renderWorkspace();
    await openFromTree("main.tex");
    type("% mío\n");
    await waitFor(async () => expect(await drafts(r)).toHaveLength(1), { timeout: 2000 });
    await writeOutside(r, "main.tex", "% suyo\n");

    await crashAndRestart(r);
    const dialog = await screen.findByRole("dialog", { name: "Recovered changes don't match the file" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Use disk version" }));
    const confirm = await screen.findByRole("dialog", { name: "Discard the recovered changes?" });
    await act(async () => fireEvent.click(within(confirm).getByRole("button", { name: "Discard recovered changes" })));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(await drafts(r)).toEqual([]);
    await screen.findByRole("tab", { name: /main\.tex/, selected: true });
    expect(view().state.doc.toString()).toBe("% suyo\n");
    expect(isDirty("main.tex")).toBe(false);
  });

  it("a file deleted (or moved away) after the crash comes back as a new unsaved file at its path", async () => {
    const r = await renderWorkspace();
    await openFromTree("refs.bib");
    type("% nuevo comienzo\n");
    await waitFor(async () => expect(await drafts(r)).toHaveLength(1), { timeout: 2000 });
    await r.bridge.handlers.fs_rename({ input: { projectId: r.id, from: "refs.bib", to: "biblio/refs.bib" } });

    await crashAndRestart(r);
    const dialog = await screen.findByRole("dialog", { name: "Recovered changes to a deleted file" });
    expect(within(dialog).getByText(/refs\.bib no longer exists/)).toBeInTheDocument();
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Restore as new file" })));
    await screen.findByRole("tab", { name: /refs\.bib/, selected: true });
    expect(view().state.doc.toString()).toBe(
      `% nuevo comienzo\n${REFS_HEAD}\n  author = {Donald E. Knuth},\n  title = {The TeXbook},\n  year = 1984\n}\n`,
    );
    expect(isDirty("refs.bib")).toBe(true);
    // Saving creates it (expected hash null): the moved copy is untouched.
    await act(async () => fireEvent.keyDown(window, { key: "s", metaKey: true }));
    await waitFor(() => expect(isDirty("refs.bib")).toBe(false));
    expect((await disk(r, "refs.bib")).text).toMatch(/^% nuevo comienzo\n@book/);
    expect((await disk(r, "biblio/refs.bib")).text).toMatch(/^@book\{knuth1984,/);
  });

  it("Decide later keeps the draft; opening that file asks again instead of hiding it", async () => {
    const r = await renderWorkspace();
    await openFromTree("main.tex");
    type("% mío\n");
    await waitFor(async () => expect(await drafts(r)).toHaveLength(1), { timeout: 2000 });
    await writeOutside(r, "main.tex", "% suyo\n");

    await crashAndRestart(r);
    const dialog = await screen.findByRole("dialog", { name: "Recovered changes don't match the file" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Decide later" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(await screen.findByText(/Recovered changes are waiting for review in 1 file/)).toBeInTheDocument();
    expect(await drafts(r)).toHaveLength(1);
    // The session had main.tex open; it is not reopened over the pending draft.
    expect(screen.queryByRole("tab", { name: /main\.tex/ })).not.toBeInTheDocument();
    fireEvent.click(await screen.findByRole("treeitem", { name: /^main\.tex/ }));
    expect(await screen.findByRole("dialog", { name: "Recovered changes don't match the file" })).toBeInTheDocument();
  });

  it("restores tabs, the active file, cursor, selection and panels when the Project is opened again", async () => {
    const r = await renderWorkspace();
    const reopen = vi.spyOn(r.bridge.handlers, "project_open_recent");

    await openFromTree("main.tex");
    act(() => view().dispatch({ selection: { anchor: 3 } }));
    await openFromTree("refs.bib");
    act(() => view().dispatch({ selection: { anchor: 25, head: 30 } }));
    fireEvent.click(screen.getByRole("button", { name: "Show or hide the PDF" }));
    openProjectMenu();
    await act(async () => fireEvent.click(await screen.findByRole("menuitem", { name: "Close project" })));
    await screen.findByRole("heading", { name: "Recent projects" });
    expect(useWorkspace.getState().current).toBeNull();
    expect(reopen, "closing doesn't reopen the Project behind Welcome").not.toHaveBeenCalled();
    expect(useWorkspaceUi.getState().pdfVisible).toBe(false);
    useWorkspaceUi.setState(initialUi, true);

    fireEvent.click(await screen.findByRole("button", { name: "Open Demo" }));
    await screen.findByRole("tab", { name: /refs\.bib/, selected: true });
    expect(useEditor.getState().tabs).toEqual(["main.tex", "refs.bib"]);
    expect(view().state.selection.main).toMatchObject({ anchor: 25, head: 30 });
    expect(useWorkspaceUi.getState().pdfVisible).toBe(false);
    expect(screen.queryByRole("region", { name: "PDF" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: /main\.tex/ }));
    expect(view().state.selection.main.head).toBe(3);
  });
});

describe("Close flow (M2-06)", () => {
  const closeProjectMenu = async () => {
    openProjectMenu();
    await act(async () => fireEvent.click(await screen.findByRole("menuitem", { name: "Close project" })));
  };

  it("closing a Project with unsaved changes: Cancel stays, Save all saves and closes", async () => {
    const r = await renderWorkspace();
    await openFromTree("main.tex");
    type("% mío\n");
    await closeProjectMenu();
    let dialog = await screen.findByRole("dialog", { name: "Save changes before closing?" });
    expect(dialog).toHaveTextContent("1 file(s) have unsaved changes: main.tex.");
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" })));
    expect(screen.getByRole("tab", { name: /main\.tex/ })).toBeInTheDocument();
    expect(isDirty("main.tex")).toBe(true);

    await closeProjectMenu();
    dialog = await screen.findByRole("dialog", { name: "Save changes before closing?" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Save all" })));
    await screen.findByRole("heading", { name: "Recent projects" });
    expect((await diskAfterClose(r, "main.tex")).text).toBe(`% mío\n${MAIN}`);
    expect(await r.bridge.handlers.project_list({})).toMatchObject([{ recoveryDrafts: 0 }]);
  });

  it("Discard closes without saving and leaves no Recovery Draft behind", async () => {
    const r = await renderWorkspace();
    await openFromTree("main.tex");
    type("% mío\n");
    await waitFor(async () => expect(await drafts(r)).toHaveLength(1), { timeout: 2000 });
    await closeProjectMenu();
    const dialog = await screen.findByRole("dialog", { name: "Save changes before closing?" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Discard changes" })));
    await screen.findByRole("heading", { name: "Recent projects" });
    expect(screen.queryByText(/Unsaved changes from your last session/)).not.toBeInTheDocument();
    expect((await diskAfterClose(r, "main.tex")).text).toBe(MAIN);
    expect(await r.bridge.handlers.project_list({})).toMatchObject([{ recoveryDrafts: 0 }]);
  });

  it("a save that fails (conflict) keeps the Workspace open", async () => {
    const r = await renderWorkspace();
    await openFromTree("main.tex");
    type("% mío\n");
    await writeOutside(r, "main.tex", "% suyo\n");
    await closeProjectMenu();
    const dialog = await screen.findByRole("dialog", { name: "Save changes before closing?" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Save all" })));
    expect(await screen.findByRole("dialog", { name: "File changed on disk" })).toBeInTheDocument();
    expect(useWorkspace.getState().current).not.toBeNull();
    expect(useEditor.getState().tabs).toEqual(["main.tex"]);
  });

  it("the window's close request resolves changes, flushes the session and answers the backend", async () => {
    const base = defaultHandlers();
    const resolve = vi.fn(() => null);
    const sessions = vi.fn(base.session_put);
    const r = await renderWorkspace({ handlers: { ...base, app_close_resolve: resolve, session_put: sessions } });
    await openFromTree("main.tex");
    type("% mío\n");
    await act(async () => r.bridge.emit(CLOSE_REQUESTED_EVENT, null as never));
    let dialog = await screen.findByRole("dialog", { name: "Save changes before closing?" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" })));
    await waitFor(() => expect(resolve).toHaveBeenLastCalledWith({ proceed: false }));

    await act(async () => r.bridge.emit(CLOSE_REQUESTED_EVENT, null as never));
    dialog = await screen.findByRole("dialog", { name: "Save changes before closing?" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Save all" })));
    await waitFor(() => expect(resolve).toHaveBeenLastCalledWith({ proceed: true }));
    expect(sessions).toHaveBeenCalled();
    expect(sessions.mock.lastCall?.[0].input.tabs.map((t) => t.path)).toEqual(["main.tex"]);
    expect((await disk(r, "main.tex")).text).toBe(`% mío\n${MAIN}`);
  });

  it("going to Settings and back keeps unsaved buffers", async () => {
    await renderWorkspace();
    await openFromTree("main.tex");
    type("% mío\n");
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    fireEvent.click(await screen.findByRole("button", { name: "Back" }));
    await screen.findByRole("tab", { name: /main\.tex/, selected: true });
    expect(view().state.doc.toString()).toBe(`% mío\n${MAIN}`);
    expect(isDirty("main.tex")).toBe(true);
  });
});
