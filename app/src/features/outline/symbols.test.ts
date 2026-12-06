import { describe, expect, it } from "vitest";
import { activeSymbol, normalizeSymbols, type OutlineNode } from "./symbols";

const r = (sl: number, sc: number, el: number, ec: number) => ({
  start: { line: sl, character: sc },
  end: { line: el, character: ec },
});
const names = (nodes: OutlineNode[]): unknown =>
  nodes.map((n) => (n.children.length ? { [n.name]: names(n.children) } : n.name));

// Shapes recorded from TexLab 5.26 on tests/fixtures/multi-file/chapters/intro.tex
// (crates/infrastructure/tests/texlab_real.rs asserts them against the real server).
const hierarchical = [
  {
    name: "Introduction",
    detail: "sec:intro",
    kind: 2,
    deprecated: false,
    range: r(0, 0, 9, 39),
    selectionRange: r(1, 0, 1, 17),
    children: [
      {
        name: "Motivation",
        detail: "sec:motivation",
        kind: 2,
        deprecated: false,
        range: r(6, 0, 9, 39),
        selectionRange: r(7, 0, 7, 22),
        children: [],
      },
    ],
  },
];
const uri = "file:///p/chapters/intro.tex";
const flat = [
  { name: "Motivation", kind: 2, deprecated: false, location: { uri, range: r(6, 0, 9, 39) } },
  { name: "Equation", kind: 10, location: { uri, range: r(7, 0, 8, 5) } },
  { name: "Introduction", kind: 2, deprecated: false, location: { uri, range: r(0, 0, 9, 39) } },
  { name: "Other", kind: 2, location: { uri, range: r(10, 0, 12, 0) } },
];

describe("documentSymbol normalization (M3-05)", () => {
  it("keeps hierarchical DocumentSymbols as they are, with the full range and detail", () => {
    const nodes = normalizeSymbols(hierarchical) as OutlineNode[];
    expect(names(nodes)).toEqual([{ Introduction: ["Motivation"] }]);
    expect(nodes[0]).toMatchObject({
      id: "0",
      name: "Introduction",
      detail: "sec:intro",
      kind: 2,
      range: r(0, 0, 9, 39),
    });
    expect(nodes[0]?.children[0]?.id).toBe("0.0");
  });

  it("nests flat SymbolInformation by range containment, in document order", () => {
    const nodes = normalizeSymbols(flat) as OutlineNode[];
    expect(names(nodes)).toEqual([{ Introduction: [{ Motivation: ["Equation"] }] }, "Other"]);
  });

  it("drops malformed symbols and treats a non-list result as missing", () => {
    expect(normalizeSymbols(null)).toBeNull();
    expect(normalizeSymbols({})).toBeNull();
    expect(normalizeSymbols([])).toEqual([]);
    const nodes = normalizeSymbols([
      { name: "Bien", kind: 2, range: r(0, 0, 1, 0), children: [{ name: 3, range: r(0, 0, 0, 1) }] },
      { name: "Sin rango", kind: 2 },
      { name: "Al revés", kind: 2, range: { start: { line: 5, character: 2 }, end: { line: 1, character: 0 } } },
    ]) as OutlineNode[];
    expect(names(nodes)).toEqual(["Bien", "Al revés"]);
    expect(nodes[1]?.range).toEqual(r(5, 2, 5, 2));
  });

  it("finds the deepest symbol containing the cursor, or the last one before it", () => {
    const nodes = normalizeSymbols(flat) as OutlineNode[];
    expect(activeSymbol(nodes, { line: 2, character: 0 })?.name).toBe("Introduction");
    expect(activeSymbol(nodes, { line: 6, character: 3 })?.name).toBe("Motivation");
    expect(activeSymbol(nodes, { line: 8, character: 0 })?.name).toBe("Equation");
    // Between symbols: the one above.
    expect(activeSymbol(nodes, { line: 9, character: 50 })?.name).toBe("Equation");
    expect(activeSymbol(nodes, { line: 11, character: 0 })?.name).toBe("Other");
    expect(activeSymbol([], { line: 0, character: 0 })).toBeNull();
  });
});
