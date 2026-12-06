// Editor buffers live here, owned by CodeMirror (ADR-10): never copied into React state.
import { diff } from "@codemirror/merge";
import { EditorSelection, EditorState, type Text } from "@codemirror/state";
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

/** The pane's view: changes to the buffer it shows go through it (listeners, scroll). */
let shownView: EditorView | null = null;
export function setShownView(v: EditorView | null) {
  shownView = v;
}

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

/**
 * Brings a buffer to the disk version in place (M2-05): a minimal diff keeps the
 * cursor, scroll and undo history (undo can bring back what was replaced).
 * False when it can't (encoding, line endings or read-only changed): use `replaceBuffer`.
 */
export function applyDisk(snapshot: DocumentSnapshot): boolean {
  const b = buffers.get(snapshot.path);
  if (!b) return false;
  const s = b.snapshot;
  if (s.eol !== snapshot.eol || s.encoding !== snapshot.encoding || s.readOnly || snapshot.readOnly) return false;
  const next = b.state.toText(snapshot.text);
  const before = b.state.doc.toString();
  const after = next.toString();
  const changes = diff(before, after).map((c) => ({ from: c.fromA, to: c.toA, insert: after.slice(c.fromB, c.toB) }));
  b.snapshot = snapshot;
  b.baseDoc = next;
  const spec = { changes, userEvent: "reload" };
  if (shownView && shownView.state === b.state) shownView.dispatch(spec);
  else if (changes.length > 0) {
    b.state = b.state.update(spec).state;
    b.version += 1;
  }
  useBuffers.getState().setDirty(b.path, isDirty(b));
  return true;
}

/** A fresh buffer for `snapshot` that keeps `from`'s cursor (clamped) and scroll; `from` defaults to the same path. */
export function replaceBuffer(snapshot: DocumentSnapshot, from = buffers.get(snapshot.path)): Buffer {
  const scrollTop = from && shownView?.state === from.state ? shownView.scrollDOM.scrollTop : (from?.scrollTop ?? 0);
  const b = createBuffer(snapshot);
  if (from) {
    const len = b.state.doc.length;
    const { anchor, head } = from.state.selection.main;
    b.state = b.state.update({ selection: EditorSelection.single(Math.min(anchor, len), Math.min(head, len)) }).state;
    b.scrollTop = scrollTop;
  }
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
