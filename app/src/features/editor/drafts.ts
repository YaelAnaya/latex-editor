// Recovery Drafts (FR-12, NFR-04): unsaved buffer text goes to the backend at most
// DRAFT_DELAY after the first unsaved edit, so a crash loses about a second of work.
import { ipc } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { getBuffer, isDirty } from "./registry";

/** Throttle, not debounce: continuous typing still writes every second. */
export const DRAFT_DELAY = 1000;

type Version = { generation: string; version: number };

const timers = new Map<string, ReturnType<typeof setTimeout>>();
/** Draft operations run in order per path (a stale write can't land after a newer one). */
const chains = new Map<string, Promise<void>>();
/** The last draft this session wrote per path: a clean buffer deletes exactly that one. */
const written = new Map<string, Version>();

const projectIdNow = () => useWorkspace.getState().current?.project.id;

function enqueue(path: string, op: () => Promise<void>): Promise<void> {
  const next = (chains.get(path) ?? Promise.resolve()).then(op).catch(() => {
    // Best effort: a failed write is retried on the next edit; saving is unaffected.
  });
  chains.set(path, next);
  void next.finally(() => chains.get(path) === next && chains.delete(path));
  return next;
}

/** Brings the stored draft in line with the buffer: its text while dirty, nothing once clean. */
async function sync(path: string, projectId: string) {
  const b = getBuffer(path);
  if (!b || b.snapshot.readOnly) return;
  const buffer = { generation: b.generation, version: b.version };
  if (isDirty(b)) {
    await ipc.draftPut({
      projectId,
      path,
      text: b.state.doc.toString(),
      baseHash: b.snapshot.diskHash,
      buffer,
      eol: b.snapshot.eol,
      bom: b.snapshot.bom,
    });
    written.set(path, buffer);
    return;
  }
  const mine = written.get(path);
  if (!mine) return;
  // Deleted only if no later edit was stored (the backend compares versions).
  await ipc.draftDiscard({ projectId, path, saved: mine });
  if (written.get(path) === mine) written.delete(path);
}

/** An edit: schedule a write unless one is already scheduled. */
export function draftChanged(path: string) {
  if (timers.has(path)) return;
  timers.set(
    path,
    setTimeout(() => {
      timers.delete(path);
      const projectId = projectIdNow();
      if (projectId) void enqueue(path, () => sync(path, projectId));
    }, DRAFT_DELAY),
  );
}

/**
 * Recovered text was put into a buffer: store it under the buffer's own version
 * right away, so saving or discarding later removes the old session's draft too.
 */
export function adoptDraft(path: string) {
  clearTimeout(timers.get(path));
  timers.delete(path);
  const projectId = projectIdNow();
  if (projectId) void enqueue(path, () => sync(path, projectId));
}

/** A save landed: drop the draft now if nothing was typed since. */
export function draftSaved(path: string) {
  const projectId = projectIdNow();
  if (projectId) void enqueue(path, () => sync(path, projectId));
}

/** The user discarded the changes (or chose the disk version): the draft goes, whoever wrote it. */
export function discardDraft(path: string, projectId = projectIdNow()): Promise<void> {
  clearTimeout(timers.get(path));
  timers.delete(path);
  written.delete(path);
  if (!projectId) return Promise.resolve();
  return enqueue(path, async () => {
    await ipc.draftDiscard({ projectId, path });
  });
}

/** Writes every scheduled draft now and waits for all pending ones (normal close). */
export async function flushDrafts() {
  const projectId = projectIdNow();
  for (const [path, t] of timers) {
    clearTimeout(t);
    if (projectId) void enqueue(path, () => sync(path, projectId));
  }
  timers.clear();
  await Promise.all([...chains.values()]);
}

/** A different Project: forget this one's bookkeeping (flush first). */
export function resetDrafts() {
  for (const t of timers.values()) clearTimeout(t);
  timers.clear();
  chains.clear();
  written.clear();
}
