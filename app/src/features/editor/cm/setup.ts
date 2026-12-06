// CodeMirror 6 setup (ADR-02) carrying the M0-01 findings: CSP nonce, literal
// search, translucent active line, CRLF-preserving line separator.
import { acceptCompletion, autocompletion } from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  bracketMatching,
  HighlightStyle,
  indentOnInput,
  StreamLanguage,
  syntaxHighlighting,
} from "@codemirror/language";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import { highlightSelectionMatches, search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, type Extension, Prec } from "@codemirror/state";
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import { tags as t } from "@lezer/highlight";
import { cspNonce } from "@/shared/csp/nonce";
import type { Eol } from "@/shared/ipc/generated/Eol";
import { bibtex } from "./bibtex";

export const latex = StreamLanguage.define(stex);
export type FileKind = "tex" | "bib" | "text";

export function kindOf(path: string): FileKind {
  const ext = path.slice(path.lastIndexOf(".") + 1).toLowerCase();
  if (["tex", "sty", "cls", "ltx", "dtx", "bbx", "cbx"].includes(ext)) return "tex";
  if (ext === "bib") return "bib";
  return "text";
}

/** Colors come from CSS variables, so light/dark follow the app theme without reconfiguring. */
function viewTheme(dark: boolean): Extension {
  return EditorView.theme(
    {
      "&": {
        backgroundColor: "var(--background)",
        color: "var(--foreground)",
        height: "100%",
        fontSize: "var(--editor-font-size)",
      },
      ".cm-scroller": { fontFamily: "var(--font-code)", lineHeight: "1.6" },
      ".cm-content": { caretColor: "var(--primary)" },
      ".cm-gutters": {
        backgroundColor: "var(--surface)",
        color: "var(--muted-foreground)",
        borderRight: "1px solid var(--border)",
      },
      // Must stay translucent: the selection layer sits under the text (M0-01 finding).
      ".cm-activeLine": { backgroundColor: "var(--code-active-line)" },
      ".cm-activeLineGutter": { backgroundColor: "var(--muted)" },
      // Same selector shape as CodeMirror's base theme so the token wins (M0-01 finding).
      "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection":
        { backgroundColor: "var(--code-selection)" },
      "&.cm-focused .cm-cursor": { borderLeftColor: "var(--primary)" },
      ".cm-panels": { backgroundColor: "var(--surface)", color: "var(--foreground)" },
      ".cm-panels input, .cm-panels button": { fontFamily: "var(--font-ui)" },
      // Popups (completion, documentation): app surfaces in both themes.
      ".cm-tooltip": {
        backgroundColor: "var(--popover)",
        color: "var(--popover-foreground)",
        border: "1px solid var(--border)",
        borderRadius: "var(--radius)",
      },
      ".cm-tooltip-autocomplete > ul": { fontFamily: "var(--font-code)", maxHeight: "16em" },
      ".cm-tooltip-autocomplete > ul > li[aria-selected]": {
        backgroundColor: "var(--primary)",
        color: "var(--primary-foreground)",
      },
      ".cm-completionDetail": { color: "var(--muted-foreground)", marginLeft: "0.75em", fontStyle: "normal" },
      ".cm-tooltip.cm-completionInfo": { padding: "4px 8px", maxWidth: "32em", fontFamily: "var(--font-ui)" },
    },
    { dark },
  );
}

const highlight = HighlightStyle.define([
  { tag: [t.tagName, t.keyword], color: "var(--code-command)" },
  { tag: t.comment, color: "var(--code-comment)", fontStyle: "italic" },
  { tag: [t.special(t.variableName), t.atom, t.number], color: "var(--code-math)" },
  { tag: [t.string], color: "var(--code-string)" },
  { tag: [t.bracket, t.brace, t.operator, t.punctuation], color: "var(--code-delimiter)" },
  { tag: [t.labelName], color: "var(--code-citation)", fontWeight: "600" },
  { tag: [t.propertyName, t.variableName], color: "var(--code-command)" },
  { tag: t.invalid, color: "var(--error)", textDecoration: "underline wavy" },
]);

/**
 * CodeMirror mounts its <style> elements when a view is created, using the
 * initial state's nonce: every state, including the empty one a view starts
 * with, must carry it or the strict CSP blocks the styles (M0-01, M2-03).
 */
export const nonceExtension: Extension = cspNonce ? EditorView.cspNonce.of(cspNonce) : [];

export const themeSlot = new Compartment();
export const readOnlySlot = new Compartment();

/** Pure CRLF files keep CRLF as the line separator so sliceDoc() reproduces the bytes (M0-01). */
function eolExtension(eol: Eol): Extension {
  return eol === "CRLF" ? EditorState.lineSeparator.of("\r\n") : [];
}

export function extensions(opts: {
  kind: FileKind;
  eol: Eol;
  dark: boolean;
  readOnly: boolean;
  onUpdate: Extension;
}): Extension[] {
  return [
    lineNumbers(),
    highlightActiveLineGutter(),
    highlightSpecialChars(),
    history(),
    drawSelection(),
    indentOnInput(),
    bracketMatching(),
    highlightActiveLine(),
    highlightSelectionMatches(),
    // LaTeX is full of backslashes: regex search would treat them as escapes (M0-01).
    search({ top: true, literal: true }),
    // In every state, so the completion field outlives tab switches and the language
    // server coming and going (its blur timer reads it); sources come from the LSP layer.
    autocompletion(),
    // Tab accepts a suggestion like Enter; without one it indents or moves to the next snippet field.
    Prec.highest(keymap.of([{ key: "Tab", run: acceptCompletion }])),
    keymap.of([...defaultKeymap, ...searchKeymap, ...historyKeymap, indentWithTab]),
    opts.kind === "bib" ? bibtex : opts.kind === "tex" ? latex : [],
    syntaxHighlighting(highlight),
    eolExtension(opts.eol),
    themeSlot.of(viewTheme(opts.dark)),
    readOnlySlot.of([EditorState.readOnly.of(opts.readOnly), EditorView.editable.of(!opts.readOnly)]),
    EditorView.lineWrapping,
    opts.onUpdate,
    nonceExtension,
  ];
}

export function reconfigureTheme(view: EditorView, dark: boolean) {
  view.dispatch({ effects: themeSlot.reconfigure(viewTheme(dark)) });
}
