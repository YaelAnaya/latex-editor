import { afterEach, describe, expect, it } from "vitest";
import { failureTab, useBuildDiagnostics } from "@/features/diagnostics/buildDiagnostics";
import type { PdfDocument } from "./pdfjs";
import { closeSearch, documentChanged, openSearch, search, step, useSearch } from "./searchStore";

// M5-02 review: an open search and a new PDF of the same Main Document. The
// query runs again silently: the current match stays, nothing asks the view
// to scroll, and the matches name the document they were found in.

/** A document whose page `i` says `texts[i]`. */
const docOf = (texts: string[]): PdfDocument => ({
  numPages: texts.length,
  getPage: async (n) => ({
    getViewport: ({ scale }) => ({ width: 612 * scale, height: 792 * scale }),
    render: () => ({ promise: Promise.resolve(), cancel: () => {} }),
    cleanup: () => true,
    getTextContent: async () => ({ items: [{ str: texts[n - 1] ?? "" }] }),
  }),
});

const settle = async () => {
  for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
};

afterEach(() => closeSearch());

describe("search across a PDF update (M5-02)", () => {
  it("the user's search goes to the first match from the page in view; Enter moves and goes", async () => {
    const doc = docOf(["alpha", "alpha", "beta alpha", "alpha"]);
    openSearch();
    const before = useSearch.getState().reveal;
    await search(doc, "alpha", 2);
    expect(useSearch.getState()).toMatchObject({ current: 2, doc, running: false });
    expect(useSearch.getState().reveal).toBe(before + 1);
    step(1);
    expect(useSearch.getState()).toMatchObject({ current: 3, reveal: before + 2 });
  });

  it("a new PDF of the same Main Document keeps the current match and never asks to scroll", async () => {
    const old = docOf(["alpha", "alpha", "alpha", "alpha"]);
    openSearch();
    await search(old, "alpha", 0);
    step(1);
    step(1);
    const { reveal } = useSearch.getState();
    expect(useSearch.getState().current).toBe(2);
    const next = docOf(["alpha", "alpha", "alpha x", "alpha"]);
    documentChanged(next, 0, true);
    // While it runs, the old matches (of the old document) stay as they were.
    expect(useSearch.getState().doc).toBe(old);
    await settle();
    expect(useSearch.getState()).toMatchObject({ current: 2, doc: next, running: false, reveal });
    expect(useSearch.getState().matches).toHaveLength(4);
  });

  it("fewer matches in the new PDF: the current index is clamped; another Main Document starts from the page in view", async () => {
    openSearch();
    await search(docOf(["a", "a", "a", "a"]), "a", 0);
    step(-1);
    expect(useSearch.getState().current).toBe(3);
    const { reveal } = useSearch.getState();
    documentChanged(docOf(["a", "a"]), 0, true);
    await settle();
    expect(useSearch.getState()).toMatchObject({ current: 1, reveal });
    documentChanged(docOf(["b", "a", "a"]), 2, false);
    await settle();
    expect(useSearch.getState()).toMatchObject({ current: 1, reveal });
  });
});

describe("failed banner action (M5-02 review)", () => {
  it("names where it goes: the Build log when that Build's failure is explained there", () => {
    useBuildDiagnostics.setState({
      build: { buildId: "b1", status: "failed", errorCode: "TIMEOUT", failedTool: null, explainedIn: "log" },
    });
    expect(failureTab("b1")).toBe("log");
    useBuildDiagnostics.setState({
      build: { buildId: "b2", status: "failed", errorCode: "TOOL_FAILED", failedTool: null, explainedIn: "problems" },
    });
    expect(failureTab("b2")).toBe("problems");
    // A Build whose diagnostics aren't the ones shown (a rejected candidate): the log.
    expect(failureTab("b1")).toBe("log");
    // No PDF yet: Problems.
    expect(failureTab(null)).toBe("problems");
  });
});
