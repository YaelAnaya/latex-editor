import minimalTex from "../../../tests/fixtures/minimal/main.tex?raw";
import unicodeTex from "../../../tests/fixtures/unicode/main.tex?raw";
import unicodeBib from "../../../tests/fixtures/unicode/refs.bib?raw";
import type { FileKind } from "./editor/setup";

export interface Fixture { id: string; label: string; kind: FileKind; raw: string }

export const fixtures: Fixture[] = [
  { id: "minimal/main.tex", label: "minimal/main.tex (LF)", kind: "tex", raw: minimalTex },
  { id: "unicode/main.tex", label: "unicode/main.tex (CRLF)", kind: "tex", raw: unicodeTex },
  { id: "unicode/refs.bib", label: "unicode/refs.bib (LF)", kind: "bib", raw: unicodeBib },
];
