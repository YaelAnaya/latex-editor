// Editor buffers live here, owned by CodeMirror (ADR-10): never copied into React state.
import { diff } from "@codemirror/merge";
import { Compartment, EditorSelection, EditorState, type Extension, type Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { useBuffers } from "@/shared/buffers/buffersStore";
import type { DocumentSnapshot, SaveInput, SaveResult } from "@/shared/ipc";
import { extensions, kindOf } from "./cm/setup";
import { useEditorStatus } from "./statusStore";

/** A snapshot whose file may not exist (yet): `diskHash` null = saving creates it (M2-06 recovery). */
export type BufferSnapshot = Omit<DocumentSnapshot, "diskHash"> & { diskHash: string | null };

export interface Buffer {
  path: string;
  /** What was read from disk: base for dirty detection, saving and conflicts (M2-04). */
  snapshot: BufferSnapshot;
  state: EditorState;
  baseDoc: Text;
  scrollTop: number;
  /** DocumentVersion: a new generation per (re)created buffer, version bumps per edit. */
  generation: string;
  version: number;
}

const buffers = new Map<string, Buffer>();

/**
 * What happened to a buffer: Recovery Drafts and the session (M2-06) and the
 * language server sync (M3-02) follow these. `open`: a buffer was created for
 * the path (also when replaced: a new generation); `close`: it was dropped.
 */
export type BufferEvent = "open" | "close" | "edit" | "selection" | "saved";
const listeners = new Set<(path: string, e: BufferEvent) => void>();
const listener = (path: string, e: BufferEvent) => {
  for (const f of listeners) f(path, e);
};
/** Subscribes to buffer events; returns the unsubscribe function. */
export function onBufferEvent(f: (path: string, e: BufferEvent) => void): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

/** Per-buffer language server extension (M3-02): set while a client is connected. */
const lspSlot = new Compartment();
let lspExtension: ((path: string) => Extension) | null = null;
const lspFor = (path: string): Extension => lspExtension?.(path) ?? [];

/** Installs (or with null removes) the language server extension in every buffer. */
export function setLspExtension(f: ((path: string) => Extension) | null) {
  lspExtension = f;
  for (const b of buffers.values()) {
    const effects = lspSlot.reconfigure(lspFor(b.path));
    if (shownView && shownView.state === b.state) shownView.dispatch({ effects });
    else b.state = b.state.update({ effects }).state;
  }
}

/** Every open buffer's path. */
export function bufferPaths(): string[] {
  return [...buffers.keys()];
}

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

function publishStatus(state: EditorState, snapshot: BufferSnapshot) {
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
export function createBuffer(snapshot: BufferSnapshot): Buffer {
  const path = snapshot.path;
  const onUpdate = EditorView.updateListener.of((u) => {
    const b = buffers.get(path);
    if (!b) return;
    b.state = u.state;
    if (u.docChanged) {
      b.version += 1;
      useBuffers.getState().setDirty(path, isDirty(b));
      listener(path, "edit");
    } else if (u.selectionSet) listener(path, "selection");
    if (u.docChanged || u.selectionSet) publishStatus(u.state, b.snapshot);
  });
  const state = EditorState.create({
    doc: snapshot.text,
    extensions: [
      extensions({ kind: kindOf(path), eol: snapshot.eol, dark: isDark(), readOnly: !!snapshot.readOnly, onUpdate }),
      labelExtension(path),
      lspSlot.of([]),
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
  listener(path, "open");
  // Attached after the buffer is known, so the plugin finds its document.
  if (lspExtension) b.state = b.state.update({ effects: lspSlot.reconfigure(lspFor(path)) }).state;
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
  listener(path, "saved");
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
  b.snapshot = snapshot;
  b.baseDoc = b.state.toText(snapshot.text);
  changeText(b, snapshot.text, "reload");
  return true;
}

/** Replaces the buffer's text with a minimal diff (cursor, scroll and undo kept), as one undoable step. */
function changeText(b: Buffer, text: string, userEvent: string) {
  const before = b.state.doc.toString();
  const after = b.state.toText(text).toString();
  const changes = diff(before, after).map((c) => ({ from: c.fromA, to: c.toA, insert: after.slice(c.fromB, c.toB) }));
  const spec = { changes, userEvent };
  if (shownView && shownView.state === b.state) shownView.dispatch(spec);
  else if (changes.length > 0) {
    b.state = b.state.update(spec).state;
    b.version += 1;
    listener(b.path, "edit");
  }
  useBuffers.getState().setDirty(b.path, isDirty(b));
}

/** Puts recovered text into a buffer as an unsaved change (undo goes back to the disk version). */
export function recoverText(path: string, text: string) {
  const b = buffers.get(path);
  if (b) changeText(b, text, "input.recover");
}

/** Places the cursor/selection (clamped) and scroll of a buffer that isn't shown yet. */
export function placeSelection(path: string, anchor: number, head: number, scrollTop: number) {
  const b = buffers.get(path);
  if (!b) return;
  const len = b.state.doc.length;
  b.state = b.state.update({ selection: EditorSelection.single(Math.min(anchor, len), Math.min(head, len)) }).state;
  b.scrollTop = scrollTop;
}

/** Current scroll offset of a buffer (live from the pane when it is the shown one). */
export function scrollTopOf(b: Buffer): number {
  return shownView && shownView.state === b.state ? shownView.scrollDOM.scrollTop : b.scrollTop;
}

/** A fresh buffer for `snapshot` that keeps `from`'s cursor (clamped) and scroll; `from` defaults to the same path. */
export function replaceBuffer(snapshot: BufferSnapshot, from = buffers.get(snapshot.path)): Buffer {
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
  if (!buffers.delete(path)) return;
  useBuffers.getState().setDirty(path, false);
  listener(path, "close");
}

export function clearBuffers() {
  const paths = [...buffers.keys()];
  for (const p of paths) useBuffers.getState().setDirty(p, false);
  buffers.clear();
  for (const p of paths) listener(p, "close");
}

export { publishStatus };
