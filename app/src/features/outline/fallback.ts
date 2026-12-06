// A limited section parser for when TexLab's hierarchy is insufficient or the
// server is unavailable (TRD §4, FR-10). Only sectioning commands of the
// given text: no macros, no \input, no global outline. It skips comments
// (`%`, but not `\%`), verbatim-like environments and inline verbatim, so
// headings shown there are not taken as structure. The UI labels its result.
import type { Position } from "@/features/diagnostics/store";
import { nest, type OutlineNode, type RawNode, SymbolKind, withIds } from "./symbols";

/** Sectioning commands by depth (\part is the top level). */
export const LEVELS = new Map([
  ["part", 0],
  ["chapter", 1],
  ["section", 2],
  ["subsection", 3],
  ["subsubsection", 4],
  ["paragraph", 5],
  ["subparagraph", 6],
]);

/** Environments whose body is not LaTeX (their contents are skipped). */
const VERBATIM = new Set([
  "verbatim",
  "verbatim*",
  "Verbatim",
  "Verbatim*",
  "BVerbatim",
  "LVerbatim",
  "lstlisting",
  "minted",
  "comment",
  "filecontents",
  "filecontents*",
  "alltt",
]);
/** Inline verbatim: the next character delimits the argument. */
const INLINE_VERBATIM = new Set(["verb", "verb*", "lstinline"]);

export interface Heading {
  command: string;
  level: number;
  starred: boolean;
  title: string;
  /** The optional `[short]` title. */
  short?: string;
  /** Offsets of the command's backslash and of the end of its title. */
  from: number;
  to: number;
}

const isLetter = (c: string | undefined) => !!c && /[A-Za-z@]/.test(c);

/** Reads a balanced group starting at `open` (`{` or `[`); returns its content and the offset after it. */
function group(text: string, at: number, open: "{" | "["): { body: string; end: number } | null {
  const close = open === "{" ? "}" : "]";
  if (text[at] !== open) return null;
  let depth = 0;
  let body = "";
  for (let i = at; i < text.length; i++) {
    const c = text[i] as string;
    if (c === "\\") {
      body += text.slice(i, i + 2);
      i += 1;
      continue;
    }
    if (c === "%") {
      // A comment inside the argument: skip to the end of the line.
      const nl = text.indexOf("\n", i);
      if (nl < 0) return null;
      i = nl;
      continue;
    }
    if (open === "[" && c === "{") {
      // Braces protect brackets inside an optional argument.
      const inner = group(text, i, "{");
      if (!inner) return null;
      body += text.slice(i, inner.end);
      i = inner.end - 1;
      continue;
    }
    if (c === open) depth += 1;
    else if (c === close) depth -= 1;
    if (depth === 0) return { body: body.slice(1), end: i + 1 };
    body += c;
  }
  return null;
}

const skipSpace = (text: string, i: number) => {
  while (i < text.length && /\s/.test(text[i] as string)) i++;
  return i;
};
const clean = (s: string) => s.replace(/\s+/g, " ").trim();

/** Every sectioning command of `text`, in order. */
export function parseHeadings(text: string): Heading[] {
  const out: Heading[] = [];
  let i = 0;
  while (i < text.length) {
    const c = text[i];
    if (c === "%") {
      const nl = text.indexOf("\n", i);
      i = nl < 0 ? text.length : nl + 1;
      continue;
    }
    if (c !== "\\") {
      i++;
      continue;
    }
    const start = i;
    let j = i + 1;
    if (!isLetter(text[j])) {
      // A control symbol (\%, \\, \{ …): never starts a comment or a group.
      i = j + 1;
      continue;
    }
    while (isLetter(text[j])) j++;
    let name = text.slice(i + 1, j);
    let starred = false;
    if ((name === "verb" || LEVELS.has(name)) && text[j] === "*") {
      if (name === "verb") name = "verb*";
      else starred = true;
      j++;
    }
    if (INLINE_VERBATIM.has(name)) {
      const delim = text[j];
      if (delim === undefined || delim === "{" || /\s/.test(delim)) {
        i = j;
        continue;
      }
      const end = text.indexOf(delim, j + 1);
      const nl = text.indexOf("\n", j + 1);
      i = end < 0 || (nl >= 0 && nl < end) ? j + 1 : end + 1;
      continue;
    }
    if (name === "begin") {
      const env = group(text, skipSpace(text, j), "{");
      if (env && VERBATIM.has(env.body.trim())) {
        const endTag = `\\end{${env.body.trim()}}`;
        const close = text.indexOf(endTag, env.end);
        i = close < 0 ? text.length : close + endTag.length;
        continue;
      }
      i = env ? env.end : j;
      continue;
    }
    const level = LEVELS.get(name);
    if (level === undefined) {
      i = j;
      continue;
    }
    let k = skipSpace(text, j);
    let short: string | undefined;
    if (text[k] === "[") {
      const opt = group(text, k, "[");
      if (opt) {
        short = clean(opt.body);
        k = skipSpace(text, opt.end);
      }
    }
    const title = group(text, k, "{");
    // `\section` without an argument (or a macro parameter like #1) is not a heading.
    if (!title || /#\d/.test(title.body)) {
      i = j;
      continue;
    }
    const h: Heading = { command: name, level, starred, title: clean(title.body), from: start, to: title.end };
    if (short) h.short = short;
    out.push(h);
    i = title.end;
  }
  return out;
}

/** Offset → LSP position (UTF-16 code units, as JS strings are). */
function positions(text: string) {
  const starts = [0];
  for (let i = 0; i < text.length; i++) if (text[i] === "\n") starts.push(i + 1);
  return (offset: number): Position => {
    let lo = 0;
    let hi = starts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if ((starts[mid] as number) <= offset) lo = mid;
      else hi = mid - 1;
    }
    return { line: lo, character: offset - (starts[lo] as number) };
  };
}

/** The outline of `text` from its sectioning commands: each runs until the next at its level or above. */
export function fallbackOutline(text: string): OutlineNode[] {
  const headings = parseHeadings(text);
  const pos = positions(text);
  const flat = headings.map((h, idx) => {
    const next = headings.slice(idx + 1).find((n) => n.level <= h.level);
    // Ends just before the next heading at its level (or at the end of the text).
    const end = next ? Math.max(h.to, next.from - 1) : text.length;
    const node: RawNode = {
      name: h.title,
      kind: SymbolKind.Module,
      range: { start: pos(h.from), end: pos(end) },
      children: [],
    };
    if (h.short) node.detail = h.short;
    return node;
  });
  return withIds(nest(flat));
}
