import { diagnosticCount, forEachDiagnostic } from "@codemirror/lint";
import type { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { describe, expect, it } from "vitest";
import { useEditor } from "@/features/editor/editorStore";
import { getBuffer } from "@/features/editor/registry";
import { lspConnection } from "@/features/lsp/client";
import { toUri } from "@/features/lsp/uri";
import { renderWorkspace } from "@/test-utils";
import { useProblemsUi } from "./ProblemsPanel";
import { clampPosition, clampRange } from "./reveal";
import { useDiagnostics } from "./store";
import { type LspDiag, ROOT, testServer } from "./testServer";

// jsdom has no layout: scrolling a position into view measures text ranges.
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
Range.prototype.getBoundingClientRect ??= () => new DOMRect();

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
const uri = (path: string) => toUri(ROOT, path);
const connected = () => waitFor(() => expect(lspConnection()).not.toBeNull());
const marks = (state: EditorState) => {
  const out: { from: number; to: number; severity: string; message: string; stale: boolean }[] = [];
  forEachDiagnostic(state, (d, from, to) =>
    out.push({ from, to, severity: d.severity, message: d.message, stale: !!d.markClass?.includes("cm-lsp-stale") }),
  );
  return out;
};
const at = (line: number, character: number, endCharacter = character + 1) => ({
  start: { line, character },
  end: { line, character: endCharacter },
});
const problems = () => screen.getByRole("listbox", { name: "Problems" });
const option = (text: RegExp | string) => within(problems()).getByRole("option", { name: new RegExp(text) });

/** Undefined control sequences `\oops`, like TexLab's undefined-reference checks. */
const oops = (_uri: string, text: string): LspDiag[] => {
  const out: LspDiag[] = [];
  text.split("\n").forEach((l, line) => {
    const i = l.indexOf("\\oops");
    if (i >= 0) out.push({ range: at(line, i, i + 5), severity: 1, message: "Undefined control sequence", code: 7 });
  });
  return out;
};

const reset = () => useProblemsUi.setState({ hidden: new Set(), query: "", selected: null });

describe("LSP diagnostics (M3-05)", () => {
  it("shows a server error as a lint mark and in Problems with its location, and jumps to it", async () => {
    reset();
    const server = testServer({ diagnose: oops });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    // Line 7 is the empty line after \end{document}.
    type("\\oops here\n");
    const row = await screen.findByRole("option", { name: /Undefined control sequence/ });
    expect(row).toHaveTextContent("Ln 7, Col 1");
    expect(row).toHaveAccessibleName(/^Error: Undefined control sequence/);
    expect(screen.getByRole("group", { name: /main\.tex/ })).toBeInTheDocument();
    const doc = view().state.doc;
    const from = doc.line(7).from;
    expect(marks(view().state)).toEqual([
      { from, to: from + 5, severity: "error", message: "Undefined control sequence", stale: false },
    ]);
    // The gutter shows it too (not only color: an icon marker).
    expect(document.querySelector(".cm-lint-marker-error")).not.toBeNull();
    expect(screen.getByRole("tab", { name: /Problems/ })).toHaveTextContent("1");

    act(() => view().dispatch({ selection: { anchor: 0 } }));
    await act(async () => fireEvent.keyDown(row, { key: "Enter" }));
    await waitFor(() => expect(view().state.selection.main.head).toBe(from));
    expect(view().hasFocus).toBe(true);
  });

  it("an edit marks diagnostics potentially stale until the server publishes again", async () => {
    reset();
    const server = testServer({ diagnose: oops });
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    type("\\oops\n");
    await screen.findByRole("option", { name: /Undefined control sequence/ });
    expect(screen.queryByText("Potentially outdated")).not.toBeInTheDocument();

    server.hold();
    type("% más texto\n", 0);
    // Right away, before the edit even reaches the server.
    expect(await screen.findByText("Potentially outdated")).toBeInTheDocument();
    expect(screen.getByText(/may be outdated/)).toBeInTheDocument();
    expect(option("Undefined control sequence")).toHaveAccessibleName(/Potentially outdated/);
    // The mark followed the edit and is drawn as stale.
    await waitFor(() => expect(marks(view().state)[0]?.stale).toBe(true));
    const doc = view().state.doc;
    expect(marks(view().state)[0]?.from).toBe(doc.line(8).from);
    // Synced, but the server hasn't checked it: still stale.
    await waitFor(() => expect(server.docs.get(uri("main.tex"))?.text).toBe(doc.toString()));
    await new Promise((r) => setTimeout(r, 100));
    expect(screen.getByText("Potentially outdated")).toBeInTheDocument();

    act(() => server.release());
    await waitFor(() => expect(screen.queryByText("Potentially outdated")).not.toBeInTheDocument());
    expect(option("Undefined control sequence")).toHaveTextContent("Ln 8, Col 1");
    expect(marks(view().state)[0]).toMatchObject({ from: doc.line(8).from, stale: false });
  });

  it("a publish for an older version is not taken as current; one for the current version is", async () => {
    reset();
    const server = testServer();
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    const u = uri("main.tex");
    const version = () => lspConnection()?.workspace.getFile(u)?.version ?? -1;
    await waitFor(() => expect(server.docs.has(u)).toBe(true));
    const v1 = version();
    act(() => server.publish(u, [{ range: at(0, 1), severity: 2, message: "Current A" }], v1));
    await screen.findByRole("option", { name: /Current A/ });

    type("x", 0);
    await waitFor(() => expect(version()).toBeGreaterThan(v1));
    act(() => server.publish(u, [{ range: at(0, 1), severity: 1, message: "Old B" }], v1));
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByRole("option", { name: /Old B/ })).not.toBeInTheDocument();
    expect(option("Current A")).toHaveAccessibleName(/Potentially outdated/);
    expect(marks(view().state).map((m) => m.message)).toEqual(["Current A"]);

    act(() => server.publish(u, [{ range: at(0, 1), severity: 1, message: "Fresh C" }], version()));
    await screen.findByRole("option", { name: /Fresh C/ });
    expect(screen.queryByRole("option", { name: /Current A/ })).not.toBeInTheDocument();
    expect(screen.queryByText("Potentially outdated")).not.toBeInTheDocument();
  });

  it("ignores diagnostics for URIs outside the Project and clamps out-of-range positions", async () => {
    reset();
    const server = testServer();
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("main.tex");
    await waitFor(() => expect(server.docs.has(uri("main.tex"))).toBe(true));
    act(() => {
      server.publish("file:///Users/demo/otro/x.tex", [{ range: at(0, 0), message: "External" }]);
      server.publish("untitled:1", [{ range: at(0, 0), message: "Untitled" }]);
      server.publish(`${ROOT}../fuera.tex`, [{ range: at(0, 0), message: "Escaped" }]);
      server.publish(uri("main.tex"), [
        { range: { start: { line: 999, character: 4 }, end: { line: 1000, character: 9 } }, message: "Past EOF" },
        { range: { start: { line: 0, character: 500 }, end: { line: 0, character: -3 } }, message: "Wide" },
      ]);
    });
    const past = await screen.findByRole("option", { name: /Past EOF/ });
    expect(past).toHaveTextContent("Ln 7, Col 1");
    expect(option("Wide")).toHaveTextContent("Ln 1, Col 24");
    expect(screen.queryByText(/External|Untitled|Escaped/)).not.toBeInTheDocument();
    expect(Object.keys(useDiagnostics.getState().files)).toEqual(["main.tex"]);
    const len = view().state.doc.length;
    const firstLine = view().state.doc.line(1).length;
    expect(marks(view().state)).toEqual([
      expect.objectContaining({ from: firstLine, to: firstLine, message: "Wide" }),
      expect.objectContaining({ from: len, to: len, message: "Past EOF" }),
    ]);
  });

  it("keeps every file's diagnostics: hidden and closed files, tab switches, counters, filters", async () => {
    reset();
    const server = testServer();
    await renderWorkspace({ handlers: server.handlers });
    await connected();
    await openFile("capítulos/intro.tex");
    await openFile("main.tex");
    await waitFor(() => expect(server.docs.size).toBe(2));
    act(() => {
      server.publish(uri("main.tex"), [{ range: at(4, 0, 5), severity: 2, message: "Citation may be undefined" }]);
      // intro.tex is open but hidden; método.tex isn't open at all.
      server.publish(uri("capítulos/intro.tex"), [{ range: at(1, 6, 9), severity: 1, message: "Unmatched brace" }]);
      server.publish(uri("capítulos/método.tex"), [{ range: at(0, 9), severity: 3, message: "Unused label" }]);
    });
    await screen.findByRole("option", { name: /Unused label/ });
    const a11y = await axe.run(screen.getByRole("region", { name: "Bottom panel" }), {
      rules: { "color-contrast": { enabled: false } },
    });
    expect(a11y.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`)).toEqual([]);
    // The hidden buffer got its marks in its own state.
    expect(marks((getBuffer("capítulos/intro.tex") as { state: EditorState }).state)).toHaveLength(1);
    expect(diagnosticCount(view().state)).toBe(1);
    expect(screen.getByRole("tab", { name: /Problems/ })).toHaveTextContent("3");
    expect(screen.getByRole("tab", { name: /Problems/ })).toHaveAccessibleName(/3 problems: 1 errors, 1 warnings/);
    expect(screen.getByRole("button", { name: "Errors (1)" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "Warnings (1)" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Info (1)" })).toBeInTheDocument();
    // Sorted by path; the location is shown.
    expect(
      within(problems())
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual([
      expect.stringMatching(/Unmatched brace.*Ln 2, Col 7/),
      expect.stringMatching(/Unused label.*Ln 1, Col 10/),
      expect.stringMatching(/Citation may be undefined.*Ln 5, Col 1/),
    ]);

    // Severity filter and text filter.
    fireEvent.click(screen.getByRole("button", { name: "Errors (1)" }));
    expect(screen.getByRole("button", { name: "Errors (1)" })).toHaveAttribute("aria-pressed", "false");
    expect(within(problems()).getAllByRole("option")).toHaveLength(2);
    fireEvent.change(screen.getByRole("searchbox", { name: "Filter problems" }), { target: { value: "citation" } });
    expect(
      within(problems())
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual([expect.stringMatching(/Citation/)]);
    fireEvent.change(screen.getByRole("searchbox", { name: "Filter problems" }), { target: { value: "nada" } });
    expect(screen.getByText("No problems match the filters.")).toBeInTheDocument();
    fireEvent.change(screen.getByRole("searchbox", { name: "Filter problems" }), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Errors (1)" }));

    // Keyboard: the list has one tab stop; arrows move, Enter jumps into the hidden file.
    const first = option("Unmatched brace");
    expect(first).toHaveAttribute("tabindex", "0");
    first.focus();
    fireEvent.keyDown(first, { key: "ArrowDown" });
    expect(option("Unused label")).toHaveFocus();
    fireEvent.keyDown(option("Unused label"), { key: "ArrowUp" });
    expect(first).toHaveFocus();
    await act(async () => fireEvent.keyDown(first, { key: "Enter" }));
    await screen.findByRole("tab", { name: /intro\.tex/, selected: true });
    await waitFor(() => expect(view().state.selection.main.head).toBe(view().state.doc.line(2).from + 6));
    // Its marks came back with the tab.
    expect(diagnosticCount(view().state)).toBe(1);

    // A click opens a file that wasn't open.
    await act(async () => fireEvent.click(option("Unused label")));
    await screen.findByRole("tab", { name: /método\.tex/, selected: true });
    await waitFor(() => expect(view().state.selection.main.head).toBe(9));
    expect(marks(view().state)).toEqual([expect.objectContaining({ from: 9, severity: "info" })]);

    // Back to main.tex: its marks are still there.
    await openFile("main.tex");
    expect(marks(view().state)).toEqual([expect.objectContaining({ severity: "warning" })]);

    // An empty publish clears a file.
    act(() => server.publish(uri("main.tex"), []));
    await waitFor(() => expect(screen.queryByRole("option", { name: /Citation/ })).not.toBeInTheDocument());
    expect(diagnosticCount(view().state)).toBe(0);
  });
});

describe("Position clamping (M3-05)", () => {
  it("clamps lines and characters to the document and never reverses a range", async () => {
    const { Text } = await import("@codemirror/state");
    const doc = Text.of(["ab", "cde", ""]);
    expect(clampPosition(doc, { line: 1, character: 10 })).toEqual({ line: 1, character: 3 });
    expect(clampPosition(doc, { line: 9, character: 0 })).toEqual({ line: 2, character: 0 });
    expect(clampPosition(doc, { line: -1, character: -5 })).toEqual({ line: 0, character: 0 });
    expect(clampPosition(doc, { line: Number.NaN, character: 1 })).toEqual({ line: 0, character: 1 });
    expect(clampRange(doc, { start: { line: 1, character: 2 }, end: { line: 0, character: 0 } })).toEqual({
      start: { line: 1, character: 2 },
      end: { line: 1, character: 2 },
    });
    expect(clampRange(null, { start: { line: 4, character: -1 } })).toEqual({
      start: { line: 4, character: 0 },
      end: { line: 4, character: 0 },
    });
  });
});
