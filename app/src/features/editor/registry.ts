// Editor buffers live here, owned by CodeMirror (ADR-10): never copied into React state.
import { EditorState, type Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { useBuffers } from "@/shared/buffers/buffersStore";
import type { DocumentSnapshot, SaveInput, SaveResult } from "@/shared/ipc";
import { extensions, kindOf } from "./cm/setup";
import { useEditorStatus } from "./statusStore";

export interface Buffer {
  path: string;
  /** What was read from disk: base for dirty detection, saving and conflicts (M2-04). */
  snapshot: DocumentSnapshot;
  state: EditorState;
  baseDoc: Text;
  scrollTop: number;
  /** DocumentVersion: a new generation per (re)created buffer, version bumps per edit. */
  generation: string;
  version: number;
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
    if (u.docChanged) {
      b.version += 1;
      useBuffers.getState().setDirty(path, isDirty(b));
    }
    if (u.docChanged || u.selectionSet) publishStatus(u.state, b.snapshot);
  });
  const state = EditorState.create({
    doc: snapshot.text,
    extensions: [
      extensions({ kind: kindOf(path), eol: snapshot.eol, dark: isDark(), readOnly: !!snapshot.readOnly, onUpdate }),
      labelExtension(path),
    ],
  });
  const b: Buffer = {
    path,
    snapshot,
    state,
    baseDoc: state.doc,
    scrollTop: 0,
    generation: crypto.randomUUID(),
    version: 0,
  };
  buffers.set(path, b);
  useBuffers.getState().setDirty(path, false);
  return b;
}

/** What saving the buffer's current text sends (the base hash is the last disk state seen). */
export function saveInput(
  b: Buffer,
  projectId: string,
  expectedDiskHash: string | null = b.snapshot.diskHash,
): SaveInput {
  return {
    projectId,
    path: b.path,
    text: b.state.doc.toString(),
    expectedDiskHash,
    buffer: { generation: b.generation, version: b.version },
    eol: b.snapshot.eol,
    bom: b.snapshot.bom,
  };
}

/**
 * Records a successful save of `saved` (the document that was sent): it becomes
 * the dirty baseline, so edits typed while the save was in flight stay dirty.
 */
export function markSaved(path: string, saved: Text, result: SaveResult) {
  const b = buffers.get(path);
  if (!b || b.generation !== result.buffer.generation) return;
  b.baseDoc = saved;
  b.snapshot = { ...b.snapshot, diskHash: result.diskHash, eol: result.eol };
  useBuffers.getState().setDirty(path, isDirty(b));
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
