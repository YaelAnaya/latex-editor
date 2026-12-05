import { EditorState, type Extension } from "@codemirror/state";

export type Eol = "LF" | "CRLF" | "MIXED";

export interface Decoded {
  text: string; // without BOM
  bom: boolean;
  eol: Eol;
}

export function decode(raw: string): Decoded {
  const bom = raw.startsWith("﻿");
  const text = bom ? raw.slice(1) : raw;
  return { text, bom, eol: detectEol(text) };
}

export function detectEol(text: string): Eol {
  const crlf = (text.match(/\r\n/g) ?? []).length;
  const lf = (text.match(/\n/g) ?? []).length - crlf;
  if (crlf > 0 && lf > 0) return "MIXED";
  return crlf > 0 ? "CRLF" : "LF";
}

/**
 * Pure CRLF files keep CRLF as CodeMirror's line separator so that
 * state.sliceDoc() reproduces the original bytes. LF and MIXED use the
 * default splitting (any line break); MIXED is therefore normalized on save
 * and the TRD requires warning the user.
 */
export function eolExtension(eol: Eol): Extension {
  return eol === "CRLF" ? EditorState.lineSeparator.of("\r\n") : [];
}

export function serialize(state: EditorState, d: Pick<Decoded, "bom">): string {
  return (d.bom ? "﻿" : "") + state.sliceDoc();
}
