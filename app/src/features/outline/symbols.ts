// The outline's model (M3-05, FR-10): `textDocument/documentSymbol` results,
// hierarchical `DocumentSymbol[]` or flat `SymbolInformation[]` (TRD §4), as
// one tree. Flat results are nested by range containment (TexLab gives no
// `containerName`).
import type { Position, Range } from "@/features/diagnostics/store";

/** LSP SymbolKind values the outline tells apart (TexLab: sections are Module). */
export const SymbolKind = { Module: 2, Enum: 10, Function: 12, Constant: 14, Key: 20, EnumMember: 22 } as const;

export interface OutlineNode {
  /** Stable within one result: the index path ("0.2.1"). */
  id: string;
  name: string;
  detail?: string;
  kind: number;
  /** The whole extent (a section runs to the next one at its level). */
  range: Range;
  children: OutlineNode[];
}

export type RawNode = Omit<OutlineNode, "id" | "children"> & { children: RawNode[] };

const isPos = (p: unknown): p is Position =>
  !!p &&
  typeof (p as Position).line === "number" &&
  typeof (p as Position).character === "number" &&
  (p as Position).line >= 0 &&
  (p as Position).character >= 0;
const asRange = (r: unknown): Range | null => {
  const v = r as Range | null | undefined;
  if (!v || !isPos(v.start)) return null;
  const end = isPos(v.end) && !cmp(v.end, v.start, -1) ? v.end : v.start;
  return {
    start: { line: v.start.line, character: v.start.character },
    end: { line: end.line, character: end.character },
  };
};
/** a < b (sign -1), or a > b (sign 1). */
function cmp(a: Position, b: Position, sign: -1 | 1) {
  const d = a.line - b.line || a.character - b.character;
  return sign < 0 ? d < 0 : d > 0;
}
export const contains = (outer: Range, inner: Range) =>
  !cmp(inner.start, outer.start, -1) && !cmp(inner.end, outer.end, 1);
export const containsPos = (r: Range, p: Position) => !cmp(p, r.start, -1) && !cmp(p, r.end, 1);

/** Gives each node its index path as id. */
export function withIds(nodes: RawNode[], prefix = ""): OutlineNode[] {
  return nodes.map((n, i) => {
    const id = prefix ? `${prefix}.${i}` : String(i);
    return { ...n, id, children: withIds(n.children, id) };
  });
}

function fromDocumentSymbol(s: unknown): RawNode | null {
  const v = s as { name?: unknown; detail?: unknown; kind?: unknown; range?: unknown; children?: unknown };
  const range = asRange(v?.range);
  if (!range || typeof v.name !== "string") return null;
  const node: RawNode = {
    name: v.name,
    kind: typeof v.kind === "number" ? v.kind : 0,
    range,
    children: (Array.isArray(v.children) ? v.children : []).flatMap((c) => fromDocumentSymbol(c) ?? []),
  };
  if (typeof v.detail === "string" && v.detail) node.detail = v.detail;
  return node;
}

/** Nests flat symbols: each goes under the smallest earlier symbol whose range contains it. */
export function nest(flat: RawNode[]): RawNode[] {
  const sorted = [...flat].sort(
    (a, b) =>
      a.range.start.line - b.range.start.line ||
      a.range.start.character - b.range.start.character ||
      b.range.end.line - a.range.end.line ||
      b.range.end.character - a.range.end.character,
  );
  const roots: RawNode[] = [];
  const stack: RawNode[] = [];
  for (const n of sorted) {
    while (stack.length && !contains((stack.at(-1) as RawNode).range, n.range)) stack.pop();
    (stack.at(-1)?.children ?? roots).push(n);
    stack.push(n);
  }
  return roots;
}

/**
 * Normalizes a documentSymbol result. Null when the server gave nothing usable
 * (null, or not a list): the caller falls back.
 */
export function normalizeSymbols(result: unknown): OutlineNode[] | null {
  if (!Array.isArray(result)) return null;
  const flat = result.some((s) => s && typeof s === "object" && "location" in s);
  if (!flat) return withIds(result.flatMap((s) => fromDocumentSymbol(s) ?? []));
  const nodes = result.flatMap((s): RawNode[] => {
    const v = s as { name?: unknown; kind?: unknown; containerName?: unknown; location?: { range?: unknown } };
    const range = asRange(v?.location?.range);
    if (!range || typeof v.name !== "string") return [];
    return [{ name: v.name, kind: typeof v.kind === "number" ? v.kind : 0, range, children: [] }];
  });
  return withIds(nest(nodes));
}

/** Every node, depth first (document order). */
export function flatten(nodes: OutlineNode[]): OutlineNode[] {
  return nodes.flatMap((n) => [n, ...flatten(n.children)]);
}

/**
 * The symbol the cursor is in: the deepest one whose range contains it, else
 * the last one starting before it.
 */
export function activeSymbol(nodes: OutlineNode[], at: Position): OutlineNode | null {
  let found: OutlineNode | null = null;
  let level = nodes;
  for (;;) {
    const hit = level.find((n) => containsPos(n.range, at));
    if (!hit) break;
    found = hit;
    level = hit.children;
  }
  if (found) return found;
  let last: OutlineNode | null = null;
  for (const n of flatten(nodes)) if (!cmp(n.range.start, at, 1)) last = n;
  return last;
}

/** The ids of a node's ancestors. */
export function ancestorsOf(id: string): string[] {
  const parts = id.split(".");
  return parts.slice(0, -1).map((_, i) => parts.slice(0, i + 1).join("."));
}
