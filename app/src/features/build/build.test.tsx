import { defaultKeymap } from "@codemirror/commands";
import { EditorState } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useEditor } from "@/features/editor/editorStore";
import { useBuffers } from "@/shared/buffers/buffersStore";
import {
  type AppError,
  BUILD_STATE_EVENT,
  type BuildRequest,
  type BuildRequestOutcome,
  type BuildStatus,
  ipc,
  type SaveInput,
} from "@/shared/ipc";
import { defaultHandlers, type Handlers, mockBuildTiming } from "@/shared/ipc/mock-bridge";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { renderWorkspace } from "@/test-utils";
import { requestBuild, useBuild } from "./buildStore";

const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const openFromTree = async (name: string) => {
  fireEvent.click(await screen.findByRole("treeitem", { name: new RegExp(`^${name}`) }));
  await screen.findByRole("tab", { name: new RegExp(name.replace(".", "\\.")), selected: true });
};
/** Files inside folders: opened directly (the tree would need expanding). */
const openPath = async (path: string) => {
  await act(async () => void (await useEditor.getState().open(path)));
  await screen.findByRole("tab", {
    name: new RegExp(path.slice(path.lastIndexOf("/") + 1).replace(".", "\\.")),
    selected: true,
  });
};
const type = (text: string, at = 0) =>
  act(() => {
    view().dispatch({ changes: { from: at, insert: text }, userEvent: "input.type" });
  });
/** Ctrl+Enter where CodeMirror listens (jsdom is not a Mac: Mod = Ctrl). */
const buildKey = () =>
  act(async () => {
    fireEvent.keyDown(view().contentDOM, { key: "Enter", code: "Enter", ctrlKey: true });
  });
const buildStatus = () => screen.getByText(/^Build: /);
const buildButton = () => screen.getByRole("button", { name: /^Build$/ });
const isDirty = (p: string) => useBuffers.getState().dirty.has(p);

/** Wraps the mock's handlers to record build requests and saves. */
function spied(overrides: Partial<Handlers> = {}) {
  const base = defaultHandlers();
  const requests: BuildRequestOutcome[] = [];
  const order: string[] = [];
  const handlers: Partial<Handlers> = {
    ...base,
    fs_save_all: (args) => {
      order.push(`save:${args.inputs.map((i) => i.path).join(",")}`);
      return base.fs_save_all(args);
    },
    build_request: (args) => {
      order.push(`build:${args.input.trigger}:${args.input.activePath ?? ""}`);
      const out = base.build_request(args) as BuildRequestOutcome;
      requests.push(out);
      return out;
    },
    ...overrides,
  };
  return { base, handlers, requests, order };
}

const saved = { ...mockBuildTiming };
beforeEach(() => Object.assign(mockBuildTiming, { preparing: 20, running: 60, validating: 20, canceling: 20 }));
afterEach(() => {
  Object.assign(mockBuildTiming, saved);
  vi.useRealTimers();
});

describe("Build controls (M4-01)", () => {
  it("Ctrl/Cmd+Enter in the editor builds instead of inserting a line; the status follows the backend", async () => {
    const s = spied();
    await renderWorkspace({ handlers: s.handlers });
    await waitFor(() => expect(buildStatus()).toHaveTextContent("Build: idle"));
    await openFromTree("main.tex");
    const before = view().state.doc.toString();
    await buildKey();
    expect(view().state.doc.toString()).toBe(before);
    await waitFor(() => expect(s.order).toEqual(["build:manual:main.tex"]));
    expect(s.requests[0]).toMatchObject({ disposition: "accepted", mainDocument: "main.tex", engine: "pdflatex" });
    await waitFor(() => expect(buildStatus()).toHaveTextContent(/Build: (preparing|running|checking)/));
    expect(buildStatus()).toHaveAttribute("aria-live", "polite");
    await waitFor(() => expect(buildStatus()).toHaveTextContent("Build: succeeded"), { timeout: 3000 });
    expect(screen.getByRole("contentinfo")).toHaveTextContent("pdfLaTeX");
  });

  it("CodeMirror's own keymap would insert a line on Mod-Enter (what the workspace binding prevents)", () => {
    const v = new EditorView({
      state: EditorState.create({ doc: "ab", selection: { anchor: 1 }, extensions: keymap.of(defaultKeymap) }),
      parent: document.body,
    });
    fireEvent.keyDown(v.contentDOM, { key: "Enter", code: "Enter", ctrlKey: true });
    expect(v.state.doc.lines).toBe(2);
    v.destroy();
  });

  it("Cancel is shown while busy; a second request queues; cancel clears the queue", async () => {
    mockBuildTiming.running = 2000;
    const s = spied();
    await renderWorkspace({ handlers: s.handlers });
    await waitFor(() => expect(buildStatus()).toHaveTextContent("Build: idle"));
    expect(screen.queryByRole("button", { name: "Cancel build" })).not.toBeInTheDocument();
    await act(async () => fireEvent.click(buildButton()));
    await waitFor(() => expect(buildStatus()).toHaveTextContent("Build: running…"));
    await act(async () => fireEvent.click(buildButton()));
    await waitFor(() => expect(s.requests[1]?.disposition).toBe("queued"));
    expect(await screen.findByText("Build queued")).toBeInTheDocument();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Cancel build" })));
    await waitFor(() => expect(screen.queryByText("Build queued")).not.toBeInTheDocument());
    await waitFor(() => expect(buildStatus()).toHaveTextContent("Build: canceled"));
    expect(screen.queryByRole("button", { name: "Cancel build" })).not.toBeInTheDocument();
  });

  it("saves every dirty buffer before requesting the Build", async () => {
    const s = spied();
    const r = await renderWorkspace({ handlers: s.handlers });
    await openFromTree("main.tex");
    type("% uno\n");
    await openPath("capítulos/intro.tex");
    type("% dos\n");
    await act(async () => fireEvent.click(buildButton()));
    await waitFor(() => expect(s.order).toHaveLength(2));
    expect(s.order[0]).toMatch(/^save:(main\.tex,capítulos\/intro\.tex|capítulos\/intro\.tex,main\.tex)$/);
    expect(s.order[1]).toBe("build:manual:capítulos/intro.tex");
    expect(isDirty("main.tex") || isDirty("capítulos/intro.tex")).toBe(false);
    expect((await ipc.fsReadText(r.id, "main.tex")).text).toMatch(/^% uno/);
  });

  it("a conflicting save blocks the Build and names the file", async () => {
    const s = spied();
    await renderWorkspace({ handlers: s.handlers });
    // The mock edits externo.tex on disk right after it is read: saving it conflicts.
    await openFromTree("externo.tex");
    type("Mío. ");
    await act(async () => fireEvent.click(buildButton()));
    expect(
      await screen.findByText(/The build didn't start: these files couldn't be saved: externo\.tex\./),
    ).toBeVisible();
    expect(await screen.findByRole("dialog", { name: "File changed on disk" })).toBeVisible();
    expect(s.order.filter((o) => o.startsWith("build"))).toEqual([]);
  });

  it("a failed save blocks the Build and names every file that wasn't written", async () => {
    const s = spied();
    s.handlers.fs_save_all = ({ inputs }: { inputs: SaveInput[] }) =>
      inputs.map((i) =>
        i.path === "refs.bib"
          ? { path: i.path, error: { code: "IO_ERROR", messageKey: "error.io", retryable: true } satisfies AppError }
          : { path: i.path, result: s.base.fs_save({ input: i }) as never },
      );
    await renderWorkspace({ handlers: s.handlers });
    await openFromTree("refs.bib");
    type("% x\n");
    await openFromTree("main.tex");
    type("% y\n");
    await buildKey();
    expect(await screen.findByText(/these files couldn't be saved: refs\.bib\./)).toBeVisible();
    expect(s.requests).toEqual([]);
    expect(isDirty("refs.bib")).toBe(true);
  });

  it("without Trust the Build controls are disabled and the shortcut requests nothing", async () => {
    const s = spied();
    await renderWorkspace({ trust: false, handlers: s.handlers });
    expect(buildButton()).toBeDisabled();
    expect(buildButton()).toHaveAttribute("title", expect.stringMatching(/needs Trust/));
    expect(screen.getByRole("switch", { name: "Auto build" })).toBeDisabled();
    expect(screen.getByRole("switch", { name: "Auto build" })).not.toBeChecked();
    await openFromTree("main.tex");
    const before = view().state.doc.toString();
    await buildKey();
    expect(view().state.doc.toString()).toBe(before);
    expect(s.order).toEqual([]);
  });

  it("refusals from the backend are explained with their action", async () => {
    const tool: AppError = {
      code: "TOOL_MISSING",
      messageKey: "build.toolMissing",
      retryable: false,
      details: { tool: "latexmk" },
    };
    const noMain: AppError = {
      code: "NOT_FOUND",
      messageKey: "build.noMainDocument",
      retryable: false,
      details: { action: "chooseMainDocument" },
    };
    let next = tool;
    await renderWorkspace({
      handlers: {
        build_request: () => {
          throw next;
        },
      },
    });
    await act(async () => fireEvent.click(buildButton()));
    expect(await screen.findByText(/We couldn't find latexmk/)).toBeVisible();
    expect(screen.getByRole("button", { name: "Set up tools" })).toBeVisible();
    next = noMain;
    await act(async () => fireEvent.click(buildButton()));
    expect(await screen.findByText("Choose a Main Document to build.")).toBeVisible();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Choose Main Document" })));
    expect(document.activeElement?.id).toBe("main-document-select");
  });

  it("an unavailable runner keeps the Build button disabled with its reason", async () => {
    await renderWorkspace({
      handlers: {
        build_status: () => ({ state: "idle", active: null, pending: null, last: null, available: false }),
      },
    });
    await waitFor(() => expect(buildButton()).toBeDisabled());
    expect(buildButton()).toHaveAttribute("title", expect.stringMatching(/isn't available/));
  });

  it("% !TEX root makes another file the active Main Document; a rejected program is reported", async () => {
    const s = spied();
    const r = await renderWorkspace({ handlers: s.handlers });
    await ipc.fsSave({
      projectId: r.id,
      path: "tesis.tex",
      text: "% !TEX program = sh -c evil\n\\documentclass{book}\n",
      expectedDiskHash: null,
      buffer: { generation: "t", version: 1 },
      eol: "LF",
      bom: false,
    });
    await openPath("capítulos/intro.tex");
    type("% !TEX root = ../tesis.tex\n");
    await buildKey();
    await waitFor(() => expect(useWorkspace.getState().current?.mainDocument).toBe("tesis.tex"));
    expect(s.requests[0]).toMatchObject({ mainDocument: "tesis.tex", mainDocumentChanged: true, engine: "pdflatex" });
    expect(screen.getByRole("button", { name: /Main Document: tesis\.tex/ })).toBeVisible();
    expect(await screen.findByText(/“% !TEX program = sh -c evil” isn't a supported engine/)).toBeVisible();
  });
});

describe("Automatic Builds (M4-01)", () => {
  it("a successful save requests an automatic Build; Auto off or a failed save requests nothing", async () => {
    const s = spied();
    await renderWorkspace({ handlers: s.handlers });
    await openFromTree("main.tex");
    type("% a\n");
    await act(async () => fireEvent.keyDown(window, { key: "s", ctrlKey: true }));
    await waitFor(() => expect(s.order.filter((o) => o.startsWith("build"))).toEqual(["build:auto:main.tex"]));
    expect(s.requests[0]?.disposition).toBe("queued");
    expect(await screen.findByText("Auto build queued")).toBeVisible();

    // Auto build off (persisted through project_update_settings).
    await act(async () => fireEvent.click(screen.getByRole("switch", { name: "Auto build" })));
    await waitFor(() => expect(useWorkspace.getState().current?.settings.autoBuild).toBe(false));
    type("% b\n");
    await act(async () => fireEvent.keyDown(window, { key: "s", ctrlKey: true }));
    await waitFor(() => expect(isDirty("main.tex")).toBe(false));
    await act(async () => new Promise((r) => setTimeout(r, 20)));
    expect(s.order.filter((o) => o.startsWith("build"))).toHaveLength(1);
  });

  it("not on a failed save, and not on every keystroke", async () => {
    const s = spied();
    await renderWorkspace({ handlers: s.handlers });
    await openFromTree("externo.tex");
    type("x");
    type("y");
    await act(async () => fireEvent.keyDown(window, { key: "s", ctrlKey: true }));
    await screen.findByRole("dialog", { name: "File changed on disk" });
    await act(async () => new Promise((r) => setTimeout(r, 20)));
    expect(s.order).toEqual([]);
  });

  it("auto-save saves dirty buffers after the debounce, then builds", async () => {
    const s = spied();
    await renderWorkspace({ handlers: s.handlers });
    await act(() => useWorkspace.getState().updateSettings({ autoSave: true, debounceMs: 300 }));
    await openFromTree("main.tex");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    type("a");
    await act(() => vi.advanceTimersByTimeAsync(200));
    type("b");
    await act(() => vi.advanceTimersByTimeAsync(299));
    expect(isDirty("main.tex")).toBe(true);
    await act(() => vi.advanceTimersByTimeAsync(2));
    vi.useRealTimers();
    await waitFor(() => expect(isDirty("main.tex")).toBe(false));
    await waitFor(() => expect(s.order.some((o) => o.startsWith("build:auto"))).toBe(true));
  });
});

describe("Build state stream (M4-01)", () => {
  it("drops stale and foreign events; a sequence gap takes a fresh build_status snapshot", async () => {
    const base = defaultHandlers();
    const status = vi.fn(base.build_status);
    const r = await renderWorkspace({ handlers: { ...base, build_status: status } });
    await waitFor(() => expect(buildStatus()).toHaveTextContent("Build: idle"));
    const payload = (state: BuildStatus["state"]): BuildStatus => ({
      state,
      active:
        state === "idle" ? null : { buildId: "b1", trigger: "manual", mainDocument: "main.tex", engine: "xelatex" },
      pending: null,
      last: null,
      available: true,
    });
    const emit = (state: BuildStatus["state"], sequence: number, opts: { gen?: number; projectId?: string } = {}) =>
      act(async () =>
        r.bridge.emit(BUILD_STATE_EVENT, {
          projectId: opts.projectId ?? r.id,
          workspaceGeneration: opts.gen ?? 1,
          sequence,
          emittedAt: "2026-12-06T10:00:00Z",
          payload: payload(state),
        }),
      );
    await emit("running", 0);
    expect(buildStatus()).toHaveTextContent("Build: running…");
    expect(screen.getByRole("contentinfo")).toHaveTextContent("XeLaTeX");
    await emit("validating", 0); // stale
    await emit("validating", 1, { projectId: "00000000-0000-4000-8000-0000000000ff" }); // foreign
    await emit("validating", 9, { gen: 0 }); // older Workspace
    expect(buildStatus()).toHaveTextContent("Build: running…");
    const calls = status.mock.calls.length;
    await emit("validating", 3); // 1 and 2 were lost
    await waitFor(() => expect(status.mock.calls.length).toBe(calls + 1));
    await waitFor(() => expect(buildStatus()).toHaveTextContent("Build: idle"), { timeout: 2000 });
  });
});

describe("Review fixes (M4-01)", () => {
  const saveKey = () => act(async () => fireEvent.keyDown(window, { key: "s", ctrlKey: true }));
  const builds = (order: string[]) => order.filter((o) => o.startsWith("build"));
  const pause = (ms = 20) => act(async () => new Promise((r) => setTimeout(r, ms)));

  it("owner decision: with Auto build on, Ctrl+S saves every dirty tab first, then requests one automatic Build", async () => {
    const s = spied();
    const saves: string[] = [];
    s.handlers.fs_save = (args) => {
      saves.push(args.input.path);
      return s.base.fs_save(args);
    };
    const r = await renderWorkspace({ handlers: s.handlers });
    await openFromTree("refs.bib");
    type("% otro\n");
    await openFromTree("main.tex");
    type("% este\n");
    await saveKey();
    await waitFor(() => expect(builds(s.order)).toEqual(["build:auto:main.tex"]));
    expect(saves).toEqual(["main.tex"]);
    expect(s.order).toEqual(["save:refs.bib", "build:auto:main.tex"]);
    expect(isDirty("main.tex") || isDirty("refs.bib")).toBe(false);
    expect((await ipc.fsReadText(r.id, "refs.bib")).text).toMatch(/^% otro/);
    await pause();
    expect(builds(s.order)).toHaveLength(1);
  });

  it("an automatic Build refused by the gate shows no banner; a manual one does", async () => {
    const calls: string[] = [];
    await renderWorkspace({
      handlers: {
        build_request: ({ input }) => {
          calls.push(input.trigger);
          throw {
            code: "TOOL_MISSING",
            messageKey: "build.toolMissing",
            retryable: false,
            details: { tool: "latexmk" },
          };
        },
      },
    });
    await openFromTree("main.tex");
    type("% a\n");
    await saveKey();
    await waitFor(() => expect(calls).toEqual(["auto"]));
    await pause();
    expect(screen.queryByText(/We couldn't find latexmk/)).not.toBeInTheDocument();
    await act(async () => fireEvent.click(buildButton()));
    expect(await screen.findByText(/We couldn't find latexmk/)).toBeVisible();
  });

  it("the guard waits for a save in flight and builds after it", async () => {
    let release: () => void = () => {};
    const s = spied();
    s.handlers.fs_save = (args) => {
      const result = s.base.fs_save(args);
      return new Promise((resolve) => {
        release = () => resolve(result as never);
      });
    };
    await renderWorkspace({ trust: true, handlers: s.handlers });
    await act(() => useWorkspace.getState().updateSettings({ autoBuild: false }));
    await openFromTree("main.tex");
    type("% a\n");
    await saveKey(); // in flight
    await act(async () => fireEvent.click(buildButton()));
    await pause();
    expect(builds(s.order)).toEqual([]); // not before the save in flight settles
    await act(async () => release());
    await waitFor(() => expect(builds(s.order)).toEqual(["build:manual:main.tex"]));
  });

  it("a save in flight that fails blocks the Build and is named", async () => {
    let fail: () => void = () => {};
    const s = spied();
    s.handlers.fs_save = () =>
      new Promise((_, reject) => {
        fail = () => reject({ code: "IO_ERROR", messageKey: "error.io", retryable: true } satisfies AppError);
      });
    await renderWorkspace({ handlers: s.handlers });
    await openFromTree("main.tex");
    type("% a\n");
    await saveKey();
    await act(async () => fireEvent.click(buildButton()));
    await act(async () => fail());
    expect(await screen.findByText(/these files couldn't be saved: main\.tex\./)).toBeVisible();
    expect(builds(s.order)).toEqual([]);
  });

  it("a user save while the guard runs still requests the automatic Build", async () => {
    let release: () => void = () => {};
    const s = spied();
    const saveAll = s.handlers.fs_save_all as Handlers["fs_save_all"];
    s.handlers.fs_save_all = (args) => {
      const out = saveAll(args);
      return new Promise((resolve) => {
        release = () => resolve(out as never);
      });
    };
    await renderWorkspace({ handlers: s.handlers });
    await openFromTree("refs.bib");
    type("% guard\n");
    await openFromTree("main.tex");
    await act(async () => fireEvent.click(buildButton())); // the guard saves refs.bib (held)
    type("% mine\n");
    await saveKey(); // the user's own save of main.tex, not the guard's
    await waitFor(() => expect(isDirty("main.tex")).toBe(false));
    await act(async () => release());
    await waitFor(() => expect(builds(s.order)).toContain("build:auto:main.tex"));
    expect(builds(s.order)).toContain("build:manual:main.tex");
  });

  it("a held Ctrl/Cmd+Enter (key repeat) builds once and never inserts a line", async () => {
    const s = spied();
    await renderWorkspace({ handlers: s.handlers });
    await openFromTree("main.tex");
    const before = view().state.doc.toString();
    await act(async () => {
      fireEvent.keyDown(view().contentDOM, { key: "Enter", ctrlKey: true, repeat: true });
    });
    expect(view().state.doc.toString()).toBe(before);
    await pause();
    expect(builds(s.order)).toEqual([]);
  });

  it("a guard that settles after the Project closed leaves no notice behind", async () => {
    let fail: () => void = () => {};
    const s = spied();
    s.handlers.fs_save_all = ({ inputs }) =>
      new Promise((resolve) => {
        fail = () =>
          resolve(
            inputs.map((i) => ({
              path: i.path,
              error: { code: "IO_ERROR", messageKey: "error.io", retryable: true } satisfies AppError,
            })),
          );
      });
    await renderWorkspace({ handlers: s.handlers });
    await openFromTree("main.tex");
    type("% a\n");
    let pending: Promise<unknown> = Promise.resolve();
    act(() => {
      pending = requestBuild("manual");
    });
    await act(() => useWorkspace.getState().close());
    await act(async () => {
      fail();
      await pending;
    });
    expect(useBuild.getState().blocked).toBeNull();
  });
});

describe("Clean and rebuild (M4-02)", () => {
  const more = () => screen.getByRole("button", { name: "More build actions" });
  const openMore = () => fireEvent.keyDown(more(), { key: "Enter" });

  it("asks for confirmation stating what is cleaned, then requests one manual clean Build", async () => {
    const inputs: BuildRequest[] = [];
    const s = spied();
    await renderWorkspace({
      handlers: {
        ...s.handlers,
        build_request: (args) => {
          inputs.push(args.input);
          return s.handlers.build_request?.(args) as BuildRequestOutcome;
        },
      },
    });
    await waitFor(() => expect(more()).toBeEnabled());
    openMore();
    await act(async () => fireEvent.click(await screen.findByRole("menuitem", { name: "Clean and rebuild…" })));
    const dialog = await screen.findByRole("dialog", { name: "Clean and rebuild?" });
    expect(dialog).toHaveTextContent(/auxiliary files.*\.aux, \.bbl, \.toc, \.log/);
    expect(dialog).toHaveTextContent("Your Project files and the PDF you already have aren't changed.");
    // Cancel: nothing is requested.
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" })));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(inputs).toEqual([]);

    openMore();
    await act(async () => fireEvent.click(await screen.findByRole("menuitem", { name: "Clean and rebuild…" })));
    const again = await screen.findByRole("dialog", { name: "Clean and rebuild?" });
    await act(async () => fireEvent.click(within(again).getByRole("button", { name: "Clean and rebuild" })));
    await waitFor(() => expect(inputs).toHaveLength(1));
    expect(inputs[0]).toMatchObject({ trigger: "manual", clean: true });
    await waitFor(() => expect(buildStatus()).toHaveTextContent("Build: succeeded"), { timeout: 3000 });
    // A plain Build does not clean.
    await act(async () => fireEvent.click(buildButton()));
    await waitFor(() => expect(inputs).toHaveLength(2));
    expect(inputs[1]).not.toHaveProperty("clean");
  });

  it("is disabled exactly when Build is: without Trust", async () => {
    await renderWorkspace({ trust: false });
    expect(more()).toBeDisabled();
    expect(more()).toHaveAttribute("title", expect.stringMatching(/needs Trust/));
  });

  it("is disabled exactly when Build is: without a runner", async () => {
    await renderWorkspace({
      handlers: {
        build_status: () => ({ state: "idle", active: null, pending: null, last: null, available: false }),
      },
    });
    await waitFor(() => expect(buildButton()).toBeDisabled());
    expect(more()).toBeDisabled();
    expect(more()).toHaveAttribute("title", expect.stringMatching(/isn't available/));
  });

  it("the backend refuses a clean automatic request", async () => {
    const r = await renderWorkspace();
    const err = await ipc
      .buildRequest({ projectId: r.id, trigger: "auto", requestId: "r", clean: true })
      .catch((e: unknown) => e);
    expect(err).toMatchObject({ appError: { code: "INVALID_ARGUMENT", details: { field: "clean" } } });
  });

  it("a snapshot over the limits explains the failed Build", async () => {
    const code = "LIMIT_EXCEEDED";
    const failed = (): BuildStatus => ({
      state: "idle",
      active: null,
      pending: null,
      available: true,
      last: {
        buildId: `b-${code}`,
        trigger: "manual",
        mainDocument: "main.tex",
        engine: "pdflatex",
        status: "failed",
        errorCode: code,
        failedTool: null,
      },
    });
    await renderWorkspace({ handlers: { build_status: failed } });
    expect(await screen.findByText(/more than 10,000 files or 512 MiB/)).toBeVisible();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Dismiss" })));
    expect(screen.queryByText(/more than 10,000 files/)).not.toBeInTheDocument();
  });

  it.each([
    ["IO_ERROR", /files couldn't be copied for building/],
    ["NOT_FOUND", /the Main Document is no longer in the Project/],
    ["PATH_DENIED", /differ only in letter case or accents/],
    ["TIMEOUT", /took longer than its time limit/],
    ["TOOL_FAILED", /^The build finished with errors\. The last valid PDF is kept\.$/],
    ["ARTIFACT_INVALID", /PDF is missing or couldn't be opened/],
    ["SOMETHING_NEW", /^The build failed \(SOMETHING_NEW\)\.$/],
  ])("a failed Build with %s gets a notice", async (errorCode, text) => {
    await renderWorkspace({
      handlers: {
        build_status: () => ({
          state: "idle",
          active: null,
          pending: null,
          available: true,
          last: {
            buildId: "b1",
            trigger: "manual",
            mainDocument: "main.tex",
            engine: "pdflatex",
            status: "failed",
            errorCode,
            failedTool: null,
          },
        }),
      },
    });
    expect(await screen.findByText(text)).toBeVisible();
  });

  it("files that kept changing during the snapshot explain the failed Build", async () => {
    await renderWorkspace({
      handlers: {
        build_status: () => ({
          state: "idle",
          active: null,
          pending: null,
          available: true,
          last: {
            buildId: "b1",
            trigger: "auto",
            mainDocument: "main.tex",
            engine: "pdflatex",
            status: "failed",
            errorCode: "CONFLICT",
            failedTool: null,
          },
        }),
      },
    });
    expect(await screen.findByText(/files kept changing while it was being prepared/)).toBeVisible();
  });
});
