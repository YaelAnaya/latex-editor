/**
 * Deterministic `tabular` serializer (TRD §7, ADR-09). Pure function: same model → same bytes.
 * No parser, no round-trip of existing tables. Text cells are escaped character by character;
 * raw cells are emitted verbatim with a warning.
 */

export type Align = "l" | "c" | "r";
export type TableStyle = "plain" | "grid" | "booktabs";

export interface Cell {
  text: string;
  /** Explicit raw-LaTeX mode: emitted verbatim (still no structural newlines). */
  raw?: boolean;
}

export interface TableModel {
  rows: Cell[][];
  align: Align[];
  style: TableStyle;
  /** First row is a header (rule after it). */
  header: boolean;
  caption?: string;
  label?: string;
}

export const MAX_ROWS = 50;
export const MAX_COLS = 20;

export type TableErrorCode =
  | "empty"
  | "too-many-rows"
  | "too-many-cols"
  | "ragged-row"
  | "bad-align"
  | "newline-in-cell"
  | "bad-label";

export class TableError extends Error {
  constructor(
    readonly code: TableErrorCode,
    message: string,
  ) {
    super(message);
  }
}

export type TableWarning =
  | { kind: "package"; name: "booktabs" }
  | { kind: "raw-cell"; row: number; col: number }
  | { kind: "unicode"; row: number; col: number; char: string };

export interface Serialized {
  latex: string;
  warnings: TableWarning[];
}

/** The ten TeX specials named in TRD §7, plus `< > |` which OT1 (pdflatex's default font encoding) silently prints as ¡ ¿ —. */
const ESCAPES: Record<string, string> = {
  "\\": "\\textbackslash{}",
  "&": "\\&",
  "%": "\\%",
  $: "\\$",
  "#": "\\#",
  _: "\\_",
  "{": "\\{",
  "}": "\\}",
  "~": "\\textasciitilde{}",
  "^": "\\textasciicircum{}",
  "<": "\\textless{}",
  ">": "\\textgreater{}",
  "|": "\\textbar{}",
};

/** Escapes text for LaTeX text mode, one code point at a time. Throws on line breaks. */
export function escapeText(text: string): string {
  let out = "";
  for (const ch of text) {
    if (ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029") {
      throw new TableError("newline-in-cell", "Line breaks are not allowed in a cell");
    }
    // Tabs and other C0 controls become a plain space (TeX would read ^^I etc.).
    const code = ch.codePointAt(0) ?? 0;
    if (code < 0x20 || code === 0x7f) {
      out += " ";
      continue;
    }
    out += ESCAPES[ch] ?? ch;
  }
  return out;
}

/** Labels are referenced as `\ref{...}`: keep to a portable, brace-free subset. */
export const LABEL_RE = /^[A-Za-z][A-Za-z0-9:._-]{0,63}$/;

/** pdflatex + utf8 inputenc covers Latin scripts well; outside that, glyphs usually are not set up. */
function firstRiskyChar(text: string): string | undefined {
  for (const ch of text) if ((ch.codePointAt(0) ?? 0) > 0x24f) return ch;
  return undefined;
}

function cellLatex(cell: Cell, row: number, col: number, warnings: TableWarning[]): string {
  if (cell.raw) {
    if (/[\n\r\u2028\u2029]/.test(cell.text)) throw new TableError("newline-in-cell", "Line breaks are not allowed in a cell");
    warnings.push({ kind: "raw-cell", row, col });
    return cell.text.trim();
  }
  const risky = firstRiskyChar(cell.text);
  if (risky) warnings.push({ kind: "unicode", row, col, char: risky });
  let s = escapeText(cell.text.trim());
  // After `\\` LaTeX looks ahead (skipping spaces and the newline) for `*` or `[`:
  // a first-column cell starting with either would be eaten as `\\*` or `\\[<len>]`.
  if (col === 0 && (s.startsWith("[") || s.startsWith("*"))) s = `{}${s}`;
  return s;
}

export function serializeTable(model: TableModel): Serialized {
  const { rows, align, style } = model;
  const cols = align.length;
  if (rows.length === 0 || cols === 0) throw new TableError("empty", "A table needs at least one row and one column");
  if (rows.length > MAX_ROWS) throw new TableError("too-many-rows", `At most ${MAX_ROWS} rows`);
  if (cols > MAX_COLS) throw new TableError("too-many-cols", `At most ${MAX_COLS} columns`);
  if (!align.every((a) => a === "l" || a === "c" || a === "r")) throw new TableError("bad-align", "Alignment must be l, c or r");
  rows.forEach((r, i) => {
    if (r.length !== cols) throw new TableError("ragged-row", `Row ${i + 1} has ${r.length} cells, expected ${cols}`);
  });
  if (model.label !== undefined && !LABEL_RE.test(model.label)) throw new TableError("bad-label", "Invalid label");

  const warnings: TableWarning[] = [];
  if (style === "booktabs") warnings.push({ kind: "package", name: "booktabs" });

  const spec = style === "grid" ? `|${align.join("|")}|` : align.join("");
  const top = style === "booktabs" ? "\\toprule" : style === "grid" ? "\\hline" : undefined;
  const mid = style === "booktabs" ? "\\midrule" : "\\hline";
  const bottom = style === "booktabs" ? "\\bottomrule" : style === "grid" ? "\\hline" : undefined;

  const lines: string[] = [`\\begin{tabular}{${spec}}`];
  if (top) lines.push(`  ${top}`);
  rows.forEach((r, i) => {
    lines.push(`  ${r.map((c, j) => cellLatex(c, i, j, warnings)).join(" & ")} \\\\`);
    const last = i === rows.length - 1;
    if (!last && ((model.header && i === 0) || style === "grid")) lines.push(`  ${mid}`);
  });
  if (bottom) lines.push(`  ${bottom}`);
  lines.push("\\end{tabular}");

  const hasFloat = model.caption !== undefined || model.label !== undefined;
  if (!hasFloat) return { latex: `${lines.join("\n")}\n`, warnings };

  const out = ["\\begin{table}[htbp]", "  \\centering", ...lines.map((l) => `  ${l}`)];
  if (model.caption !== undefined) {
    const risky = firstRiskyChar(model.caption);
    if (risky) warnings.push({ kind: "unicode", row: -1, col: -1, char: risky });
    out.push(`  \\caption{${escapeText(model.caption.trim())}}`);
  }
  if (model.label !== undefined) out.push(`  \\label{${model.label}}`);
  out.push("\\end{table}");
  return { latex: `${out.join("\n")}\n`, warnings };
}
