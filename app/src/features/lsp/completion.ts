// Completion from TexLab (FR-03, M3-03). @codemirror/lsp-client maps items to
// CodeMirror completions (snippets, trigger characters, docs through the
// sanitizer); responses are checked first so accepting an item is always one
// valid transaction within limits.
import { type Completion, type CompletionSource, snippet, startCompletion } from "@codemirror/autocomplete";
import { serverCompletionSource } from "@codemirror/lsp-client";
import { EditorState, type Text } from "@codemirror/state";
import { bufferPaths, getBuffer } from "@/features/editor/registry";
import { argCount, completesArgument, userMacroArgs } from "./latexArgs";

/** More items than this are cut and the list marked incomplete (the server is asked again as you type). */
export const MAX_ITEMS = 500;
/** An item's own insertion text above this is dropped. */
export const MAX_INSERT = 16 * 1024;
/** All of an item's extra edits together above this drop the item. */
export const MAX_EXTRA = 64 * 1024;

interface Pos {
  line: number;
  character: number;
}
interface Range {
  start: Pos;
  end: Pos;
}
interface TextEdit {
  range: Range;
  newText: string;
}
interface Item {
  label: string;
  insertText?: string;
  insertTextFormat?: number;
  textEdit?: TextEdit | { newText: string; insert: Range; replace: Range };
  additionalTextEdits?: TextEdit[];
  command?: unknown;
  [k: string]: unknown;
}
interface List {
  isIncomplete?: boolean;
  items: Item[];
  itemDefaults?: { insertTextFormat?: number; [k: string]: unknown };
  [k: string]: unknown;
}

const before = (a: Pos, b: Pos) => a.line < b.line || (a.line === b.line && a.character < b.character);
const validRange = (r: Range | undefined): r is Range =>
  !!r &&
  [r.start, r.end].every(
    (p) => Number.isInteger(p?.line) && Number.isInteger(p?.character) && p.line >= 0 && p.character >= 0,
  ) &&
  !before(r.end, r.start);
/** Ranges that share text (touching ends are fine, like LSP's own rule for edits). */
const overlap = (a: Range, b: Range) => before(a.start, b.end) && before(b.start, a.end);

/** LSP snippet syntax as plain text: placeholders keep their default, tabstops vanish. */
export function snippetToPlain(text: string): string {
  let out = text;
  // Innermost placeholders first, until none are left.
  for (let i = 0; i < 20 && /\$\{\d+:[^{}]*\}/.test(out); i++) out = out.replace(/\$\{\d+:([^{}]*)\}/g, "$1");
  return out
    .replace(/\$\{\d+\|([^,|}]*)[^}]*\}/g, "$1") // choices: the first one
    .replace(/\$\{\d+\}|\$\d+/g, "")
    .replace(/\\([$}\\])/g, "$1");
}

/**
 * Keeps an item only if accepting it is a single valid edit set: ranges well
 * formed, extra edits overlapping neither each other nor the main edit, within
 * size limits. A snippet that also carries extra edits is inserted as plain
 * text, because the library would otherwise drop the extra edits.
 */
export function guardItem(item: Item, defaultFormat?: number): Item | null {
  if (!item || typeof item.label !== "string") return null;
  const { command: _command, ...rest } = item; // commands never run (the bridge strips them too)
  const it: Item = rest;
  const main =
    it.textEdit && "range" in it.textEdit
      ? it.textEdit.range
      : it.textEdit && "replace" in it.textEdit
        ? it.textEdit.replace
        : undefined;
  if (it.textEdit && !validRange(main)) return null;
  const text = it.textEdit?.newText ?? it.insertText ?? it.label;
  if (text.length > MAX_INSERT) return null;
  const extra = it.additionalTextEdits ?? [];
  if (extra.length > 0) {
    if (extra.some((e) => !validRange(e?.range) || typeof e.newText !== "string")) return null;
    if (extra.reduce((n, e) => n + e.newText.length, 0) > MAX_EXTRA) return null;
    for (let i = 0; i < extra.length; i++) {
      const a = extra[i] as TextEdit;
      if (main && overlap(a.range, main)) return null;
      for (let j = i + 1; j < extra.length; j++) if (overlap(a.range, (extra[j] as TextEdit).range)) return null;
    }
    if ((it.insertTextFormat ?? defaultFormat) === 2) {
      const plain = snippetToPlain(text);
      if (it.textEdit) it.textEdit = { ...it.textEdit, newText: plain };
      else it.insertText = plain;
      it.insertTextFormat = 1;
    }
  }
  return it;
}

/** A `textDocument/completion` (or resolve) result as it may be shown. */
export function guardCompletion(result: unknown): unknown {
  if (!result || typeof result !== "object") return result ?? null;
  const list: List = Array.isArray(result) ? { items: result as Item[] } : (result as List);
  if (!Array.isArray(list.items)) return null;
  const format = list.itemDefaults?.insertTextFormat;
  const items = list.items.map((i) => guardItem(i, format)).filter((i): i is Item => i !== null);
  const cut = items.length > MAX_ITEMS;
  return { ...list, items: cut ? items.slice(0, MAX_ITEMS) : items, isIncomplete: cut || !!list.isIncomplete };
}

/** Methods whose responses go through the guard. */
export const GUARDED = new Set(["textDocument/completion", "completionItem/resolve"]);

/** Applies the guard to a raw response message for a guarded request. */
export function guardResponse(message: string, method: string | undefined): string {
  if (!method || !GUARDED.has(method)) return message;
  try {
    const m = JSON.parse(message) as { result?: unknown };
    if (!("result" in m)) return message;
    const result = method === "completionItem/resolve" ? guardItem(m.result as Item) : guardCompletion(m.result);
    return JSON.stringify({ ...m, result });
  } catch {
    return message;
  }
}

/** User macros of every open buffer, re-read only when a document changed. */
const macroCache = new Map<string, { doc: Text; args: Map<string, number> }>();
function userMacros(): Map<string, number> {
  const all = new Map<string, number>();
  for (const path of bufferPaths()) {
    const doc = getBuffer(path)?.state.doc;
    if (!doc) continue;
    let hit = macroCache.get(path);
    if (hit?.doc !== doc) {
      hit = { doc, args: userMacroArgs(doc.toString()) };
      macroCache.set(path, hit);
    }
    for (const [k, v] of hit.args) all.set(k, v);
  }
  return all;
}

/**
 * A command that takes mandatory arguments is inserted with its braces as
 * snippet fields (cursor in the first); for `\cite`, `\ref`, `\include`… the
 * argument's completion opens right away. Braces already typed are kept.
 */
export function withBraces(option: Completion, user: Map<string, number>): Completion {
  if (option.apply !== undefined && typeof option.apply !== "string") return option; // snippets, extra edits
  const name = typeof option.apply === "string" ? option.apply : option.label;
  const n = argCount(name, user);
  if (n === 0) return option;
  const template = name + Array.from({ length: n }, (_, i) => `{\${${i + 1}}}`).join("");
  return {
    ...option,
    apply: (view, completion, from, to) => {
      if (view.state.sliceDoc(to, to + 1) === "{") {
        view.dispatch({
          changes: { from, to, insert: name },
          selection: { anchor: from + name.length + 1 },
          userEvent: "input.complete",
        });
      } else snippet(template)(view, completion, from, to);
      if (completesArgument(name)) startCompletion(view);
    },
  };
}

/** TexLab's completions, with braces for commands (right after a backslash only). */
export const latexCompletionSource: CompletionSource = async (context) => {
  const result = await serverCompletionSource(context);
  if (!result || context.state.sliceDoc(result.from - 1, result.from) !== "\\") return result;
  const user = userMacros();
  return { ...result, options: result.options.map((o) => withBraces(o, user)) };
};

/** The editor extension: completion on typing (identifiers, `\`, `{` …), Ctrl+Space; Enter or Tab accepts. */
export const completion = EditorState.languageData.of(() => [{ autocomplete: latexCompletionSource }]);
