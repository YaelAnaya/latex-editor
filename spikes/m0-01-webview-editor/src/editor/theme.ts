import { EditorView } from "@codemirror/view";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { tags as t } from "@lezer/highlight";
import type { Extension } from "@codemirror/state";

// Starting tokens from docs/UX_UI_DESIGN_BRIEF.md §3 (not contrast-certified).
const palette = {
  light: {
    background: "#FFFFFF", surface: "#FAFAFA", border: "#E4E4E7", foreground: "#18181B",
    muted: "#52525B", primary: "#2563EB", selection: "#DBEAFE",
    command: "#1D4ED8", comment: "#6B7280", math: "#047857", string: "#B45309",
    delimiter: "#7C3AED", citation: "#BE185D", error: "#B91C1C",
  },
  dark: {
    background: "#18181B", surface: "#202024", border: "#3F3F46", foreground: "#FAFAFA",
    muted: "#A1A1AA", primary: "#93C5FD", selection: "#1E3A8A",
    command: "#93C5FD", comment: "#A1A1AA", math: "#6EE7B7", string: "#FCD34D",
    delimiter: "#C4B5FD", citation: "#F9A8D4", error: "#FCA5A5",
  },
} as const;

export type ThemeName = keyof typeof palette;

export function editorTheme(name: ThemeName): Extension {
  const c = palette[name];
  const view = EditorView.theme(
    {
      "&": { backgroundColor: c.background, color: c.foreground, height: "100%", fontSize: "14px" },
      ".cm-content": { fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace", lineHeight: "1.6", caretColor: c.primary },
      ".cm-gutters": { backgroundColor: c.surface, color: c.muted, borderRight: `1px solid ${c.border}` },
      // Must stay translucent: the drawn selection layer sits *under* the text,
      // so an opaque active-line background hides the selection (M0-01 finding).
      ".cm-activeLine": { backgroundColor: name === "light" ? "rgba(24, 24, 27, 0.04)" : "rgba(250, 250, 250, 0.05)" },
      ".cm-activeLineGutter": { backgroundColor: name === "light" ? "#F4F4F5" : "#27272A" },
      // Same selector shape as CodeMirror's base theme, so the token wins.
      "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection":
        { backgroundColor: c.selection },
      "&.cm-focused .cm-cursor": { borderLeftColor: c.primary },
      ".cm-panels": { backgroundColor: c.surface, color: c.foreground },
    },
    { dark: name === "dark" },
  );
  const highlight = HighlightStyle.define([
    { tag: [t.tagName, t.keyword], color: c.command },
    { tag: t.comment, color: c.comment, fontStyle: "italic" },
    { tag: [t.special(t.variableName), t.atom, t.number], color: c.math },
    { tag: [t.string], color: c.string },
    { tag: [t.bracket, t.brace, t.operator, t.punctuation], color: c.delimiter },
    { tag: [t.labelName], color: c.citation, fontWeight: "600" },
    { tag: [t.propertyName, t.variableName], color: c.command },
    { tag: t.invalid, color: c.error, textDecoration: "underline wavy" },
  ]);
  return [view, syntaxHighlighting(highlight)];
}
