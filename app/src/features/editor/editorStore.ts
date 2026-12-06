import { create } from "zustand";
import { useBuffers } from "@/shared/buffers/buffersStore";
import {
  type AppError,
  type DocumentSnapshot,
  type FsChange,
  IpcError,
  ipc,
  type RecoveryDraft,
  type SaveResult,
  type SessionTab,
  toAppError,
} from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { adoptDraft, discardDraft } from "./drafts";
import { useRecovery } from "./recoveryStore";
import {
  applyDisk,
  type Buffer,
  type BufferSnapshot,
  clearBuffers,
  createBuffer,
  deleteBuffer,
  getBuffer,
  isDirty,
  markSaved,
  placeSelection,
  publishStatus,
  recoverText,
  replaceBuffer,
  saveInput,
} from "./registry";

const asAppError = (e: unknown) => (e instanceof IpcError ? e.appError : toAppError(e));

/** The disk no longer matches the buffer's base: the user picks Compare / Reload / Keep my copy. */
export interface Conflict {
  path: string;
  /** What is on disk now (null: deleted), read when the conflict was found. */
  disk: DocumentSnapshot | null;
}

export type Notice =
  | { key: "editor.eolNormalized"; file: string; eol: string }
  | { key: "editor.saveAllFailed"; count: number }
  | { key: "editor.recovered"; count: number };

const inFlight = new Set<string>();
/** Saves in flight per path, resolving to whether that path was written (awaited by the Build guard). */
const flights = new Map<string, Promise<boolean>>();
const track = (path: string, p: Promise<boolean>) => {
  flights.set(path, p);
  void p.finally(() => flights.get(path) === p && flights.delete(path));
};
/** Set while a silent save-all (the Build guard's) applies its results. */
let silencing = false;
/** A "saved" buffer event comes from the Build guard's own save-all (M4-01): it must not request an automatic Build. */
export const isSilentSave = () => silencing;
/** Watcher checks that arrived while the path was being saved: re-run once the save settles. */
const pendingChecks = new Set<string>();
/** One disk check at a time per path. */
const checking = new Map<string, Promise<void>>();

/** `path` is `root` or inside it. */
const under = (path: string, root: string) => path === root || path.startsWith(`${root}/`);

interface EditorStore {
  tabs: string[];
  active: string | null;
  /** Bumped when the active tab's buffer is replaced, so the view swaps state. */
  revision: number;
  loading: string | null;
  error: AppError | null;
  notice: Notice | null;
  conflicts: Conflict[];
  /** Opens (or focuses) a file in a tab. */
  open(path: string): Promise<boolean>;
  activate(path: string): void;
  /** Closes a tab; with unsaved changes it refuses unless `discard` is set and returns false. */
  close(path: string, discard?: boolean): boolean;
  /** "Convert to UTF-8" after confirmation; reloads the buffer as editable. */
  convertToUtf8(path: string): Promise<void>;
  /** Saves one buffer (the active one by default). True when it was written. */
  save(path?: string): Promise<boolean>;
  /** Saves every dirty, editable buffer; true only if all were written (a build needs that). */
  saveAll(): Promise<boolean>;
  /**
   * `saveAll` reporting which files weren't written (failed or conflicting): the
   * Build guard names them (M4-01). Saves already in flight are awaited first and
   * count as failed if they fail. `quiet` skips the generic "couldn't be saved"
   * notice; `silent` marks its "saved" events as the guard's own (see `isSilentSave`).
   */
  saveAllDetailed(opts?: { quiet?: boolean; silent?: boolean }): Promise<{ ok: boolean; failed: string[] }>;
  /** Conflict resolution: replace the buffer with the disk version (undo history restarts). */
  reload(path: string): Promise<void>;
  /** Conflict resolution: write my copy over the disk version the user was shown. */
  keepMine(path: string): Promise<void>;
  dismissConflict(path: string): void;
  /**
   * Watcher batch (M2-05): clean buffers follow the disk, keeping their position;
   * a buffer with unsaved changes, or whose file is gone, gets a conflict. A clean
   * file moved elsewhere (same contents in the same batch) keeps its tab at the new path.
   */
  external(changes: FsChange[]): Promise<void>;
  /** Events were lost (rescan, sequence gap): re-check every open buffer. */
  recheckAll(): Promise<void>;
  /** The Explorer renamed `from` to `to`: tabs at or under it follow. */
  retarget(from: string, to: string): Promise<void>;
  /** The Explorer deleted `path`: tabs at or under it close (deleting is blocked while they have changes). */
  closeUnder(path: string): void;
  /** Session restore: reopens a tab with its cursor, selection and scroll (not active). False if the file is gone. */
  restoreTab(tab: SessionTab): Promise<boolean>;
  /** Places a tab's saved cursor, selection and scroll again (after recovered text changed its lines). */
  placeTab(tab: SessionTab): void;
  /**
   * Puts a Recovery Draft into a tab as unsaved changes on top of `disk` (null:
   * the file doesn't exist, saving creates it). Never writes to disk.
   */
  recover(draft: RecoveryDraft, disk: DocumentSnapshot | null): void;
  reset(): void;
  clearError(): void;
  clearNotice(): void;
}

const projectIdNow = () => useWorkspace.getState().current?.project.id;

async function readDisk(projectId: string, path: string): Promise<DocumentSnapshot | null> {
  try {
    return await ipc.fsReadText(projectId, path);
  } catch (e) {
    if (asAppError(e).code === "NOT_FOUND") return null;
    throw e;
  }
}

export const useEditor = create<EditorStore>((set, get) => ({
  tabs: [],
  active: null,
  revision: 0,
  loading: null,
  error: null,
  notice: null,
  conflicts: [],
  async open(path) {
    // Unsaved changes from a previous session wait for a decision first.
    if (useRecovery.getState().postponed.some((i) => i.draft.path === path)) {
      useRecovery.getState().review(path);
      return false;
    }
    if (get().tabs.includes(path)) {
      set({ active: path });
      return true;
    }
    const projectId = useWorkspace.getState().current?.project.id;
    if (!projectId) return false;
    set({ loading: path, error: null });
    try {
      createBuffer(await ipc.fsReadText(projectId, path));
      set((s) => ({ tabs: [...s.tabs, path], active: path }));
      return true;
    } catch (e) {
      set({ error: asAppError(e) });
      return false;
    } finally {
      set({ loading: null });
    }
  },
  activate: (path) => set({ active: path }),
  close(path, discard = false) {
    const dirty = useBuffers.getState().dirty.has(path);
    if (dirty && !discard) return false;
    if (dirty) void discardDraft(path);
    deleteBuffer(path);
    set((s) => {
      const i = s.tabs.indexOf(path);
      const tabs = s.tabs.filter((p) => p !== path);
      const active = s.active === path ? (tabs[Math.min(i, tabs.length - 1)] ?? null) : s.active;
      return { tabs, active, conflicts: s.conflicts.filter((c) => c.path !== path) };
    });
    return true;
  },
  async convertToUtf8(path) {
    const projectId = useWorkspace.getState().current?.project.id;
    const b = getBuffer(path);
    if (!projectId || !b?.snapshot.diskHash) return;
    try {
      createBuffer(await ipc.fsConvertUtf8(projectId, path, b.snapshot.diskHash));
      set((s) => ({ active: path, revision: s.revision + 1, error: null }));
    } catch (e) {
      set({ error: asAppError(e) });
    }
  },
  async save(path = get().active ?? undefined) {
    const projectId = projectIdNow();
    const b = path ? getBuffer(path) : undefined;
    if (!projectId || !b || b.snapshot.readOnly || inFlight.has(b.path)) return false;
    return saveBuffer(b, projectId, b.snapshot.diskHash);
  },
  async saveAll() {
    return (await get().saveAllDetailed()).ok;
  },
  async saveAllDetailed({ quiet = false, silent = false } = {}) {
    const projectId = projectIdNow();
    if (!projectId) return { ok: false, failed: [] };
    // Saves already in flight decide first: one that fails blocks, and isn't retried here.
    const failed: string[] = [];
    const waiting = [...flights].filter(([p]) => get().tabs.includes(p));
    for (const [path, ok] of await Promise.all(waiting.map(async ([p, f]) => [p, await f.catch(() => false)] as const)))
      if (!ok) failed.push(path);
    const dirty = useBuffers.getState().dirty;
    const targets = get()
      .tabs.map((p) => getBuffer(p))
      .filter(
        (b): b is Buffer =>
          !!b && dirty.has(b.path) && !b.snapshot.readOnly && !inFlight.has(b.path) && !failed.includes(b.path),
      );
    if (targets.length > 0) {
      const docs = new Map(targets.map((b) => [b.path, b.state.doc]));
      const inputs = targets.map((b) => saveInput(b, projectId));
      for (const b of targets) inFlight.add(b.path);
      const batch = (async () => {
        try {
          const outcomes = await ipc.fsSaveAll(inputs);
          const notWritten = new Set(targets.map((b) => b.path));
          for (const o of outcomes) {
            const doc = docs.get(o.path);
            if (o.result && doc) {
              silencing = silent;
              try {
                applySaved(o.path, doc, o.result);
              } finally {
                silencing = false;
              }
              notWritten.delete(o.path);
            } else if (o.error) {
              if (o.error.code === "CONFLICT") await raiseConflict(projectId, o.path);
              else set({ error: o.error });
            }
          }
          return notWritten;
        } catch (e) {
          set({ error: asAppError(e) });
          return new Set(targets.map((b) => b.path));
        } finally {
          for (const b of targets) settle(b.path);
        }
      })();
      for (const b of targets)
        track(
          b.path,
          batch.then((n) => !n.has(b.path)),
        );
      const notWritten = await batch;
      for (const b of targets) if (notWritten.has(b.path)) failed.push(b.path);
    }
    if (failed.length > 0 && !quiet) set({ notice: { key: "editor.saveAllFailed", count: failed.length } });
    return { ok: failed.length === 0, failed };
  },
  async reload(path) {
    const projectId = projectIdNow();
    if (!projectId) return;
    try {
      const snap = await readDisk(projectId, path);
      if (snap) adoptDisk(snap);
      get().dismissConflict(path);
      // The user chose the disk version over their changes.
      void discardDraft(path);
    } catch (e) {
      set({ error: asAppError(e) });
    }
  },
  async keepMine(path) {
    const projectId = projectIdNow();
    const conflict = get().conflicts.find((c) => c.path === path);
    const b = getBuffer(path);
    if (!projectId || !conflict || !b) return;
    get().dismissConflict(path);
    // The explicit hash of the version the user was shown; never a blind overwrite.
    await saveBuffer(b, projectId, conflict.disk?.diskHash ?? null);
  },
  dismissConflict: (path) => set((s) => ({ conflicts: s.conflicts.filter((c) => c.path !== path) })),
  async external(changes) {
    const removed = changes.filter((c) => c.kind === "removed");
    const arrived = changes.filter((c) => c.kind === "file" || c.kind === "dir");
    const moved = new Set<string>();
    for (const r of removed) {
      for (const p of get().tabs.filter((t) => under(t, r.path))) {
        const b = getBuffer(p);
        if (!b || isDirty(b) || inFlight.has(p) || b.snapshot.diskHash === null) continue;
        for (const a of arrived) {
          const to =
            p === r.path
              ? a.kind === "file"
                ? a.path
                : null
              : a.kind === "dir"
                ? a.path + p.slice(r.path.length)
                : null;
          if (!to || get().tabs.includes(to) || (a.kind === "file" && a.diskHash !== b.snapshot.diskHash)) continue;
          if (await moveTab(p, to, b.snapshot.diskHash)) {
            moved.add(p);
            break;
          }
        }
      }
    }
    await Promise.all(
      get()
        .tabs.filter((t) => !moved.has(t))
        .map((t) => {
          const c = changes.find((x) => x.path === t);
          if (c) return check(t, c.kind === "file" ? (c.diskHash ?? undefined) : undefined);
          return removed.some((r) => under(t, r.path)) ? check(t) : undefined;
        }),
    );
  },
  async recheckAll() {
    await Promise.all(get().tabs.map((t) => check(t)));
  },
  async retarget(from, to) {
    for (const t of get().tabs.filter((p) => under(p, from))) await moveTab(t, to + t.slice(from.length));
  },
  closeUnder(path) {
    for (const t of get().tabs.filter((p) => under(p, path))) get().close(t, true);
  },
  async restoreTab(tab) {
    const projectId = projectIdNow();
    if (!projectId || get().tabs.includes(tab.path)) return false;
    let snap: DocumentSnapshot | null;
    try {
      snap = await readDisk(projectId, tab.path);
    } catch {
      return false;
    }
    if (!snap || get().tabs.includes(tab.path) || projectIdNow() !== projectId) return false;
    createBuffer(snap);
    get().placeTab(tab);
    set((s) => ({ tabs: [...s.tabs, tab.path] }));
    return true;
  },
  placeTab(tab) {
    const b = getBuffer(tab.path);
    if (!b) return;
    const offset = (p: { line: number; character: number }) => {
      const line = b.state.doc.line(Math.min(p.line + 1, b.state.doc.lines));
      return line.from + Math.min(p.character, line.length);
    };
    placeSelection(tab.path, offset(tab.anchor ?? tab.cursor), offset(tab.cursor), tab.scrollTop);
  },
  recover(draft, disk) {
    const open = getBuffer(draft.path);
    // An open, unedited tab on the same disk version takes the text in place; otherwise a fresh buffer.
    if (!open || isDirty(open) || open.snapshot.diskHash !== (disk?.diskHash ?? null)) {
      const base: BufferSnapshot = disk ?? {
        path: draft.path,
        text: "",
        diskHash: null,
        eol: draft.eol,
        bom: draft.bom,
        encoding: "UTF-8",
      };
      replaceBuffer(base, open);
    }
    recoverText(draft.path, draft.text);
    adoptDraft(draft.path);
    set((s) => ({
      tabs: s.tabs.includes(draft.path) ? s.tabs : [...s.tabs, draft.path],
      revision: s.active === draft.path ? s.revision + 1 : s.revision,
      conflicts: s.conflicts.filter((c) => c.path !== draft.path),
    }));
  },
  reset() {
    clearBuffers();
    inFlight.clear();
    flights.clear();
    pendingChecks.clear();
    checking.clear();
    set({ tabs: [], active: null, loading: null, error: null, notice: null, conflicts: [] });
  },
  clearError: () => set({ error: null }),
  clearNotice: () => set({ notice: null }),
}));

function applySaved(path: string, doc: Buffer["baseDoc"], result: SaveResult) {
  markSaved(path, doc, result);
  const b = getBuffer(path);
  if (b && useEditor.getState().active === path) publishStatus(b.state, b.snapshot);
  if (result.eolNormalized) {
    useEditor.setState({ notice: { key: "editor.eolNormalized", file: path, eol: result.eol } });
  }
}

async function raiseConflict(projectId: string, path: string) {
  try {
    const disk = await readDisk(projectId, path);
    useEditor.setState((s) => ({ conflicts: [...s.conflicts.filter((c) => c.path !== path), { path, disk }] }));
  } catch (e) {
    useEditor.setState({ error: asAppError(e) });
  }
}

function saveBuffer(b: Buffer, projectId: string, expectedDiskHash: string | null): Promise<boolean> {
  const p = saveBufferNow(b, projectId, expectedDiskHash);
  track(b.path, p);
  return p;
}

async function saveBufferNow(b: Buffer, projectId: string, expectedDiskHash: string | null): Promise<boolean> {
  const doc = b.state.doc;
  inFlight.add(b.path);
  try {
    applySaved(b.path, doc, await ipc.fsSave(saveInput(b, projectId, expectedDiskHash)));
    return true;
  } catch (e) {
    const err = asAppError(e);
    if (err.code === "CONFLICT") await raiseConflict(projectId, b.path);
    else useEditor.setState({ error: err });
    return false;
  } finally {
    settle(b.path);
  }
}

/** A save settled: run a watcher check that waited for it. */
function settle(path: string) {
  inFlight.delete(path);
  if (pendingChecks.delete(path)) void check(path);
}

/** Replaces a buffer with the disk version, in place when possible (cursor, scroll, undo). */
function adoptDisk(snap: DocumentSnapshot) {
  if (applyDisk(snap)) return;
  replaceBuffer(snap);
  if (useEditor.getState().active === snap.path) useEditor.setState((s) => ({ revision: s.revision + 1 }));
}

/** Re-checks one buffer against the disk; serialized per path. `seen`: the hash the watcher reported. */
function check(path: string, seen?: string): Promise<void> {
  const next = (checking.get(path) ?? Promise.resolve())
    .then(() => checkNow(path, seen))
    .catch((e) => useEditor.setState({ error: asAppError(e) }));
  checking.set(path, next);
  void next.finally(() => checking.get(path) === next && checking.delete(path));
  return next;
}

async function checkNow(path: string, seen?: string) {
  const projectId = projectIdNow();
  if (!projectId || !getBuffer(path)) return;
  if (inFlight.has(path)) {
    pendingChecks.add(path);
    return;
  }
  // Our own save (recognized by its hash, not by timing) or a touch: nothing new.
  if (seen !== undefined && seen === getBuffer(path)?.snapshot.diskHash) return;
  const disk = await readDisk(projectId, path);
  const b = getBuffer(path);
  if (!b) return;
  if (inFlight.has(path)) {
    pendingChecks.add(path);
    return;
  }
  if (disk ? disk.diskHash === b.snapshot.diskHash : b.snapshot.diskHash === null) return;
  if (disk && !isDirty(b)) {
    adoptDisk(disk);
    useEditor.getState().dismissConflict(path);
    return;
  }
  // Unsaved changes, or the file is gone: never decided silently.
  useEditor.setState((s) => ({ conflicts: [...s.conflicts.filter((c) => c.path !== path), { path, disk }] }));
}

/** Moves a clean tab to `to` (read from disk; with `expect`, only if its hash matches). */
async function moveTab(from: string, to: string, expect?: string): Promise<boolean> {
  const projectId = projectIdNow();
  const old = getBuffer(from);
  if (!projectId || !old) return false;
  let snap: DocumentSnapshot | null;
  try {
    snap = await readDisk(projectId, to);
  } catch {
    return false;
  }
  if (!snap || (expect !== undefined && snap.diskHash !== expect) || getBuffer(to) || !getBuffer(from)) return false;
  replaceBuffer(snap, old);
  deleteBuffer(from);
  useEditor.setState((s) => ({
    tabs: s.tabs.map((t) => (t === from ? to : t)),
    active: s.active === from ? to : s.active,
    revision: s.active === from ? s.revision + 1 : s.revision,
    conflicts: s.conflicts.filter((c) => c.path !== from),
  }));
  return true;
}
