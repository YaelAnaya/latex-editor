import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { type BuildStatus, CLOSE_REQUESTED_EVENT, type FileEntry, FS_CHANGED_EVENT, setBridge } from "@/shared/ipc";
import { createMockBridge, defaultHandlers, type Handlers, mockBuildTiming } from "@/shared/ipc/mock-bridge";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { renderWorkspace } from "@/test-utils";
import { requestBuild, useBuild } from "./buildStore";
import { checkLatexmkrc, useLatexmkrc } from "./latexmkrc";

const failed = (errorCode: string, failedTool: string | null) => (): BuildStatus => ({
  state: "idle",
  active: null,
  pending: null,
  available: true,
  last: {
    buildId: `b-${errorCode}`,
    trigger: "manual",
    mainDocument: "main.tex",
    engine: "pdflatex",
    status: "failed",
    errorCode,
    failedTool,
  },
});

/** The mock's root listing plus `extra` entries. */
function withRoot(extra: () => FileEntry[]): Partial<Handlers> {
  const base = defaultHandlers();
  return {
    ...base,
    fs_list: (args) => {
      const entries = base.fs_list(args) as FileEntry[];
      return args.input.path === "" ? [...entries, ...extra()] : entries;
    },
  };
}

const saved = { ...mockBuildTiming };
beforeEach(() => Object.assign(mockBuildTiming, { preparing: 20, running: 5_000, validating: 20, canceling: 20 }));
afterEach(() => {
  Object.assign(mockBuildTiming, saved);
  vi.useRealTimers();
});

describe("Build failures (M4-03)", () => {
  it("a tool that couldn't run is named, with a way to the TeX tools", async () => {
    await renderWorkspace({ handlers: { build_status: failed("TOOL_FAILED", "biber") } });
    expect(await screen.findByText(/^biber couldn't finish, so the build stopped/)).toBeVisible();
    expect(screen.getByRole("button", { name: "Set up tools" })).toBeVisible();
  });

  it("a missing tool is named; errors in the document are not a tool problem", async () => {
    await renderWorkspace({ handlers: { build_status: failed("TOOL_MISSING", "xelatex") } });
    expect(await screen.findByText("The build stopped: xelatex wasn't found in the TeX distribution.")).toBeVisible();
  });
});

describe("Unsafe Main Document names (M4-03 review)", () => {
  it("a refused name says why and how to rename it", async () => {
    const name = "b`touch PWNED`.tex";
    await renderWorkspace({
      handlers: {
        build_request: () => {
          throw {
            code: "INVALID_ARGUMENT",
            messageKey: "build.unsafeName",
            retryable: false,
            details: { field: "mainDocument", path: name, reason: "character", character: "`" },
          };
        },
      },
    });
    await act(async () => void (await requestBuild("manual")));
    expect(
      await screen.findByText(/^“b`touch PWNED`.tex” can't be built: latexmk would pass its name to the shell/),
    ).toBeVisible();
  });

  it("a Build the runner refused for its name gets its own notice", async () => {
    await renderWorkspace({ handlers: { build_status: failed("INVALID_ARGUMENT", null) } });
    expect(await screen.findByText(/characters latexmk can't be given safely/)).toBeVisible();
  });
});

describe(".latexmkrc notice (M4-03)", () => {
  it("says the rc file isn't run, explains on More info and hides once read", async () => {
    await renderWorkspace({
      handlers: withRoot(() => [{ name: ".latexmkrc", path: ".latexmkrc", kind: "file" }]),
    });
    const notice = await screen.findByText("This project has a .latexmkrc that isn't run for security reasons.");
    await act(async () => fireEvent.click(within(notice).getByRole("button", { name: "More info" })));
    const dialog = await screen.findByRole("dialog", { name: "Why isn't .latexmkrc run?" });
    expect(dialog).toHaveTextContent("is a Perl program");
    expect(dialog).toHaveTextContent("Found: .latexmkrc");
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Got it" })));
    expect(screen.queryByText(/isn't run for security reasons/)).not.toBeInTheDocument();
  });

  it("appears when an rc file shows up on disk, and not before", async () => {
    let rc: FileEntry[] = [];
    const r = await renderWorkspace({ handlers: withRoot(() => rc) });
    await screen.findByRole("treeitem", { name: /^main\.tex/ });
    expect(screen.queryByText(/isn't run for security reasons/)).not.toBeInTheDocument();
    rc = [{ name: "latexmkrc", path: "latexmkrc", kind: "file" }];
    await act(async () =>
      r.bridge.emit(FS_CHANGED_EVENT, {
        projectId: r.id,
        workspaceGeneration: 1,
        sequence: 0,
        emittedAt: "2026-12-06T10:00:00Z",
        payload: { changes: [{ path: "latexmkrc", kind: "file" }], rescan: false },
      }),
    );
    expect(await screen.findByText(/isn't run for security reasons/)).toBeVisible();
  });
});

describe(".latexmkrc checks finishing out of order (M4-03 review)", () => {
  it("only the latest check sets the notice", async () => {
    const held: (() => void)[] = [];
    let rc = true;
    setBridge(
      createMockBridge({
        fs_list: async ({ input }) => {
          const answer: FileEntry[] = rc ? [{ name: ".latexmkrc", path: ".latexmkrc", kind: "file" }] : [];
          // The first check's listing is slow.
          if (rc && input.path === "") await new Promise<void>((resolve) => held.push(resolve));
          return answer;
        },
      }),
    );
    const id = "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d";
    useLatexmkrc.setState({ projectId: id, files: [], dismissed: false, info: false });
    const first = checkLatexmkrc(id, "main.tex");
    await waitFor(() => expect(held).toHaveLength(1));
    // The rc file is gone; a newer check finishes first.
    rc = false;
    await checkLatexmkrc(id, "main.tex");
    expect(useLatexmkrc.getState().files).toEqual([]);
    // The stale answer arrives last and is dropped.
    held[0]?.();
    await first;
    expect(useLatexmkrc.getState().files).toEqual([]);
  });
});

describe("Restricted shell-escape (M4-03)", () => {
  it("is off by default; enabling asks a second confirmation and shows a persistent status-bar indicator", async () => {
    const base = defaultHandlers();
    const setTrust = vi.fn(base.project_set_trust);
    await renderWorkspace({ handlers: { ...base, project_set_trust: setTrust } });
    const footer = screen.getByRole("contentinfo");
    expect(within(footer).queryByText("Restricted shell-escape")).not.toBeInTheDocument();

    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Settings" })));
    const toggle = await screen.findByRole("switch", { name: "Restricted shell-escape" });
    expect(toggle).not.toBeChecked();
    await act(async () => fireEvent.click(toggle));
    const dialog = await screen.findByRole("dialog", { name: "Allow restricted shell-escape?" });
    expect(dialog).toHaveTextContent("Full shell-escape is never allowed");
    // Canceling sends nothing.
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" })));
    expect(setTrust).not.toHaveBeenCalledWith(
      expect.objectContaining({ input: expect.objectContaining({ change: "enableRestrictedShellEscape" }) }),
    );
    await act(async () => fireEvent.click(toggle));
    await act(async () =>
      fireEvent.click(
        within(await screen.findByRole("dialog")).getByRole("button", { name: "Allow restricted shell-escape" }),
      ),
    );
    expect(setTrust).toHaveBeenLastCalledWith({
      input: {
        projectId: useWorkspace.getState().current?.project.id,
        change: "enableRestrictedShellEscape",
        confirmed: true,
      },
    });
    await waitFor(() => expect(toggle).toBeChecked());
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Back" })));
    expect(await within(screen.getByRole("contentinfo")).findByText("Restricted shell-escape")).toBeVisible();
  });

  it("needs Trust", async () => {
    await renderWorkspace({ trust: false });
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Settings" })));
    expect(await screen.findByRole("switch", { name: "Restricted shell-escape" })).toBeDisabled();
  });
});

describe("Close flow with an active Build (APP_FLOW §7, M4-03)", () => {
  const openProjectMenu = () => fireEvent.keyDown(screen.getByRole("button", { name: /Demo/ }), { key: "Enter" });
  const closeProjectMenu = async () => {
    openProjectMenu();
    await act(async () => fireEvent.click(await screen.findByRole("menuitem", { name: "Close project" })));
  };
  const running = () => waitFor(() => expect(useBuild.getState().status?.state).toBe("running"));

  it("Keep editing stays with the Build running; Cancel Build and close cancels it, then closes", async () => {
    const base = defaultHandlers();
    const cancel = vi.fn(base.build_cancel);
    const close = vi.fn(base.project_close);
    await renderWorkspace({ handlers: { ...base, build_cancel: cancel, project_close: close } });
    await act(async () => void (await requestBuild("manual")));
    await running();

    await closeProjectMenu();
    let dialog = await screen.findByRole("dialog", { name: "A build is running" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Keep editing" })));
    expect(useWorkspace.getState().current).not.toBeNull();
    expect(useBuild.getState().status?.state).toBe("running");
    expect(cancel).not.toHaveBeenCalled();

    await closeProjectMenu();
    dialog = await screen.findByRole("dialog", { name: "A build is running" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Cancel build and close" })));
    await screen.findByRole("heading", { name: "Recent projects" });
    expect(cancel).toHaveBeenCalledTimes(1);
    // The cancel went out before the close (the backend then waits for the process tree).
    expect(cancel.mock.invocationCallOrder[0]).toBeLessThan(close.mock.invocationCallOrder[0] ?? 0);
  });

  it("the window's close request asks too, and answers the backend", async () => {
    const base = defaultHandlers();
    const resolve = vi.fn(() => null);
    const r = await renderWorkspace({ handlers: { ...base, app_close_resolve: resolve } });
    await act(async () => void (await requestBuild("manual")));
    await running();
    await act(async () => r.bridge.emit(CLOSE_REQUESTED_EVENT, null as never));
    let dialog = await screen.findByRole("dialog", { name: "A build is running" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Keep editing" })));
    await waitFor(() => expect(resolve).toHaveBeenLastCalledWith({ proceed: false }));

    await act(async () => r.bridge.emit(CLOSE_REQUESTED_EVENT, null as never));
    dialog = await screen.findByRole("dialog", { name: "A build is running" });
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Cancel build and close" })));
    await waitFor(() => expect(resolve).toHaveBeenLastCalledWith({ proceed: true }));
  });

  it("Discard then Keep editing keeps the unsaved changes and their Recovery Draft", async () => {
    const r = await renderWorkspace();
    fireEvent.click(await screen.findByRole("treeitem", { name: /^main\.tex/ }));
    await screen.findByRole("tab", { name: /main\.tex/, selected: true });
    const view = EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
    act(() => view.dispatch({ changes: { from: 0, insert: "% mío\n" }, userEvent: "input.type" }));
    const drafts = () => r.bridge.handlers.draft_list({ projectId: r.id });
    await waitFor(async () => expect(await drafts()).toHaveLength(1), { timeout: 2000 });
    // The guard saves before building: start the Build without it, as an auto Build queued earlier would.
    await act(
      async () =>
        void (await r.bridge.invoke("build_request", {
          input: { projectId: r.id, trigger: "manual", requestId: "r1" },
        })),
    );
    await running();

    await closeProjectMenu();
    const changes = await screen.findByRole("dialog", { name: "Save changes before closing?" });
    await act(async () => fireEvent.click(within(changes).getByRole("button", { name: "Discard changes" })));
    const build = await screen.findByRole("dialog", { name: "A build is running" });
    await act(async () => fireEvent.click(within(build).getByRole("button", { name: "Keep editing" })));
    expect(useWorkspace.getState().current).not.toBeNull();
    expect(useBuffers.getState().dirty.has("main.tex")).toBe(true);
    expect(await drafts()).toHaveLength(1);
  });

  it("with no Build running nothing is asked", async () => {
    await renderWorkspace();
    await closeProjectMenu();
    await screen.findByRole("heading", { name: "Recent projects" });
    expect(screen.queryByRole("dialog", { name: "A build is running" })).not.toBeInTheDocument();
  });
});
