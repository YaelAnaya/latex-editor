// The SyncTeX bar (M5-04): what reaches the polite live regions, the
// alternatives control, the notices' actions and the chooser's focus
// handling, in English and Spanish.

import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SyncBox } from "@/shared/ipc";
import { useSettings } from "@/shared/settings/settingsStore";
import { TooltipProvider } from "@/shared/ui/tooltip";
import { useArtifacts } from "./artifactStore";

const spy = vi.hoisted(() => ({ revealed: [] as string[], builds: 0 }));
vi.mock("@/features/diagnostics/reveal", () => ({
  revealPosition: async (path: string, pos: { line: number }) => {
    spy.revealed.push(`${path}:${pos.line + 1}`);
    // The jump focuses the editor.
    document.querySelector<HTMLElement>("#fake-editor")?.focus();
    return true;
  },
}));
vi.mock("@/features/build/buildStore", () => ({
  requestBuild: async () => {
    spy.builds += 1;
    return null;
  },
}));

const { SyncBar, SYNC_UNAVAILABLE_ID } = await import("./SyncBar");
const { resetSync, syncInverse, useSync } = await import("./sync");
const { useWorkspace } = await import("@/shared/workspace/workspaceStore");

const box = (page: number, y: number): SyncBox => ({ page, x: 70, y, width: 450, height: 7 });
const lastGood = {
  id: "a1",
  buildId: "b1",
  mainDocument: "main.tex",
  byteLength: 1,
  hasSyncTex: true,
  viewerValidated: true,
  stale: false,
  builtAt: "2026-12-06T10:00:00Z",
};

function setup() {
  const origin = document.createElement("button");
  origin.textContent = "origin";
  const fakeEditor = document.createElement("div");
  fakeEditor.id = "fake-editor";
  fakeEditor.tabIndex = -1;
  document.body.append(origin, fakeEditor);
  const view = render(
    <TooltipProvider>
      <SyncBar />
    </TooltipProvider>,
  );
  return { origin, fakeEditor, ...view };
}

const live = () => document.querySelector("[data-sync-message]") as HTMLElement;
const spoken = () => document.querySelector("[data-sync-announcement]") as HTMLElement;

beforeEach(() => {
  resetSync();
  spy.revealed.length = 0;
  spy.builds = 0;
  useSettings.setState({ language: "en" });
  useWorkspace.setState({ current: { project: { id: "p1" } } as never });
  useArtifacts.setState({ status: { mainDocument: "main.tex", lastGood, candidate: null } });
});
afterEach(() => {
  document.body.innerHTML = "";
  useArtifacts.setState({ status: null });
  useWorkspace.setState({ current: null });
});

describe("live regions", () => {
  it("results go to a polite sr-only region, notices to a polite visible one (en, es)", () => {
    setup();
    expect(live()).toHaveAttribute("aria-live", "polite");
    expect(spoken()).toHaveAttribute("aria-live", "polite");
    expect(spoken()).toHaveClass("sr-only");
    act(() => useSync.setState({ announcement: { kind: "match", page: 2, index: 1, total: 3, nonce: 1 } }));
    expect(spoken()).toHaveTextContent("Page 2, match 1 of 3");
    act(() => useSync.setState({ announcement: { kind: "match", page: 1, index: 1, total: 1, nonce: 2 } }));
    expect(spoken()).toHaveTextContent(/^Page 1$/);
    act(() => useSync.setState({ announcement: { kind: "source", path: "chapters/intro.tex", line: 12, nonce: 3 } }));
    expect(spoken()).toHaveTextContent("chapters/intro.tex, line 12");
    act(() => useSync.setState({ message: { kind: "noMatch", direction: "pdf" }, messageNonce: 1 }));
    expect(live()).toHaveTextContent("No matching location in the PDF.");
    // Nothing else is said: no chatter.
    expect(spoken()).toHaveTextContent("chapters/intro.tex, line 12");

    act(() => useSettings.setState({ language: "es" }));
    expect(live()).toHaveTextContent("No hay ninguna ubicación correspondiente en el PDF.");
    expect(spoken()).toHaveTextContent("chapters/intro.tex, línea 12");
    act(() => useSync.setState({ announcement: { kind: "match", page: 2, index: 2, total: 3, nonce: 4 } }));
    expect(spoken()).toHaveTextContent("Página 2, coincidencia 2 de 3");
    act(() => useSync.setState({ message: { kind: "stale", path: "main.tex" }, messageNonce: 2 }));
    expect(live()).toHaveTextContent("Esta ubicación corresponde a otra revisión del archivo.");
    expect(screen.getByRole("button", { name: "Guardar y compilar" })).toBeInTheDocument();
  });

  it("the same message twice is a new node (announced again)", () => {
    setup();
    act(() => useSync.setState({ message: { kind: "noSelection" }, messageNonce: 1 }));
    const first = live().firstElementChild;
    act(() => useSync.setState({ message: { kind: "noSelection" }, messageNonce: 2 }));
    expect(live().firstElementChild).not.toBe(first);
    expect(live()).toHaveTextContent("Select text in the PDF first.");
  });

  it("errors name the tool", () => {
    setup();
    act(() =>
      useSync.setState({
        message: {
          kind: "error",
          error: { code: "TIMEOUT", messageKey: "sync.timeout", retryable: true, details: { tool: "synctex" } },
        },
        messageNonce: 1,
      }),
    );
    expect(live()).toHaveTextContent("synctex took too long to answer. Try again.");
  });
});

describe("the alternatives control", () => {
  it("1 of 3, 2 of 3, 3 of 3 with the buttons, each announced; it wraps", () => {
    setup();
    act(() =>
      useSync.setState({
        highlight: {
          artifactId: "a1",
          boxes: [box(1, 700), box(1, 760), box(2, 80)],
          outside: [false, false, false],
          current: 0,
          reveal: 1,
        },
        announcement: { kind: "match", page: 1, index: 1, total: 3, nonce: 1 },
      }),
    );
    const group = screen.getByRole("group", { name: "SyncTeX locations" });
    expect(group).toHaveTextContent("1 of 3");
    const next = screen.getByRole("button", { name: "Next location" });
    expect(next).toHaveAttribute("aria-keyshortcuts", "F4");
    expect(screen.getByRole("button", { name: "Previous location" })).toHaveAttribute("aria-keyshortcuts", "Shift+F4");
    fireEvent.click(next);
    expect(group).toHaveTextContent("2 of 3");
    expect(spoken()).toHaveTextContent("Page 1, match 2 of 3");
    fireEvent.click(next);
    expect(group).toHaveTextContent("3 of 3");
    expect(spoken()).toHaveTextContent("Page 2, match 3 of 3");
    fireEvent.click(next);
    expect(group).toHaveTextContent("1 of 3");
    fireEvent.click(screen.getByRole("button", { name: "Previous location" }));
    expect(group).toHaveTextContent("3 of 3");
    // The buttons keep the focus where the user is (nothing moves it).
    act(() => useSettings.setState({ language: "es" }));
    expect(screen.getByRole("group", { name: "Ubicaciones de SyncTeX" })).toHaveTextContent("3 de 3");
  });

  it("a single result has no control", () => {
    setup();
    act(() =>
      useSync.setState({
        highlight: { artifactId: "a1", boxes: [box(1, 700)], outside: [false], current: 0, reveal: 1 },
      }),
    );
    expect(screen.queryByRole("group", { name: "SyncTeX locations" })).toBeNull();
  });
});

describe("lifetime", () => {
  it("a Main Document change drops an answer in flight and clears the result (useSyncWorkspace)", async () => {
    const { useSyncWorkspace } = await import("./SyncBar");
    const { setBridge } = await import("@/shared/ipc");
    let answer: (v: unknown) => void = () => {};
    setBridge({
      invoke: (command) =>
        (command === "sync_inverse"
          ? new Promise((r) => {
              answer = r;
            })
          : Promise.resolve([])) as never,
      listen: async () => () => {},
      channel: () => null,
    });
    renderHook(() => useSyncWorkspace("p1"));
    const asked = syncInverse(async () => ({ page: 1, point: { x: 100, y: 100 } }), "a1");
    await act(async () => {});
    // Another Main Document becomes active (same Last Good id here, to isolate the Main Document key).
    act(() => useArtifacts.setState({ status: { mainDocument: "other.tex", lastGood, candidate: null } }));
    answer([{ path: "main.tex", line: 8, column: null }]);
    await act(() => asked);
    expect(spy.revealed).toEqual([]);
    // A result on screen goes too.
    act(() =>
      useSync.setState({
        highlight: { artifactId: "a1", boxes: [box(1, 700)], outside: [false], current: 0, reveal: 1 },
      }),
    );
    act(() => useArtifacts.setState({ status: { mainDocument: "third.tex", lastGood: null, candidate: null } }));
    expect(useSync.getState().highlight).toBeNull();
  });
});

describe("focus", () => {
  it("the chooser: Escape returns the focus where the action started; a choice moves it to the editor", async () => {
    const { origin, fakeEditor } = setup();
    origin.focus();
    // An inverse search with two answers opens the chooser.
    const { setBridge } = await import("@/shared/ipc");
    setBridge({
      invoke: async () =>
        [
          { path: "main.tex", line: 17, column: null },
          { path: "capítulos/sección.tex", line: 4, column: null },
        ] as never,
      listen: async () => () => {},
      channel: () => null,
    });
    await act(() => syncInverse(async () => ({ page: 2, point: { x: 100, y: 80 } }), "a1"));
    const dialog = await screen.findByRole("dialog", { name: "Choose a source location" });
    const first = screen.getByRole("button", { name: "main.tex, line 17" });
    await waitFor(() => expect(first).toHaveFocus());
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(origin).toHaveFocus());
    expect(spy.revealed).toEqual([]);

    await act(() => syncInverse(async () => ({ page: 2, point: { x: 100, y: 80 } }), "a1"));
    fireEvent.click(await screen.findByRole("button", { name: "capítulos/sección.tex, line 4" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(fakeEditor).toHaveFocus());
    expect(spy.revealed).toEqual(["capítulos/sección.tex:4"]);
    expect(spoken()).toHaveTextContent("capítulos/sección.tex, line 4");
  });

  it("the notice: Save and build and Dismiss return the focus where the action started", async () => {
    const { origin } = setup();
    origin.focus();
    const { syncForward } = await import("./sync");
    // A Build of this PDF is not what the editor shows: no source file → a notice (the origin is captured).
    await act(() => syncForward());
    expect(live()).toHaveTextContent("Open a source file and place the cursor on a line first.");
    const dismiss = screen.getByRole("button", { name: "Dismiss" });
    dismiss.focus();
    fireEvent.click(dismiss);
    expect(live()).toBeEmptyDOMElement();
    expect(origin).toHaveFocus();

    act(() => useSync.setState({ message: { kind: "stale", path: "main.tex" }, messageNonce: 9 }));
    const save = screen.getByRole("button", { name: "Save and build" });
    save.focus();
    fireEvent.click(save);
    expect(origin).toHaveFocus();
    await waitFor(() => expect(spy.builds).toBe(1));
  });

  it("hasSyncTex: false shows the explanation the actions point at", () => {
    useArtifacts.setState({
      status: { mainDocument: "main.tex", lastGood: { ...lastGood, hasSyncTex: false }, candidate: null },
    });
    setup();
    const why = document.getElementById(SYNC_UNAVAILABLE_ID);
    expect(why).toHaveTextContent("This PDF has no SyncTeX data, so source and PDF can't be linked.");
    expect(why).toBeVisible();
  });
});
