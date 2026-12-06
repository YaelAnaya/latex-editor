// Editor extension for code navigation (M3-04), added to every buffer through
// the language client: hover (pointer and Mod-K Mod-I), F12 definition and
// Shift+F12 references. Back/forward keys are global (navigation.ts).
import { type Extension, Prec } from "@codemirror/state";
import { keymap } from "@codemirror/view";
import { hover } from "./hover";
import { goToDefinition } from "./navigation";
import { findReferences } from "./references";

export function codeNavigation(): Extension {
  return [
    hover(),
    Prec.high(
      keymap.of([
        { key: "F12", run: goToDefinition, preventDefault: true },
        { key: "Shift-F12", run: findReferences, preventDefault: true },
      ]),
    ),
  ];
}
