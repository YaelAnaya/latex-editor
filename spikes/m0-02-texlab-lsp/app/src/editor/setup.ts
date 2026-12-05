import { Compartment, EditorState, type Extension } from "@codemirror/state";
import {
  EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter,
  drawSelection, highlightSpecialChars,
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { search, searchKeymap, highlightSelectionMatches } from "@codemirror/search";
import { StreamLanguage, bracketMatching, indentOnInput } from "@codemirror/language";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import { bibtex } from "./bibtex";
import { editorTheme, type ThemeName } from "./theme";
import { eolExtension, type Eol } from "./eol";

export const latex = StreamLanguage.define(stex);

export type FileKind = "tex" | "bib";

export const themeSlot = new Compartment();

/** Style nonce Tauri injected into the carrier <style> (undefined in dev/browser). */
export function pageStyleNonce(): string | undefined {
  const el = document.querySelector<HTMLStyleElement>("style[nonce]");
  return el?.nonce || undefined;
}

export interface EditorOpts { kind: FileKind; eol: Eol; theme: ThemeName; extra?: Extension[] }

export function baseExtensions(opts: EditorOpts): Extension[] {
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
    // LaTeX is full of backslashes: non-literal search would treat them as escapes.
    search({ top: true, literal: true }),
    keymap.of([...defaultKeymap, ...searchKeymap, ...historyKeymap, indentWithTab]),
    opts.kind === "bib" ? bibtex : latex,
    eolExtension(opts.eol),
    themeSlot.of(editorTheme(opts.theme)),
    ...(pageStyleNonce() ? [EditorView.cspNonce.of(pageStyleNonce()!)] : []),
    ...(opts.extra ?? []),
  ];
}

export function createState(doc: string, opts: EditorOpts) {
  return EditorState.create({ doc, extensions: baseExtensions(opts) });
}

export function setTheme(view: EditorView, theme: ThemeName) {
  view.dispatch({ effects: themeSlot.reconfigure(editorTheme(theme)) });
}
