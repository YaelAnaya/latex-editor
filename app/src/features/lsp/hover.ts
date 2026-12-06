// Hover (M3-04, FR-04): only when the server negotiated `hoverProvider`.
// Markdown from the server goes through DOMPurify (strict allowlist), plain
// text is shown as text, links have no target, and nothing is shown when the
// server has nothing to say. The pointer shows it after a pause; the keyboard
// equivalent (Mod-K Mod-I) shows it at the cursor without moving the focus.
import { LSPPlugin } from "@codemirror/lsp-client";
import { type Extension, Prec, StateEffect, StateField } from "@codemirror/state";
import { EditorView, hoverTooltip, keymap, showTooltip, type Tooltip } from "@codemirror/view";
import { tNow } from "./navigation";
import { sanitize } from "./sanitize";

const plain = (text: string) => {
  const p = document.createElement("p");
  p.className = "cm-lsp-hover-plain";
  p.textContent = text;
  return p;
};

function markdown(plugin: LSPPlugin, text: string): Node {
  const div = document.createElement("div");
  try {
    // docToHTML already sanitizes with the client's sanitizer; hover doesn't rely on that.
    div.innerHTML = sanitize(plugin.docToHTML(text, "markdown"));
  } catch {
    return plain(text);
  }
  return div;
}

function code(text: string): Node {
  const pre = document.createElement("pre");
  const c = document.createElement("code");
  c.textContent = text;
  pre.append(c);
  return pre;
}

/** One `MarkedString` or `MarkupContent`. */
function part(plugin: LSPPlugin, value: unknown): Node | null {
  if (typeof value === "string") return markdown(plugin, value);
  if (!value || typeof value !== "object") return null;
  const { kind, language, value: text } = value as Record<string, unknown>;
  if (typeof text !== "string") return null;
  if (typeof language === "string") return code(text);
  return kind === "markdown" ? markdown(plugin, text) : plain(text);
}

/** The tooltip body for hover `contents`, or null when there is nothing to show. */
export function renderHover(plugin: LSPPlugin, contents: unknown): HTMLElement | null {
  const dom = document.createElement("div");
  dom.className = "cm-lsp-hover-tooltip cm-lsp-documentation";
  dom.setAttribute("role", "tooltip");
  for (const v of Array.isArray(contents) ? contents : [contents]) {
    const node = part(plugin, v);
    if (node) dom.append(node);
  }
  if (!dom.textContent?.trim()) return null;
  // Links are inert (the sanitizer drops href); never navigate the window from a tooltip.
  dom.addEventListener("click", (e) => {
    if (e.target instanceof Element && e.target.closest("a")) e.preventDefault();
  });
  return dom;
}

interface HoverResult {
  dom: HTMLElement;
  from: number;
  to: number;
}

const checked = (view: EditorView, p: unknown): number | null => {
  const { line, character } = (p ?? {}) as { line?: unknown; character?: unknown };
  if (typeof line !== "number" || typeof character !== "number") return null;
  if (line < 0 || line >= view.state.doc.lines) return null;
  const l = view.state.doc.line(line + 1);
  return character < 0 || character > l.length ? null : l.from + character;
};

/** Asks the server for hover at `pos`; null without the capability, without content, or when stale. */
export async function hoverAt(view: EditorView, pos: number): Promise<HoverResult | null> {
  const plugin = LSPPlugin.get(view);
  if (!plugin?.client.serverCapabilities?.hoverProvider) return null;
  plugin.client.sync();
  const doc = view.state.doc;
  let result: { contents?: unknown; range?: { start: unknown; end: unknown } } | null;
  try {
    result = await plugin.client.request("textDocument/hover", {
      textDocument: { uri: plugin.uri },
      position: plugin.toPosition(pos),
    });
  } catch {
    return null;
  }
  if (!result || view.state.doc !== doc) return null;
  const dom = renderHover(plugin, result.contents);
  if (!dom) return null;
  const from = result.range ? checked(view, result.range.start) : null;
  const to = result.range ? checked(view, result.range.end) : null;
  return from !== null && to !== null && from <= pos && pos <= to ? { dom, from, to } : { dom, from: pos, to: pos };
}

// ---- Keyboard equivalent ----

const setKeyboardHover = StateEffect.define<Tooltip | null>();
export const KEYBOARD_HOVER_ID = "cm-lsp-keyboard-hover";

const keyboardHover = StateField.define<Tooltip | null>({
  create: () => null,
  update(value, tr) {
    for (const e of tr.effects) if (e.is(setKeyboardHover)) return e.value;
    return value && (tr.docChanged || tr.selection) ? null : value;
  },
  provide: (f) => [
    showTooltip.from(f),
    EditorView.contentAttributes.compute([f], (s) => (s.field(f) ? { "aria-describedby": KEYBOARD_HOVER_ID } : {})),
  ],
});

/** Shows the hover for the cursor position; the focus stays in the editor and the text is announced. */
export function showHover(view: EditorView): boolean {
  const plugin = LSPPlugin.get(view);
  if (!plugin) return false;
  const head = view.state.selection.main.head;
  const doc = view.state.doc;
  void hoverAt(view, head).then((h) => {
    if (view.state.doc !== doc || view.state.selection.main.head !== head) return;
    if (!h) {
      view.dispatch({ effects: EditorView.announce.of(tNow("hover.none")) });
      return;
    }
    h.dom.id = KEYBOARD_HOVER_ID;
    const tooltip: Tooltip = { pos: head, above: true, create: () => ({ dom: h.dom }) };
    view.dispatch({ effects: [setKeyboardHover.of(tooltip), EditorView.announce.of(h.dom.textContent ?? "")] });
  });
  return true;
}

export function closeHover(view: EditorView): boolean {
  if (!view.state.field(keyboardHover, false)) return false;
  view.dispatch({ effects: setKeyboardHover.of(null) });
  return true;
}

const hoverTheme = EditorView.theme({
  ".cm-tooltip.cm-tooltip-hover, .cm-tooltip:has(> .cm-lsp-hover-tooltip)": {
    backgroundColor: "var(--popover)",
    color: "var(--popover-foreground)",
    border: "1px solid var(--border)",
    borderRadius: "6px",
  },
  ".cm-lsp-hover-tooltip": {
    maxWidth: "36em",
    maxHeight: "16em",
    overflowY: "auto",
    padding: "4px 8px",
    fontFamily: "var(--font-ui)",
    fontSize: "13px",
    lineHeight: "1.5",
    "& pre, & code": { fontFamily: "var(--font-code)", fontSize: "12px" },
    "& pre": { whiteSpace: "pre-wrap" },
    "& .cm-lsp-hover-plain": { whiteSpace: "pre-wrap", margin: "2px 0" },
  },
});

/** Pointer hover, the keyboard equivalent and its Escape. */
export function hover(): Extension {
  return [
    hoverTooltip(
      async (view, pos) => {
        const h = await hoverAt(view, pos);
        return h && { pos: h.from, end: h.to, above: true, create: () => ({ dom: h.dom }) };
      },
      { hideOn: (tr) => tr.docChanged },
    ),
    keyboardHover,
    Prec.high(
      keymap.of([
        { key: "Mod-k Mod-i", run: showHover, preventDefault: true },
        { key: "Escape", run: closeHover },
      ]),
    ),
    hoverTheme,
  ];
}
