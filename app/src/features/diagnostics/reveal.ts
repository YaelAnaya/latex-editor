// Shared by the Problems panel and the Outline (M3-05): finding the view that
// shows a buffer, clamping server positions, and jumping to a position.
import type { Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { getBuffer } from "@/features/editor/registry";
import { reveal } from "@/features/lsp/navigation";
import type { Position, Range } from "./store";

const int = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? Math.max(0, Math.trunc(v)) : 0);

/** A position from the server, made valid for `doc` (servers can be off by a line at EOF, M0-02 finding 4). */
export function clampPosition(doc: Text, p: Partial<Position> | null | undefined): Position {
  const line = int(p?.line);
  if (line >= doc.lines) return { line: doc.lines - 1, character: doc.line(doc.lines).length };
  return { line, character: Math.min(int(p?.character), doc.line(line + 1).length) };
}

const before = (a: Position, b: Position) => a.line < b.line || (a.line === b.line && a.character < b.character);

/** A range from the server, clamped to `doc` (or only sanitized without one); never reversed. */
export function clampRange(doc: Text | null, r: Partial<Range> | null | undefined): Range {
  const fix = (p: Partial<Position> | null | undefined) =>
    doc ? clampPosition(doc, p) : { line: int(p?.line), character: int(p?.character) };
  const start = fix(r?.start);
  const end = fix(r?.end ?? r?.start);
  return { start, end: before(end, start) ? start : end };
}

/** Document offset of a (clamped) position. */
export function offsetOf(doc: Text, p: Position): number {
  const c = clampPosition(doc, p);
  return doc.line(c.line + 1).from + c.character;
}

/** The view currently showing `path`'s buffer, if any. */
export function shownView(path: string): EditorView | null {
  const b = getBuffer(path);
  if (!b) return null;
  for (const el of document.querySelectorAll<HTMLElement>(".cm-editor")) {
    const v = EditorView.findFromDOM(el);
    if (v && v.state === b.state) return v;
  }
  return null;
}

/**
 * Opens `path` in a tab (or activates it) and puts the cursor at `pos`,
 * scrolled into view and focused. `pos` may be a function of the buffer's
 * document. False if it couldn't open.
 */
export function revealPosition(path: string, pos: Position | ((doc: Text) => number)): Promise<boolean> {
  return reveal(path, typeof pos === "function" ? pos : (doc) => offsetOf(doc, pos));
}
