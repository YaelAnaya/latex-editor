// Editor buffers live here, owned by CodeMirror (ADR-10): never copied into React state.
import { EditorState, type Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { useBuffers } from "@/shared/buffers/buffersStore";
import type { DocumentSnapshot } from "@/shared/ipc";
import { extensions, kindOf } from "./cm/setup";
import { useEditorStatus } from "./statusStore";

export interface Buffer {
  path: string;
  /** What was read from disk: base for dirty detection, saving and conflicts (M2-04). */
  snapshot: DocumentSnapshot;
  state: EditorState;
  baseDoc: Text;
  scrollTop: number;
}

const buffers = new Map<string, Buffer>();

/** Accessible name prefix for the editing area (localized by EditorPane). */
let contentLabel = "Editor";
export function setContentLabel(label: string) {
  contentLabel = label;
}
export const labelExtension = (path?: string) =>
  EditorView.contentAttributes.of({ "aria-label": path ? `${contentLabel}: ${path}` : contentLabel });

export const isDark = () => document.documentElement.dataset.theme === "dark";

export function getBuffer(path: string): Buffer | undefined {
  return buffers.get(path);
}

export function isDirty(b: Buffer): boolean {
  return !b.state.doc.eq(b.baseDoc);
}

function publishStatus(state: EditorState, snapshot: DocumentSnapshot) {
  const head = state.selection.main.head;
  const line = state.doc.lineAt(head);
  useEditorStatus.getState().set({
    line: line.number,
    col: head - line.from + 1,
    encoding: snapshot.encoding,
    eol: snapshot.eol,
    readOnly: !!snapshot.readOnly,
  });
}

/** Creates (or replaces) the buffer for a freshly read snapshot. */
export function createBuffer(snapshot: DocumentSnapshot): Buffer {
  const path = snapshot.path;
  const onUpdate = EditorView.updateListener.of((u) => {
    const b = buffers.get(path);
    if (!b) return;
    b.state = u.state;
    if (u.docChanged) useBuffers.getState().setDirty(path, isDirty(b));
    if (u.docChanged || u.selectionSet) publishStatus(u.state, b.snapshot);
  });
  const state = EditorState.create({
    doc: snapshot.text,
    extensions: [
      extensions({ kind: kindOf(path), eol: snapshot.eol, dark: isDark(), readOnly: !!snapshot.readOnly, onUpdate }),
      labelExtension(path),
    ],
  });
  const b: Buffer = { path, snapshot, state, baseDoc: state.doc, scrollTop: 0 };
  buffers.set(path, b);
  useBuffers.getState().setDirty(path, false);
  return b;
}

export function deleteBuffer(path: string) {
  buffers.delete(path);
  useBuffers.getState().setDirty(path, false);
}

export function clearBuffers() {
  for (const p of buffers.keys()) useBuffers.getState().setDirty(p, false);
  buffers.clear();
}

export { publishStatus };
