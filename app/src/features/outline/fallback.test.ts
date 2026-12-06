import { describe, expect, it } from "vitest";
import { fallbackOutline, parseHeadings } from "./fallback";
import type { OutlineNode } from "./symbols";

const titles = (text: string) => parseHeadings(text).map((h) => h.title);
const tree = (nodes: OutlineNode[]): unknown =>
  nodes.map((n) => (n.children.length ? { [n.name]: tree(n.children) } : n.name));

describe("Fallback section parser (M3-05)", () => {
  it("finds every sectioning level with its depth, starred or not", () => {
    const text = [
      "\\part{Uno}",
      "\\chapter{Capítulo}",
      "\\section{Sección}",
      "\\subsection*{Sin número}",
      "\\subsubsection{Más abajo}",
      "\\paragraph{Párrafo}",
      "\\subparagraph{Subpárrafo}",
      "\\section*{Agradecimientos}",
    ].join("\n");
    expect(parseHeadings(text).map((h) => [h.command, h.level, h.starred, h.title])).toEqual([
      ["part", 0, false, "Uno"],
      ["chapter", 1, false, "Capítulo"],
      ["section", 2, false, "Sección"],
      ["subsection", 3, true, "Sin número"],
      ["subsubsection", 4, false, "Más abajo"],
      ["paragraph", 5, false, "Párrafo"],
      ["subparagraph", 6, false, "Subpárrafo"],
      ["section", 2, true, "Agradecimientos"],
    ]);
  });

  it("uses the long title of \\section[short]{long} and keeps the short one as detail", () => {
    const [h] = parseHeadings("\\section[Corto]{Un título {muy} largo\n  en dos líneas}");
    expect(h).toMatchObject({ title: "Un título {muy} largo en dos líneas", short: "Corto" });
    expect(fallbackOutline("\\section [Corto] {Largo}")[0]).toMatchObject({ name: "Largo", detail: "Corto" });
    // Brackets inside braces don't end the optional argument.
    expect(parseHeadings("\\section[a {]} b]{T}")[0]).toMatchObject({ short: "a {]} b", title: "T" });
  });

  it("skips comments but not escaped percent signs", () => {
    const text = [
      "% \\section{Comentada}",
      "Texto % \\section{También comentada}",
      "50\\% \\section{Real después de \\%}",
      "\\\\% \\section{Comentada tras un salto de línea}",
      "\\section{Con % comentario dentro",
      "  sigue}",
    ].join("\n");
    expect(titles(text)).toEqual(["Real después de \\%", "Con sigue"]);
  });

  it("skips verbatim-like environments and inline verbatim", () => {
    const text = [
      "\\begin{verbatim}",
      "\\section{En verbatim}",
      "\\end{verbatim}",
      "\\begin{verbatim*}\\section{Estrella}\\end{verbatim*}",
      "\\begin{lstlisting}[language=TeX]",
      "\\chapter{En listing}",
      "\\end{lstlisting}",
      "\\begin{minted}{latex}",
      "\\section{En minted}",
      "\\end{minted}",
      "\\begin{comment}",
      "\\section{En comment}",
      "\\end{comment}",
      "\\verb|\\section{inline}| y \\verb*+\\section{x}+ y \\lstinline!\\section{y}!",
      "\\begin{itemize}\\item \\section{Visible}\\end{itemize}",
    ].join("\n");
    expect(titles(text)).toEqual(["Visible"]);
    // An unterminated verbatim hides the rest of the file (as LaTeX would).
    expect(titles("\\section{A}\n\\begin{verbatim}\n\\section{B}")).toEqual(["A"]);
  });

  it("ignores commands that aren't headings: no argument, macro parameters, similar names", () => {
    const text = [
      "\\newcommand{\\sec}[1]{\\section{#1}}",
      "\\sectionmark{Marca}",
      "\\section",
      "\\tableofcontents",
      "\\constructor{No}",
      "\\section{Sí}",
    ].join("\n");
    expect(titles(text)).toEqual(["Sí"]);
  });

  it("nests by level with ranges that run to the next heading at the same level or above", () => {
    const text = [
      "\\chapter{A}", // 0
      "\\section{A.1}", // 1
      "texto", // 2
      "\\subsection{A.1.a}", // 3
      "\\section{A.2}", // 4
      "\\chapter{B}", // 5
      "\\subsection{B.?}", // 6 (no section in between)
      "fin",
    ].join("\n");
    const nodes = fallbackOutline(text);
    expect(tree(nodes)).toEqual([{ A: [{ "A.1": ["A.1.a"] }, "A.2"] }, { B: ["B.?"] }]);
    const [a, b] = nodes as [OutlineNode, OutlineNode];
    expect(a.range).toEqual({ start: { line: 0, character: 0 }, end: { line: 4, character: 13 } });
    expect(a.children[0]?.range.start).toEqual({ line: 1, character: 0 });
    expect(a.children[0]?.range.end).toEqual({ line: 3, character: 18 });
    expect(b.range.end).toEqual({ line: 7, character: 3 });
    expect(a.children[0]?.children[0]?.id).toBe("0.0.0");
  });

  it("measures characters in UTF-16 code units, as LSP positions do", () => {
    const [h] = fallbackOutline("😀 é \\section{X}");
    expect(h?.range.start).toEqual({ line: 0, character: 5 });
  });

  it("finds nothing in a file without headings", () => {
    expect(fallbackOutline("\\documentclass{article}\n\\begin{document}\nHola\n\\end{document}\n")).toEqual([]);
  });
});
