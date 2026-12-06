import { describe, expect, it } from "vitest";
import { type Cell, escapeText, MAX_COLS, MAX_ROWS, serializeTable, TableError, type TableModel } from "../src/table";
import { compile, findGhostscript, findPdflatex, firstError } from "./tex";

const t = (...xs: string[]): Cell[] => xs.map((text) => ({ text }));

const BASE: TableModel = {
  rows: [t("Item", "Cost ($)", "Note"), t("A & B", "50%", "x_1^2"), t("{set}", "#3", "~home\\dir")],
  align: ["l", "c", "r"],
  style: "booktabs",
  header: true,
  caption: "Costs & notes",
  label: "tab:costs",
};

describe("escapeText", () => {
  it.each([
    ["&", "\\&"],
    ["%", "\\%"],
    ["$", "\\$"],
    ["#", "\\#"],
    ["_", "\\_"],
    ["{", "\\{"],
    ["}", "\\}"],
    ["~", "\\textasciitilde{}"],
    ["^", "\\textasciicircum{}"],
    ["\\", "\\textbackslash{}"],
    ["<", "\\textless{}"],
    [">", "\\textgreater{}"],
    ["|", "\\textbar{}"],
  ])("escapes %s", (input, expected) => {
    expect(escapeText(input)).toBe(expected);
  });

  it("escapes every special in one string, character by character (no double escaping)", () => {
    expect(escapeText("\\&%$#_{}~^")).toBe(
      "\\textbackslash{}\\&\\%\\$\\#\\_\\{\\}\\textasciitilde{}\\textasciicircum{}",
    );
    // An already-escaped sequence is text, not LaTeX: it is escaped again on purpose.
    expect(escapeText("\\&")).toBe("\\textbackslash{}\\&");
  });

  it("keeps Unicode and replaces tabs/control characters with spaces", () => {
    expect(escapeText("Ñandú é 😀")).toBe("Ñandú é 😀");
    expect(escapeText("a\tb\u0007c")).toBe("a b c");
  });

  it("rejects structural newlines", () => {
    for (const nl of ["a\nb", "a\rb", "a\u2028b"]) expect(() => escapeText(nl)).toThrow(TableError);
  });
});

describe("serializeTable (golden)", () => {
  it("booktabs + header + caption + label", () => {
    const r = serializeTable(BASE);
    expect(r.latex).toBe(
      [
        "\\begin{table}[htbp]",
        "  \\centering",
        "  \\begin{tabular}{lcr}",
        "    \\toprule",
        "    Item & Cost (\\$) & Note \\\\",
        "    \\midrule",
        "    A \\& B & 50\\% & x\\_1\\textasciicircum{}2 \\\\",
        "    \\{set\\} & \\#3 & \\textasciitilde{}home\\textbackslash{}dir \\\\",
        "    \\bottomrule",
        "  \\end{tabular}",
        "  \\caption{Costs \\& notes}",
        "  \\label{tab:costs}",
        "\\end{table}",
        "",
      ].join("\n"),
    );
    expect(r.warnings).toEqual([{ kind: "package", name: "booktabs" }]);
  });

  it("grid without float", () => {
    const r = serializeTable({ ...BASE, style: "grid", caption: undefined, label: undefined });
    expect(r.latex).toBe(
      [
        "\\begin{tabular}{|l|c|r|}",
        "  \\hline",
        "  Item & Cost (\\$) & Note \\\\",
        "  \\hline",
        "  A \\& B & 50\\% & x\\_1\\textasciicircum{}2 \\\\",
        "  \\hline",
        "  \\{set\\} & \\#3 & \\textasciitilde{}home\\textbackslash{}dir \\\\",
        "  \\hline",
        "\\end{tabular}",
        "",
      ].join("\n"),
    );
    expect(r.warnings).toEqual([]);
  });

  it("plain with and without header", () => {
    const m = { ...BASE, style: "plain" as const, caption: undefined, label: undefined };
    expect(serializeTable(m).latex).toBe(
      "\\begin{tabular}{lcr}\n  Item & Cost (\\$) & Note \\\\\n  \\hline\n  A \\& B & 50\\% & x\\_1\\textasciicircum{}2 \\\\\n  \\{set\\} & \\#3 & \\textasciitilde{}home\\textbackslash{}dir \\\\\n\\end{tabular}\n",
    );
    expect(serializeTable({ ...m, header: false }).latex).not.toContain("\\hline");
  });

  it("is deterministic (same model, cloned model → identical bytes)", () => {
    const a = serializeTable(BASE).latex;
    const b = serializeTable(structuredClone(BASE)).latex;
    expect(a).toBe(b);
    expect(serializeTable(BASE).latex).toBe(a);
  });

  it("protects a first-column cell starting with [ or * from the \\\\ look-ahead", () => {
    const r = serializeTable({ rows: [t("a", "b"), t("[1] ref", "x"), t("*star", "[ok]")], align: ["l", "l"], style: "plain", header: false });
    expect(r.latex).toContain("  {}[1] ref & x \\\\");
    expect(r.latex).toContain("  {}*star & [ok] \\\\");
  });

  it("raw cells are verbatim with a warning; unicode outside Latin warns", () => {
    const r = serializeTable({
      rows: [[{ text: "$\\alpha$", raw: true }, { text: "日本" }]],
      align: ["c", "c"],
      style: "plain",
      header: false,
    });
    expect(r.latex).toContain("$\\alpha$ & 日本 \\\\");
    expect(r.warnings).toEqual([
      { kind: "raw-cell", row: 0, col: 0 },
      { kind: "unicode", row: 0, col: 1, char: "日" },
    ]);
  });
});

describe("serializeTable (validation)", () => {
  const grid = (rows: number, cols: number): TableModel => ({
    rows: Array.from({ length: rows }, (_, i) => Array.from({ length: cols }, (_, j) => ({ text: `${i},${j}` }))),
    align: Array.from({ length: cols }, () => "l" as const),
    style: "grid",
    header: true,
  });
  const code = (f: () => unknown) => {
    try {
      f();
    } catch (e) {
      return (e as TableError).code;
    }
    return "ok";
  };

  it("50×20 is accepted, 51 rows or 21 columns rejected", () => {
    expect(code(() => serializeTable(grid(MAX_ROWS, MAX_COLS)))).toBe("ok");
    expect(code(() => serializeTable(grid(MAX_ROWS + 1, 2)))).toBe("too-many-rows");
    expect(code(() => serializeTable(grid(2, MAX_COLS + 1)))).toBe("too-many-cols");
  });

  it("rejects empty, ragged rows, newline cells (text and raw) and bad labels", () => {
    expect(code(() => serializeTable({ ...grid(1, 1), rows: [] }))).toBe("empty");
    expect(code(() => serializeTable({ ...grid(2, 2), rows: [t("a", "b"), t("c")] }))).toBe("ragged-row");
    expect(code(() => serializeTable({ ...grid(1, 1), rows: [t("a\nb")] }))).toBe("newline-in-cell");
    expect(code(() => serializeTable({ ...grid(1, 1), rows: [[{ text: "a \\\\\n b", raw: true }]] }))).toBe("newline-in-cell");
    for (const label of ["has space", "tab:{x}", "a\\b", "1abc", "", "a%b"]) {
      expect(code(() => serializeTable({ ...grid(1, 1), label }))).toBe("bad-label");
    }
    expect(code(() => serializeTable({ ...grid(1, 1), label: "tab:results-2.a_b" }))).toBe("ok");
  });
});

const pdflatex = findPdflatex();
const SPECIALS = "& % $ # _ { } ~ ^ \\ < > |";

const TRICKY: TableModel = {
  rows: [
    t("Specials", "Text", "Accents"),
    t(SPECIALS, "100% of $5 & #1", "Ñandú café"),
    t("[1] first", "x_1^2", "~/dir\\file"),
    t("*star", "{braced}", "a<b>c|d"),
  ],
  align: ["l", "c", "r"],
  style: "booktabs",
  header: true,
  caption: "All specials: & % $ # _ { } ~ ^ \\",
  label: "tab:tricky",
};

function doc(body: string, preamble = "\\usepackage[T1]{fontenc}\n\\usepackage{lmodern}\n\\usepackage{booktabs}") {
  return `\\documentclass{article}\n${preamble}\n\\pdfgentounicode=1\n\\input{glyphtounicode}\n\\begin{document}\n${body}\nSee Table~\\ref{tab:tricky}.\n\\end{document}\n`;
}

describe.skipIf(!pdflatex)("real pdflatex compile", () => {
  it("compiles the tricky table in all three styles and every cell's text survives (T1)", () => {
    const body = (["booktabs", "grid", "plain"] as const)
      .map((style, i) => serializeTable({ ...TRICKY, style, label: i === 0 ? "tab:tricky" : `tab:t${i}` }).latex)
      .join("\n");
    const r = compile(doc(body), "table");
    expect(r.ok, firstError(r.log)).toBe(true);
    expect(r.log).not.toMatch(/Missing character|Undefined control sequence/);
    if (findGhostscript()) {
      expect(r.text ?? "").toContain("Specials");
      const flat = (r.text ?? "").replace(/\s+/g, "");
      for (const row of TRICKY.rows) for (const c of row) expect(flat, `cell ${JSON.stringify(c.text)}`).toContain(c.text.replace(/\s+/g, ""));
    }
  });

  it("compiles with the default OT1 encoding too (escapes use text commands available in OT1)", () => {
    const r = compile(doc(serializeTable(TRICKY).latex, "\\usepackage{booktabs}"), "ot1");
    expect(r.ok, firstError(r.log)).toBe(true);
  });

  it("without the {} guard, a first-column '*' cell is silently eaten by \\\\* (control)", () => {
    const unguarded = serializeTable({ rows: [t("a"), t("*star")], align: ["l"], style: "plain", header: false, label: "tab:tricky" }).latex.replace("{}*star", "*star");
    const r = compile(doc(unguarded), "control");
    expect(r.ok).toBe(true);
    if (findGhostscript()) {
      expect(r.text ?? "").toContain("star");
      expect(r.text ?? "").not.toContain("*star");
    }
  });

  it("finding: an emoji cell warns and does not compile with pdflatex", () => {
    const s = serializeTable({ rows: [t("ok 😀")], align: ["l"], style: "plain", header: false, label: "tab:tricky" });
    expect(s.warnings.some((w) => w.kind === "unicode")).toBe(true);
    const r = compile(doc(s.latex), "emoji");
    expect(r.ok).toBe(false);
    expect(r.log).toMatch(/not set up for use with LaTeX/);
  });
});
