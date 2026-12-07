import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cancelBuild, requestBuild, useBuild } from "@/features/build/buildStore";
import { useEditor } from "@/features/editor/editorStore";
import { lspConnection } from "@/features/lsp/client";
import { toUri } from "@/features/lsp/uri";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { mockBuildTiming } from "@/shared/ipc/mock-bridge";
import { mockBuildFailure } from "@/shared/ipc/mock-build";
import { useSettings } from "@/shared/settings/settingsStore";
import { renderWorkspace } from "@/test-utils";
import { useBuildDiagnostics } from "./buildDiagnostics";
import { useProblemsUi } from "./ProblemsPanel";
import { dedupeDiagnostics } from "./store";
import { ROOT, testServer } from "./testServer";

// jsdom has no layout: scrolling a position into view measures text ranges.
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
Range.prototype.getBoundingClientRect ??= () => new DOMRect();

const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const openFile = async (path: string) => {
  await act(async () => {
    await useEditor.getState().open(path);
  });
  await screen.findByRole("tab", {
    name: new RegExp(path.slice(path.lastIndexOf("/") + 1).replace(".", "\\.")),
    selected: true,
  });
};
/** Replaces line `n` (1-based) of the shown buffer. */
const setLine = (n: number, text: string) =>
  act(() => {
    const v = view();
    const line = v.state.doc.line(n);
    v.dispatch({ changes: { from: line.from, to: line.to, insert: text }, userEvent: "input.type" });
  });
const insertAt = (pos: number, text: string) =>
  act(() => {
    view().dispatch({ changes: { from: pos, insert: text }, userEvent: "input.type" });
  });
const problems = () => screen.getByRole("listbox", { name: /Problems|Problemas/ });
const option = (text: RegExp | string) => within(problems()).getByRole("option", { name: new RegExp(text) });
/** Saves everything and builds; resolves when the Build has ended. */
const build = async () => {
  const before = useBuild.getState().status?.last?.buildId;
  await act(async () => {
    await requestBuild("manual");
  });
  await waitFor(
    () => {
      const s = useBuild.getState().status;
      expect(s?.state).toBe("idle");
      expect(s?.last?.buildId).not.toBe(before);
    },
    { timeout: 5000 },
  );
};

// Whole Builds run in these tests: room for a loaded machine.
vi.setConfig({ testTimeout: 20_000 });

const saved = { ...mockBuildTiming };
beforeEach(() => {
  Object.assign(mockBuildTiming, { preparing: 10, running: 40, validating: 10, canceling: 10 });
  useProblemsUi.setState({ hidden: new Set(), hiddenSources: new Set(), query: "", selected: null });
  mockBuildFailure.next = null;
});
afterEach(() => {
  Object.assign(mockBuildTiming, saved);
  mockBuildFailure.next = null;
});

describe("Build diagnostics (M4-04)", () => {
  it("an error from the log is located, opens Problems, jumps to its line and turns stale on an edit", async () => {
    await renderWorkspace();
    useWorkspaceUi.setState({ bottomTab: "refs" });
    await openFile("capítulos/intro.tex");
    setLine(2, "Line three calls an undefined macro: \\thisMacroDoesNotExist{}");
    await build();
    expect(useBuild.getState().status?.last).toMatchObject({ status: "failed", errorCode: "TOOL_FAILED" });
    // A failed Build with errors shows them.
    await waitFor(() => expect(useWorkspaceUi.getState().bottomTab).toBe("problems"));
    const row = await screen.findByRole("option", { name: /Undefined control sequence/ });
    expect(row).toHaveAccessibleName(/^Error: Undefined control sequence\., Ln 2, Col 1, Build$/);
    expect(row).toHaveTextContent("l.2 Line three calls an undefined macro: \\thisMacroDoesNotExist");
    expect(screen.getByRole("group", { name: /intro\.tex/ })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /Problems/ })).toHaveAccessibleName(/1 problems: 1 errors/);

    // Enter jumps to the line (from another file).
    await openFile("main.tex");
    await act(async () => fireEvent.keyDown(option("Undefined control sequence"), { key: "Enter" }));
    await screen.findByRole("tab", { name: /intro\.tex/, selected: true });
    await waitFor(() => expect(view().state.selection.main.head).toBe(view().state.doc.line(2).from));
    expect(view().hasFocus).toBe(true);

    // An edit makes the file differ from what was compiled: stale, and the jump follows the edit.
    expect(screen.queryByText(/build problems may be outdated/)).not.toBeInTheDocument();
    insertAt(0, "% nueva línea\n");
    expect(await screen.findByText(/build problems may be outdated/)).toBeInTheDocument();
    expect(option("Undefined control sequence")).toHaveAccessibleName(/Potentially outdated/);
    act(() => view().dispatch({ selection: { anchor: 0 } }));
    await act(async () => fireEvent.click(option("Undefined control sequence")));
    await waitFor(() => expect(view().state.selection.main.head).toBe(view().state.doc.line(3).from));
    // Undoing the edit brings back the compiled text: no longer stale.
    act(() => {
      const v = view();
      v.dispatch({ changes: { from: 0, to: "% nueva línea\n".length, insert: "" }, userEvent: "delete" });
    });
    await waitFor(() => expect(screen.queryByText(/build problems may be outdated/)).not.toBeInTheDocument());
  });

  it("a missing \\input and a missing tool are listed without a location and are not links", async () => {
    await renderWorkspace();
    await openFile("main.tex");
    setLine(4, "\\input{capítulos/falta}");
    await build();
    const missing = await screen.findByRole("option", { name: /File `capítulos\/falta\.tex' not found/ });
    expect(missing).toHaveAccessibleName(/, No location, Build$/);
    expect(missing).toHaveTextContent("l.4 \\input{capítulos/falta}");
    expect(within(missing).queryByText(/Ln \d/)).not.toBeInTheDocument();
    expect(screen.getByRole("group", { name: /No location/ })).toBeInTheDocument();
    // Not a link: activating it opens nothing and moves nothing.
    const head = view().state.selection.main.head;
    await act(async () => fireEvent.keyDown(missing, { key: "Enter" }));
    await act(async () => fireEvent.click(missing));
    expect(screen.getByRole("tab", { name: /main\.tex/, selected: true })).toBeInTheDocument();
    expect(view().state.selection.main.head).toBe(head);
    expect(useBuildDiagnostics.getState().items).toHaveLength(1);

    // A tool missing before latexmk runs: the reason, unlocated, worded by the UI.
    setLine(4, "\\input{capítulos/intro}");
    mockBuildFailure.next = { errorCode: "TOOL_MISSING", failedTool: "biber" };
    await build();
    const tool = await screen.findByRole("option", { name: /biber wasn't found/ });
    expect(tool).toHaveAccessibleName(/^Error: The build stopped: biber wasn't found .*, No location, Build$/);
    expect(screen.queryByRole("option", { name: /not found\./ })).not.toBeInTheDocument();
    // The text filter matches what the row shows (the localized wording).
    fireEvent.change(screen.getByRole("searchbox", { name: "Filter problems" }), { target: { value: "biber wasn" } });
    expect(within(problems()).getAllByRole("option")).toHaveLength(1);
    fireEvent.change(screen.getByRole("searchbox", { name: "Filter problems" }), { target: { value: "" } });
  });

  it("a new Build replaces the previous Build's diagnostics, never the language server's; a canceled one keeps them", async () => {
    const server = testServer({
      diagnose: (_uri, text) =>
        text.includes("\\section")
          ? [
              {
                range: { start: { line: 0, character: 1 }, end: { line: 0, character: 8 } },
                severity: 2,
                message: "LSP note",
              },
            ]
          : [],
    });
    await renderWorkspace({ handlers: server.handlers });
    await waitFor(() => expect(lspConnection()).not.toBeNull());
    await openFile("capítulos/intro.tex");
    await screen.findByRole("option", { name: /LSP note/ });
    setLine(2, "\\noExisteAqui");
    await build();
    await screen.findByRole("option", { name: /Undefined control sequence/ });
    // Both sources, each labeled; counters include both.
    expect(option("LSP note")).toHaveAccessibleName(/TexLab$/);
    expect(screen.getByRole("button", { name: "TexLab (1)" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "Build (1)" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /Problems/ })).toHaveTextContent("2");

    // Source filter.
    fireEvent.click(screen.getByRole("button", { name: "Build (1)" }));
    expect(within(problems()).getAllByRole("option")).toHaveLength(1);
    expect(option("LSP note")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Build (1)" }));
    fireEvent.click(screen.getByRole("button", { name: "TexLab (1)" }));
    expect(
      within(problems())
        .getAllByRole("option")
        .map((o) => o.getAttribute("aria-label")),
    ).toEqual([expect.stringMatching(/Undefined control sequence/)]);
    fireEvent.click(screen.getByRole("button", { name: "TexLab (1)" }));

    // A canceled Build sends nothing: the previous Build's diagnostics stay.
    Object.assign(mockBuildTiming, { running: 2000 });
    const previous = useBuildDiagnostics.getState().build?.buildId;
    await act(async () => {
      await requestBuild("manual");
    });
    await waitFor(() => expect(useBuild.getState().status?.state).toBe("running"));
    await act(async () => {
      await cancelBuild();
    });
    await waitFor(() => expect(useBuild.getState().status?.last?.status).toBe("canceled"));
    expect(useBuildDiagnostics.getState().build?.buildId).toBe(previous);
    expect(option("Undefined control sequence")).toBeInTheDocument();

    // Fixed: the next Build clears the Build's errors; the LSP one is untouched.
    Object.assign(mockBuildTiming, { running: 40 });
    setLine(2, "Fixed.");
    await build();
    await waitFor(() =>
      expect(screen.queryByRole("option", { name: /Undefined control sequence/ })).not.toBeInTheDocument(),
    );
    expect(option("LSP note")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Build (0)" })).toBeInTheDocument();
    expect(server.docs.has(toUri(ROOT, "capítulos/intro.tex"))).toBe(true);
  });

  it("keyboard navigation and focus across both sources; accessible; Spanish strings", async () => {
    await renderWorkspace();
    await openFile("main.tex");
    setLine(2, "\\cite{nadie}");
    setLine(4, "\\input{capítulos/intro}\\noExisteTampoco");
    await build();
    const rows = await waitFor(() => {
      const r = within(problems()).getAllByRole("option");
      expect(r).toHaveLength(2);
      return r;
    });
    // Sorted by position; one tab stop; arrows move.
    expect(rows.map((r) => r.getAttribute("aria-label"))).toEqual([
      expect.stringMatching(/^Warning: LaTeX Warning: Citation `nadie' .*, ≈ Ln 2, Build$/),
      expect.stringMatching(/^Error: Undefined control sequence\., Ln 4, Col 1, Build$/),
    ]);
    expect(rows[0]).toHaveAttribute("tabindex", "0");
    expect(rows[1]).toHaveAttribute("tabindex", "-1");
    (rows[0] as HTMLElement).focus();
    fireEvent.keyDown(rows[0] as HTMLElement, { key: "End" });
    expect(rows[1]).toHaveFocus();
    fireEvent.keyDown(rows[1] as HTMLElement, { key: "Home" });
    expect(rows[0]).toHaveFocus();
    // Approximate locations say so.
    expect(within(rows[0] as HTMLElement).getByText("≈ Ln 2")).toHaveAttribute(
      "title",
      expect.stringMatching(/Approximate location/),
    );
    const a11y = await axe.run(screen.getByRole("region", { name: "Bottom panel" }), {
      rules: { "color-contrast": { enabled: false } },
    });
    expect(a11y.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`)).toEqual([]);

    act(() => useSettings.setState({ language: "es" }));
    expect(await screen.findByRole("button", { name: "Compilación (2)" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "TexLab (0)" })).toBeInTheDocument();
    expect(option("Citation")).toHaveAccessibleName(/^Advertencia: .*≈ Lín\. 2, Compilación$/);
    expect(screen.getByRole("tab", { name: /Registro de compilación/ })).toBeInTheDocument();
    act(() => useSettings.setState({ language: "en" }));
  });

  it("a problem both sources report is shown once, and hiding one source never hides the other's", async () => {
    const citation = "LaTeX Warning: Citation `nadie' on page 1 undefined on input line 2.";
    const server = testServer({
      diagnose: (uri, text) =>
        uri.endsWith("main.tex") && text.includes("\\cite{nadie}")
          ? [
              {
                range: { start: { line: 1, character: 0 }, end: { line: 1, character: 5 } },
                severity: 2,
                message: citation,
              },
            ]
          : [],
    });
    await renderWorkspace({ handlers: server.handlers });
    await waitFor(() => expect(lspConnection()).not.toBeNull());
    await openFile("main.tex");
    setLine(2, "\\cite{nadie}");
    await build();
    await waitFor(() => expect(screen.getByRole("button", { name: "Build (1)" })).toBeInTheDocument());
    await screen.findByRole("button", { name: "TexLab (1)" });
    // Same severity, place and text: one row; each source still counts it.
    expect(within(problems()).getAllByRole("option")).toHaveLength(1);
    expect(screen.getByRole("tab", { name: /Problems/ })).toHaveAccessibleName(/1 problems/);
    fireEvent.click(screen.getByRole("button", { name: "TexLab (1)" }));
    expect(option("Citation")).toHaveAccessibleName(/Build$/);
    expect(screen.getByRole("button", { name: "Warnings (1)" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "TexLab (1)" }));
    fireEvent.click(screen.getByRole("button", { name: "Build (1)" }));
    expect(option("Citation")).toHaveAccessibleName(/TexLab$/);
    fireEvent.click(screen.getByRole("button", { name: "Build (1)" }));
  });

  it("only a manual Build's failure, or the first of a streak of automatic ones, moves the bottom panel", async () => {
    await renderWorkspace();
    await openFile("main.tex");
    setLine(4, "\\input{capítulos/intro}\\noExisteAqui");
    const auto = async () => {
      const before = useBuild.getState().status?.last?.buildId;
      await act(async () => {
        await requestBuild("auto");
      });
      await waitFor(() => expect(useBuild.getState().status?.last?.buildId).not.toBe(before), { timeout: 5000 });
      await waitFor(() =>
        expect(useBuildDiagnostics.getState().build?.buildId).toBe(useBuild.getState().status?.last?.buildId),
      );
    };
    act(() => useWorkspaceUi.setState({ bottomTab: "refs" }));
    await auto();
    expect(useWorkspaceUi.getState().bottomTab).toBe("problems");
    // Still failing after the next save: the panel stays where the user put it.
    act(() => useWorkspaceUi.setState({ bottomTab: "refs" }));
    await auto();
    expect(useWorkspaceUi.getState().bottomTab).toBe("refs");
    // A manual Build's failure is always shown.
    await build();
    await waitFor(() => expect(useWorkspaceUi.getState().bottomTab).toBe("problems"));
  });
});

describe("Presentation dedupe (M4-04)", () => {
  it("includes the column: two diagnostics on one line at different columns both show", () => {
    const at = (character: number) => ({
      path: "a.tex",
      range: { start: { line: 3, character }, end: { line: 3, character } },
    });
    const d = (id: string, character: number, source: "lsp" | "build" = "lsp") => ({
      id,
      source,
      severity: "warning" as const,
      message: "Unused label",
      location: at(character),
      stale: false,
    });
    expect(dedupeDiagnostics([d("1", 2), d("2", 9)]).map((x) => x.id)).toEqual(["1", "2"]);
    expect(dedupeDiagnostics([d("1", 2), d("2", 2, "build")]).map((x) => x.id)).toEqual(["1"]);
  });
});
