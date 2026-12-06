// TexLab completes command names only (`section`, `cite`), with no argument
// information. Commands that take mandatory arguments get their braces on
// accept; the list covers the common ones, and user macros are read from their
// definitions (`\newcommand{\name}[2]`).

/** Built-in and common package commands with one mandatory argument. */
const ONE = [
  // sectioning (starred forms too)
  "part",
  "chapter",
  "section",
  "subsection",
  "subsubsection",
  "paragraph",
  "subparagraph",
  // text styles
  "textbf",
  "textit",
  "texttt",
  "textsf",
  "textrm",
  "textsc",
  "textup",
  "textmd",
  "textsl",
  "textnormal",
  "emph",
  "underline",
  "textsuperscript",
  "textsubscript",
  "mbox",
  "fbox",
  "text",
  // math
  "mathbf",
  "mathrm",
  "mathit",
  "mathsf",
  "mathtt",
  "mathcal",
  "mathbb",
  "mathfrak",
  "mathscr",
  "boldsymbol",
  "operatorname",
  "sqrt",
  "hat",
  "bar",
  "vec",
  "tilde",
  "dot",
  "ddot",
  "overline",
  "underbrace",
  "overbrace",
  // references, citations, labels
  "label",
  "ref",
  "eqref",
  "pageref",
  "autoref",
  "nameref",
  "cref",
  "Cref",
  "cite",
  "citep",
  "citet",
  "parencite",
  "textcite",
  "autocite",
  "footcite",
  "nocite",
  "citeauthor",
  "citeyear",
  // files and structure
  "include",
  "input",
  "includeonly",
  "subfile",
  "includegraphics",
  "usepackage",
  "RequirePackage",
  "documentclass",
  "bibliography",
  "bibliographystyle",
  "addbibresource",
  "begin",
  "end",
  // front matter and floats
  "title",
  "author",
  "date",
  "thanks",
  "caption",
  "footnote",
  "footnotetext",
  "marginpar",
  "url",
  "hspace",
  "vspace",
  "phantom",
  "hphantom",
  "vphantom",
  "pagestyle",
  "thispagestyle",
  "pagenumbering",
  "setlength",
];
/** Commands with two mandatory arguments. */
const TWO = [
  "frac",
  "dfrac",
  "tfrac",
  "binom",
  "href",
  "newcommand",
  "renewcommand",
  "providecommand",
  "setcounter",
  "addtocounter",
  "textcolor",
  "colorbox",
  "stackrel",
  "overset",
  "underset",
];
/** After these the argument itself is completed (keys, labels, files, packages, environments). */
const COMPLETES_ARGUMENT = new Set([
  "ref",
  "eqref",
  "pageref",
  "autoref",
  "nameref",
  "cref",
  "Cref",
  "cite",
  "citep",
  "citet",
  "parencite",
  "textcite",
  "autocite",
  "footcite",
  "nocite",
  "citeauthor",
  "citeyear",
  "include",
  "input",
  "includeonly",
  "subfile",
  "includegraphics",
  "usepackage",
  "RequirePackage",
  "documentclass",
  "bibliography",
  "addbibresource",
  "begin",
  "end",
]);

const builtin = new Map<string, number>([...ONE.map((c) => [c, 1] as const), ...TWO.map((c) => [c, 2] as const)]);

/** `\newcommand{\name}[n]`, `\renewcommand\name[n]{…}`, `\DeclareRobustCommand…`, `\NewDocumentCommand{\name}{m m}`. */
export function userMacroArgs(text: string): Map<string, number> {
  const out = new Map<string, number>();
  const plain = text.replace(/(^|[^\\])%.*$/gm, "$1"); // drop comments
  const def = /\\(?:re|provide)?newcommand\*?\s*\{?\s*\\([A-Za-z@]+)\s*\}?\s*(?:\[\s*(\d)\s*\])?/g;
  for (const m of plain.matchAll(def)) out.set(m[1] as string, Number(m[2] ?? 0));
  const robust = /\\DeclareRobustCommand\*?\s*\{?\s*\\([A-Za-z@]+)\s*\}?\s*(?:\[\s*(\d)\s*\])?/g;
  for (const m of plain.matchAll(robust)) out.set(m[1] as string, Number(m[2] ?? 0));
  // xparse: the argument spec has nested braces (`O{default} m`), so read it balanced.
  const xparse = /\\(?:New|Renew|Provide|Declare)DocumentCommand\s*\{?\s*\\([A-Za-z@]+)\s*\}?\s*\{/g;
  for (const m of plain.matchAll(xparse)) {
    const spec = balanced(plain, (m.index ?? 0) + m[0].length);
    if (spec === null) continue;
    const tokens = spec
      .replace(/\{[^{}]*\}/g, "")
      .split(/\s+/)
      .filter(Boolean);
    out.set(m[1] as string, tokens.filter((t) => /^[mrRvb]/.test(t)).length);
  }
  return out;
}

/** The text from `start` up to the brace closing the group opened just before it. */
function balanced(text: string, start: number): string | null {
  let depth = 1;
  for (let i = start; i < text.length && i < start + 200; i++) {
    if (text[i] === "{") depth += 1;
    else if (text[i] === "}" && --depth === 0) return text.slice(start, i);
  }
  return null;
}

/** How many brace pairs follow the command (0 for none); `name*` counts as `name`. */
export function argCount(name: string, user: Map<string, number>): number {
  const base = name.endsWith("*") ? name.slice(0, -1) : name;
  return user.get(base) ?? builtin.get(base) ?? 0;
}

/** Whether accepting the command should open completion for its argument. */
export const completesArgument = (name: string) =>
  COMPLETES_ARGUMENT.has(name.endsWith("*") ? name.slice(0, -1) : name);
