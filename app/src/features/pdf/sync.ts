// SyncTeX in the frontend (M5-04, FR-08): the explicit actions between the
// editor and the PDF, their guards and their result state. Only these
// actions call `sync_*` (TRD §6 "no synchronization loops"): moving the
// cursor never scrolls the PDF, scrolling or clicking the PDF without Alt
// never moves the editor, and the scroll or jump one action causes never
// starts another.
//
//   forward  the cursor's file and one-based line → `sync_forward` → line
//            boxes in SyncTeX space; the pane draws them (`syncOverlay.ts`)
//            and scrolls the best one to the centre.
//   inverse  a point of a page (the pane converts it to SyncTeX space with
//            `geometry.ts`) → `sync_inverse` → `revealPosition` at the line;
//            several locations open a chooser.
//
// Both refuse before calling when the file's buffer has unsaved edits or is
// known to differ from what was compiled ("This location belongs to a
// different revision of the file.", with Save and build); the backend checks
// the disk and answers `STALE_VERSION`, which gets the same notice. A
// sequence number makes only the latest action's answer count.

import { create } from "zustand";
import { requestBuild } from "@/features/build/buildStore";
import { useBuildDiagnostics } from "@/features/diagnostics/buildDiagnostics";
import { revealPosition } from "@/features/diagnostics/reveal";
import { useEditor } from "@/features/editor/editorStore";
import { getBuffer, isDirty } from "@/features/editor/registry";
import { paneView } from "@/features/lsp/navigation";
import { COMPACT_BELOW } from "@/features/workspace/useCompact";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import {
  type AppError,
  type Artifact,
  IpcError,
  ipc,
  type PageBoxes,
  type SyncBox,
  type SyncLocation,
  toAppError,
} from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { useArtifacts } from "./artifactStore";
import { outsideCrop, type Point } from "./geometry";

/** What the sync bar says (visible, in a polite live region). */
export type SyncMessage =
  /** A dirty buffer, a buffer known to differ from the compiled text, or `STALE_VERSION`. */
  | { kind: "stale"; path: string | null }
  /** `STALE_VERSION` `notInBuild`: the file was not compiled into this PDF (no Save and build: it may never be). */
  | { kind: "notInBuild"; path: string | null }
  /** `STALE_VERSION` `deleted`: the file is gone since the build. */
  | { kind: "deleted"; path: string | null }
  /** An empty answer: no jump is ever invented (TRD §6). */
  | { kind: "noMatch"; direction: "pdf" | "source" }
  /** The best box lies outside the page's visible CropBox (M0-04 finding 5): no scroll. */
  | { kind: "outside" }
  /** "Go to source from selected point" without a text selection in the PDF (owner decision D7). */
  | { kind: "noSelection" }
  /** Forward without a source file in the editor. */
  | { kind: "noSource" }
  | { kind: "noPdf" }
  /** `hasSyncTex: false`, or a page whose /UserUnit is not 1. */
  | { kind: "unavailable"; reason: "noSyncTex" | "userUnit" }
  | { kind: "error"; error: AppError };

/** What only screen readers hear (an sr-only polite region): the result of an action. */
export type SyncAnnouncement =
  | { kind: "match"; page: number; index: number; total: number; nonce: number }
  | { kind: "source"; path: string; line: number; nonce: number };

/** The forward result on screen: boxes of the shown Artifact, best first. */
export interface SyncHighlight {
  artifactId: string;
  boxes: SyncBox[];
  /** Per box: outside the page's visible area. */
  outside: boolean[];
  /** The box shown as the current one ("1 of 3"). */
  current: number;
  /** Bumped when the pane must scroll to the current box. */
  reveal: number;
}

export interface SyncChooser {
  artifactId: string;
  locations: SyncLocation[];
}

interface SyncStore {
  highlight: SyncHighlight | null;
  chooser: SyncChooser | null;
  message: SyncMessage | null;
  messageNonce: number;
  announcement: SyncAnnouncement | null;
  /** Artifacts with a page whose /UserUnit is not 1 (sync disabled for them, TRD §6). */
  unitBlocked: ReadonlySet<string>;
}

export const useSync = create<SyncStore>(() => ({
  highlight: null,
  chooser: null,
  message: null,
  messageNonce: 0,
  announcement: null,
  unitBlocked: new Set(),
}));

/** Where the focus was when the action started: it returns there after the chooser or a notice. */
let origin: HTMLElement | null = null;
/** Bumped by every action: an answer for an older one is dropped. */
let sequence = 0;
let nonce = 0;
/** Every box shown gets a new number: the pane scrolls once per number. */
let reveals = 0;
/** Page boxes per Artifact (`artifact_page_boxes`; the backend keeps them per Artifact too). */
const boxesCache = new Map<string, Promise<PageBoxes[]>>();
const MAX_CACHED_BOXES = 4;

const asAppError = (e: unknown): AppError => (e instanceof IpcError ? e.appError : toAppError(e));

/** The sequence number of the latest action. */
export const currentSequence = () => sequence;

/** Clears the highlight, the chooser and the notice (Escape, the next action, a new Artifact). */
export function clearSync(): void {
  useSync.setState({ highlight: null, chooser: null, message: null });
}

/** Everything goes when the Workspace closes. */
export function resetSync(): void {
  sequence += 1;
  origin = null;
  boxesCache.clear();
  useSync.setState({ highlight: null, chooser: null, message: null, announcement: null, unitBlocked: new Set() });
}

/** Starts an action: what the previous one showed goes, and its pending answer won't count. */
function begin(from?: HTMLElement | null): number {
  sequence += 1;
  const active = from === undefined ? document.activeElement : from;
  origin = active instanceof HTMLElement && active !== document.body ? active : null;
  clearSync();
  return sequence;
}

/** Each message is a new node (keyed by `messageNonce`), so the same text twice is announced twice. */
const say = (message: SyncMessage) => {
  // Every notice is visible: the PDF pane (where it is shown) comes up if it was hidden.
  showPdfPane();
  useSync.setState((s) => ({ message, messageNonce: s.messageNonce + 1 }));
};

/** The Last Good Artifact of the active Main Document: the PDF the viewer shows (or will). */
function shownArtifact(): Artifact | null {
  return useArtifacts.getState().status?.lastGood ?? null;
}

/** Why sync can't run on this Artifact at all, if it can't. */
export function unavailableReason(a: Artifact | null, blocked = useSync.getState().unitBlocked) {
  if (!a) return null;
  if (!a.hasSyncTex) return "noSyncTex" as const;
  if (blocked.has(a.id)) return "userUnit" as const;
  return null;
}

/**
 * The frontend's half of the stale guard: the buffer of `path` has unsaved
 * edits, or its disk hash is known to differ from what this Artifact's Build
 * compiled (the Build diagnostics carry those hashes). The disk itself is the
 * backend's (`STALE_VERSION`); no buffer hash crosses IPC.
 */
export function refusedLocally(path: string, a: Artifact): boolean {
  const b = getBuffer(path);
  if (!b) return false;
  if (isDirty(b)) return true;
  const { build, compiled } = useBuildDiagnostics.getState();
  const want = build?.buildId === a.buildId ? compiled[path] : undefined;
  return want !== undefined && b.snapshot.diskHash !== want;
}

/** The cursor's file and one-based line in the editor, if a source file is open. */
export function cursorLocation(): { path: string; line: number } | null {
  const path = useEditor.getState().active;
  const b = path ? getBuffer(path) : undefined;
  if (!path || !b) return null;
  const v = paneView();
  const state = v && v.state.doc === b.state.doc ? v.state : b.state;
  return { path, line: state.doc.lineAt(state.selection.main.head).number };
}

/** The page boxes of an Artifact (cached). */
export function pageBoxes(projectId: string, artifactId: string): Promise<PageBoxes[]> {
  let p = boxesCache.get(artifactId);
  if (!p) {
    p = ipc.artifactPageBoxes(projectId, artifactId);
    p.catch(() => boxesCache.delete(artifactId));
    boxesCache.set(artifactId, p);
    while (boxesCache.size > MAX_CACHED_BOXES) {
      const oldest = boxesCache.keys().next().value;
      if (oldest === undefined) break;
      boxesCache.delete(oldest);
    }
  }
  return p;
}

/** Set when the PDF pane replaced the editor (compact width): the pane takes the focus once mounted. */
let focusPdf = false;

/**
 * The PDF pane must be visible to show the result. In compact mode it
 * replaces the editor, whose focus would then fall to the page: the pane
 * takes it instead (`takePdfFocus`).
 */
function showPdfPane() {
  const ui = useWorkspaceUi.getState();
  if ((globalThis.innerWidth ?? 1280) < COMPACT_BELOW) {
    if (ui.compactPane !== "pdf") {
      focusPdf = true;
      useWorkspaceUi.setState({ compactPane: "pdf" });
    }
  } else if (!ui.pdfVisible) useWorkspaceUi.setState({ pdfVisible: true });
}

/** Whether the PDF pane, just mounted, should take the focus (compact width swapped it in). */
export function takePdfFocus(): boolean {
  const take = focusPdf;
  focusPdf = false;
  return take;
}

/**
 * A failed `sync_*` call: `STALE_VERSION` says why (a different revision,
 * not part of the PDF, deleted), the rest says what failed.
 */
function failed(e: unknown) {
  const err = asAppError(e);
  if (err.code === "STALE_VERSION") {
    const path = typeof err.details?.path === "string" ? err.details.path : null;
    const reason = err.details?.reason;
    if (reason === "notInBuild") say({ kind: "notInBuild", path });
    else if (reason === "deleted") say({ kind: "deleted", path });
    else say({ kind: "stale", path });
  } else say({ kind: "error", error: err });
}

/** Forward search from the editor's cursor ("Show in PDF", Ctrl/Cmd+Shift+Enter). */
export async function syncForward(from?: HTMLElement | null): Promise<void> {
  const seq = begin(from);
  const projectId = useWorkspace.getState().current?.project.id;
  const a = shownArtifact();
  if (!projectId || !a) return say({ kind: "noPdf" });
  const reason = unavailableReason(a);
  if (reason) return say({ kind: "unavailable", reason });
  const at = cursorLocation();
  if (!at) return say({ kind: "noSource" });
  showPdfPane();
  if (refusedLocally(at.path, a)) return say({ kind: "stale", path: at.path });
  const stillShown = () => seq === sequence && shownArtifact()?.id === a.id;
  let boxes: SyncBox[];
  let pages: PageBoxes[];
  try {
    boxes = await ipc.syncForward(projectId, a.id, at.path, at.line);
    if (!stillShown()) return;
    if (boxes.length === 0) return say({ kind: "noMatch", direction: "pdf" });
    pages = await pageBoxes(projectId, a.id);
  } catch (e) {
    if (stillShown()) failed(e);
    return;
  }
  // A newer action, or another PDF on screen meanwhile: this answer is not for it.
  if (!stillShown()) return;
  const outside = boxes.map((b) => {
    const page = pages[b.page - 1];
    return page ? outsideCrop(page, b) : true;
  });
  show({ artifactId: a.id, boxes, outside, current: 0, reveal: 0 });
}

/** Shows box `h.current` of a forward result: the pane scrolls to it, or the notice says it's outside the page. */
function show(h: SyncHighlight) {
  const reveal = ++reveals;
  const box = h.boxes[h.current];
  if (!box) return;
  const outside = h.outside[h.current] === true;
  useSync.setState((s) => ({
    highlight: { ...h, reveal },
    message: outside ? { kind: "outside" } : null,
    messageNonce: s.messageNonce + 1,
    announcement: outside
      ? useSync.getState().announcement
      : { kind: "match", page: box.page, index: h.current + 1, total: h.boxes.length, nonce: ++nonce },
  }));
}

/** Previous or next alternative of a forward result (buttons, F4 / Shift+F4). */
export function cycleAlternative(dir: 1 | -1): void {
  const h = useSync.getState().highlight;
  if (!h || h.boxes.length < 2) return;
  const n = h.boxes.length;
  show({ ...h, current: (h.current + dir + n) % n });
}

/**
 * Inverse search at a point of a page. `locate` gives the one-based page and
 * the point in SyncTeX space (the pane converts the click or the selection
 * start with the page's viewport), or a message when there is none.
 */
export async function syncInverse(
  locate: () => Promise<{ page: number; point: Point } | SyncMessage>,
  artifactId: string | null,
  from?: HTMLElement | null,
): Promise<void> {
  const seq = begin(from);
  const projectId = useWorkspace.getState().current?.project.id;
  const a = shownArtifact();
  if (!projectId || !a || a.id !== artifactId) return say({ kind: "noPdf" });
  const reason = unavailableReason(a);
  if (reason) return say({ kind: "unavailable", reason });
  const stillShown = () => seq === sequence && shownArtifact()?.id === a.id;
  let found: SyncLocation[];
  try {
    const at = await locate();
    if (!stillShown()) return;
    if ("kind" in at) {
      if (at.kind === "unavailable") markUnitBlocked(a.id);
      return say(at);
    }
    found = await ipc.syncInverse(projectId, a.id, at.page, at.point.x, at.point.y);
  } catch (e) {
    if (stillShown()) failed(e);
    return;
  }
  // A newer action, or another PDF on screen meanwhile: this answer is not for it.
  if (!stillShown()) return;
  const best = found[0];
  if (!best) return say({ kind: "noMatch", direction: "source" });
  // The best location must not have unsaved edits; alternatives in such files are dropped (as the backend does on disk).
  if (refusedLocally(best.path, a)) return say({ kind: "stale", path: best.path });
  const usable = found.filter((l, i) => i === 0 || !refusedLocally(l.path, a));
  if (usable.length > 1) {
    useSync.setState({ chooser: { artifactId: a.id, locations: usable } });
    return;
  }
  await jump(best, a.id);
}

/** Opens a location of `artifactId`'s answer in the editor (shown, hidden or closed tab): the focus goes there. */
async function jump(l: SyncLocation, artifactId: string): Promise<void> {
  const seq = sequence;
  if (shownArtifact()?.id !== artifactId) return;
  const ok = await revealPosition(l.path, { line: l.line - 1, character: 0 });
  if (seq !== sequence) return;
  if (!ok) return say({ kind: "error", error: { code: "NOT_FOUND", messageKey: "error.notFound", retryable: false } });
  useSync.setState({ announcement: { kind: "source", path: l.path, line: l.line, nonce: ++nonce } });
}

/**
 * A location chosen in the chooser of `artifactId`'s result (checked again:
 * the buffer may have changed meanwhile). The chooser calls it once it has
 * closed, so the jump can move the focus to the editor.
 */
export async function chooseLocation(l: SyncLocation, artifactId: string): Promise<void> {
  useSync.setState({ chooser: null });
  const a = shownArtifact();
  if (!a || a.id !== artifactId) return;
  if (refusedLocally(l.path, a)) {
    say({ kind: "stale", path: l.path });
    restoreFocus();
    return;
  }
  await jump(l, artifactId);
}

/** The chooser was closed without a choice. */
export function dismissChooser(): void {
  useSync.setState({ chooser: null });
}

/** "Save and build": saves every dirty buffer, then a manual Build (the M4-01 guard); the focus goes back. */
export function saveAndBuild(): void {
  useSync.setState({ message: null });
  restoreFocus();
  void requestBuild("manual");
}

/** The notice was dismissed: the focus goes back where the action started. */
export function dismissMessage(): void {
  useSync.setState({ message: null });
  restoreFocus();
}

/** Back where the action started, if that is still on screen. */
export function restoreFocus(): void {
  const el = origin;
  if (el?.isConnected) el.focus();
}

/** Where the focus goes back to (the chooser's own focus handling uses it). */
export const originElement = () => origin;

/**
 * A page of `artifactId` has a /UserUnit other than 1: sync is off for that
 * Artifact (TRD §6); its highlight goes and, with `explain`, the notice says why.
 */
export function markUnitBlocked(artifactId: string, explain = false): void {
  const now = useSync.getState().unitBlocked;
  if (!now.has(artifactId)) {
    const next = new Set(now);
    next.add(artifactId);
    const h = useSync.getState().highlight;
    useSync.setState({
      unitBlocked: next,
      ...(h?.artifactId === artifactId ? { highlight: null, chooser: null } : {}),
    });
  }
  if (explain) say({ kind: "unavailable", reason: "userUnit" });
}

/**
 * The Last Good Artifact changed (a new Build, another Main Document) or the
 * Workspace closed: what referred to the old one goes.
 */
export function artifactChanged(id: string | null): void {
  // Always: an answer still on its way was asked of the old PDF.
  sequence += 1;
  const { highlight, chooser } = useSync.getState();
  if ((highlight && highlight.artifactId !== id) || (chooser && chooser.artifactId !== id)) clearSync();
}
