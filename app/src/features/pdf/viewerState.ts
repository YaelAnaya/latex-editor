// Persisted viewer state (M5-02): the page, offset and zoom of each Main
// Document's PDF, stored in `session.viewer_json` through `viewer_state_get`
// and `viewer_state_put` (kept apart from `session_put`, which never touches
// it). Loaded when a Workspace opens, written with a debounce while the user
// scrolls or zooms, and flushed when the Workspace closes. The pane restores
// from here when it mounts (also after being hidden in compact mode), when the
// Main Document changes, and after a restart.

import { create } from "zustand";
import { ipc, type ViewerPosition } from "@/shared/ipc";
import { clampScale, isFitMode, type Zoom } from "./zoom";

/** Writes wait for the scrolling to settle. */
export const VIEWER_STATE_DELAY = 800;
/** The backend keeps at most this many Main Documents per Project; the oldest go first. */
export const MAX_VIEWERS = 256;

export type Viewers = Record<string, ViewerPosition>;

/** A stored entry as the viewer can use it, or null (bad page, offset or zoom). */
export function validPosition(p: unknown): ViewerPosition | null {
  if (!p || typeof p !== "object") return null;
  const { page, offset, zoom } = p as Record<string, unknown>;
  if (typeof page !== "number" || !Number.isInteger(page) || page < 1 || page > 100_000) return null;
  if (typeof offset !== "number" || !Number.isFinite(offset)) return null;
  let z: Zoom;
  if (isFitMode(zoom)) z = zoom;
  else if (typeof zoom === "number" && Number.isFinite(zoom)) z = clampScale(zoom);
  else return null;
  return { page, offset: Math.min(1, Math.max(0, offset)), zoom: z };
}

const same = (a: ViewerPosition | undefined, b: ViewerPosition) =>
  !!a && a.page === b.page && Math.abs(a.offset - b.offset) < 1e-4 && a.zoom === b.zoom;

/** The backend refuses longer keys (`domain::viewer`): such a Main Document is simply not remembered. */
export const MAX_KEY_BYTES = 1024;

const byteLength = (s: string) => new TextEncoder().encode(s).length;

/**
 * The debounced writer, apart from the store so it can be tested with fake
 * timers: `update` records a position and schedules one write of the whole
 * map; `flush` writes now if anything is pending; `reset` drops what is
 * pending (another Project opened). A put replaces the stored map, so it is
 * never sent before the stored map was read: when loading failed, `read`
 * is tried again before the first write (and the write waits if it fails
 * again), so the other Main Documents' positions are never lost.
 */
export function createViewerStateWriter(opts: {
  write(viewers: Viewers): Promise<unknown>;
  read?(): Promise<Viewers>;
  delay?: number;
}) {
  let viewers: Viewers = {};
  let timer: ReturnType<typeof setTimeout> | undefined;
  let dirty = false;
  /** The stored map was read (or there is no reader): a put can't drop anything unseen. */
  let loaded = !opts.read;
  const delay = opts.delay ?? VIEWER_STATE_DELAY;
  const flush = async () => {
    clearTimeout(timer);
    timer = undefined;
    if (!dirty) return;
    if (!loaded && opts.read) {
      try {
        const stored = await opts.read();
        // What was recorded here is newer than what is stored.
        viewers = { ...stored, ...viewers };
        loaded = true;
      } catch {
        // Still unreadable: keep the positions for a later write rather than overwrite the stored ones.
        return;
      }
    }
    dirty = false;
    try {
      await opts.write({ ...viewers });
    } catch {
      // Best effort, like the session: a convenience, never a reason to block.
    }
  };
  return {
    /** The map as last loaded or updated. */
    get viewers(): Viewers {
      return viewers;
    },
    load(next: Viewers) {
      viewers = { ...next };
      loaded = true;
      dirty = false;
      clearTimeout(timer);
      timer = undefined;
    },
    /** Reading the stored map failed: what is recorded is kept, and written only once it was read. */
    loadFailed(recorded: Viewers) {
      viewers = { ...recorded };
      loaded = !opts.read;
    },
    update(mainDocument: string, p: ViewerPosition) {
      if (byteLength(mainDocument) > MAX_KEY_BYTES) return;
      if (same(viewers[mainDocument], p)) return;
      // Most recent last: past the cap, the least recently viewed is dropped.
      const { [mainDocument]: _old, ...rest } = viewers;
      const keys = Object.keys(rest);
      const kept = keys.length >= MAX_VIEWERS ? keys.slice(keys.length - MAX_VIEWERS + 1) : keys;
      viewers = { ...Object.fromEntries(kept.map((k) => [k, rest[k] as ViewerPosition])), [mainDocument]: p };
      dirty = true;
      clearTimeout(timer);
      timer = setTimeout(() => void flush(), delay);
    },
    flush,
    reset() {
      clearTimeout(timer);
      timer = undefined;
      dirty = false;
      loaded = !opts.read;
      viewers = {};
    },
    get pending(): boolean {
      return dirty;
    },
  };
}

interface ViewerStateStore {
  /** The Project whose state is loaded; null until `viewer_state_get` answered (or failed). */
  loadedFor: string | null;
  viewers: Viewers;
}

export const useViewerState = create<ViewerStateStore>(() => ({ loadedFor: null, viewers: {} }));

let projectId: string | null = null;

/** The stored map of the open Project, with only the entries the viewer can use. */
async function readStored(id: string): Promise<Viewers> {
  const stored = await ipc.viewerStateGet(id);
  const viewers: Viewers = {};
  for (const [k, v] of Object.entries(stored.viewers)) {
    const p = validPosition(v);
    if (p) viewers[k] = p;
  }
  return viewers;
}

const writer = createViewerStateWriter({
  write: (viewers) => (projectId ? ipc.viewerStatePut({ projectId, viewers }) : Promise.resolve()),
  read: () => (projectId ? readStored(projectId) : Promise.reject(new Error("no Project"))),
});

/** Loads the Project's viewer state when its Workspace opens. */
export async function loadViewerState(id: string): Promise<void> {
  if (projectId !== id) {
    writer.reset();
    projectId = id;
    useViewerState.setState({ loadedFor: null, viewers: {} });
  }
  let stored: Viewers | null;
  try {
    stored = await readStored(id);
  } catch {
    stored = null;
  }
  if (projectId !== id) return;
  // Positions recorded while the answer was on its way are newer.
  const viewers = { ...(stored ?? {}), ...writer.viewers };
  if (stored) writer.load(viewers);
  else writer.loadFailed(viewers);
  useViewerState.setState({ loadedFor: id, viewers });
}

/** The view of `mainDocument` moved or zoomed. */
export function rememberViewer(mainDocument: string, p: ViewerPosition): void {
  if (!projectId) return;
  writer.update(mainDocument, p);
  useViewerState.setState({ viewers: writer.viewers });
}

/** Writes what is pending now (the Workspace is closing). */
export function flushViewerState(): Promise<void> {
  return writer.flush();
}

/** The Workspace closed: nothing of it is kept in memory. */
export function resetViewerState(): void {
  writer.reset();
  projectId = null;
  useViewerState.setState({ loadedFor: null, viewers: {} });
}

// A reload or a window closed without the close flow still keeps the latest position.
if (typeof addEventListener === "function") addEventListener("pagehide", () => void writer.flush());
