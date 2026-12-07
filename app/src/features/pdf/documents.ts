// The document manager of the PDF viewer (M5-01): it owns every PDF.js
// loading task. A candidate is opened once (`openEntry`) and, once acked
// `valid`, held until the backend reports it as the Last Good Artifact; then
// it becomes the displayed document (`shown`) and the previous one is
// released. The Last Good Artifact is opened for display when the pane
// mounts, after a Main Document switch, or when the viewer holds nothing for
// it. Everything is released through `release` (PDF.js's
// `loadingTask.destroy()`, exactly once): replaced, rejected, a hidden pane,
// a Main Document switch, a closed Workspace.

import { create } from "zustand";
import type { Artifact, ArtifactStatus } from "@/shared/ipc";
import {
  isDocumentError,
  MAX_PDF_BYTES,
  type PdfDocument,
  type PdfLoad,
  type PdfOpener,
  PdfTimeoutError,
} from "./pdfjs";

/** An opened PDF of one Artifact. */
export interface PdfEntry {
  id: string;
  mainDocument: string;
  load: PdfLoad;
  doc: PdfDocument;
  /** Page 1 at scale 1 (points): the placeholder size of pages not measured yet. */
  firstPage: { width: number; height: number };
}

/** Why the displayed document couldn't be opened or read. */
export type ViewerError = "unreadable" | "invalid" | "tooLarge";

interface DocumentsStore {
  /** The document on screen: the active Main Document's Last Good Artifact. */
  shown: PdfEntry | null;
  /** The Last Good Artifact is being opened for display. */
  opening: boolean;
  error: ViewerError | null;
  /** `shown`'s first page was painted (the pane says the PDF is ready). */
  painted: string | null;
}

export const useDocuments = create<DocumentsStore>(() => ({ shown: null, opening: false, error: null, painted: null }));

/** A PDF that hasn't opened (document + first page painted) by then is given up on, not judged invalid. */
export const OPEN_TIMEOUT_MS = 30_000;

/** Every load not yet released (opening, held, shown or in a caller's hands): a closed Workspace releases them all. */
const live = new Set<PdfLoad>();
/** Candidates acked `valid`, waiting for the backend to report them as Last Good. */
const held = new Map<string, PdfEntry>();
/** Panes showing the PDF (0 when hidden or in compact mode with the editor shown). */
let mounted = 0;
/** Bumped when the Workspace closes: an open that started before is released, never shown. */
let epoch = 0;
/** Display opens in flight, by Artifact id. */
const displaying = new Set<string>();
/** The Last Good Artifact that couldn't be shown: not retried on every snapshot, only on a new mount. */
let gaveUp: string | null = null;

let lastStatus: ArtifactStatus | null = null;
let displaySource: ((a: Artifact) => PdfSourceFor) | null = null;
type PdfSourceFor = { opener: PdfOpener; source: Parameters<PdfOpener>[0] };

const destroyLoad = (load: PdfLoad) => {
  if (!live.delete(load)) return;
  void load.destroy().catch(() => {});
};

/** Releases an entry once: PDF.js's loading task and its worker end. */
export function release(entry: PdfEntry | null | undefined): void {
  if (entry) destroyLoad(entry.load);
}

/** The entry's loading task was destroyed: its document must not be used any more. */
export function isReleased(entry: PdfEntry): boolean {
  return !live.has(entry.load);
}

function race<T>(p: Promise<T>, ...others: Promise<never>[]): Promise<T> {
  return Promise.race([p, ...others]);
}

/**
 * Page 1 could be read but not painted although PDF.js reported a document
 * error while drawing it (a broken image or figure; PDF.js's default error
 * handling already tolerates most). Other viewers may well display the PDF,
 * so it never fails the Build: the candidate is left un-acked with a notice.
 */
export class PdfPaintError extends Error {
  override name = "PdfPaintError";
}

/** The open was abandoned: a newer candidate of the same Main Document replaced this one. */
export class PdfSupersededError extends Error {
  override name = "PdfSupersededError";
}

/** Renders page 1 into a detached canvas: proof that the PDF paints, not only parses. */
async function paintFirstPage(doc: PdfDocument, ...stops: Promise<never>[]) {
  // Reading page 1's dictionary is still opening the document: its errors keep their meaning.
  const page = await race(doc.getPage(1), ...stops);
  const size = page.getViewport({ scale: 1 });
  const scale = Math.min(1, 400 / Math.max(1, size.width));
  const viewport = page.getViewport({ scale });
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.floor(viewport.width));
  canvas.height = Math.max(1, Math.floor(viewport.height));
  const task = page.render({ canvas, viewport });
  try {
    await race(task.promise, ...stops);
  } catch (e) {
    task.cancel();
    if (isDocumentError(e))
      throw new PdfPaintError(`page 1 could not be painted: ${String((e as Error)?.message ?? e)}`);
    throw e;
  } finally {
    canvas.width = 0;
    canvas.height = 0;
  }
  return { width: size.width, height: size.height };
}

/**
 * Opens `a` once: the document, then page 1 painted. Resolves with the entry
 * (the caller owns it) or rejects with what PDF.js or the read said; on
 * failure (or when `signal` aborts) the load is already released.
 */
export async function openEntry(
  a: Artifact,
  source: Parameters<PdfOpener>[0],
  opener: PdfOpener,
  signal?: AbortSignal,
): Promise<PdfEntry> {
  if (a.byteLength > MAX_PDF_BYTES) throw Object.assign(new Error("PDF over the limit"), { name: "PdfTooLarge" });
  if (signal?.aborted) throw new PdfSupersededError("replaced by a newer candidate");
  const load = opener(source);
  live.add(load);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new PdfTimeoutError("PDF.js did not open the PDF in time")), OPEN_TIMEOUT_MS);
  });
  timeout.catch(() => {});
  let onAbort = () => {};
  const aborted = new Promise<never>((_, reject) => {
    onAbort = () => {
      // Stops the reads and the worker now, not after up to 2 x 30 s.
      destroyLoad(load);
      reject(new PdfSupersededError("replaced by a newer candidate"));
    };
  });
  aborted.catch(() => {});
  signal?.addEventListener("abort", onAbort, { once: true });
  try {
    const doc = await race(load.promise, load.failed, timeout, aborted);
    if (!(doc.numPages >= 1)) {
      // Named like PDF.js's own error: a PDF without pages is broken.
      throw Object.assign(new Error("The PDF has no pages"), { name: "InvalidPDFException" });
    }
    const firstPage = await paintFirstPage(doc, load.failed, timeout, aborted);
    if (!live.has(load)) throw new Error("PDF released while opening");
    return { id: a.id, mainDocument: a.mainDocument, load, doc, firstPage };
  } catch (e) {
    destroyLoad(load);
    throw e;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", onAbort);
  }
}

const isTooLarge = (e: unknown) => (e as { name?: unknown } | null)?.name === "PdfTooLarge";

/** Holds a candidate acked `valid` until the backend reports it as Last Good (`settle`). */
export function hold(entry: PdfEntry): void {
  if (isReleased(entry)) return;
  held.set(entry.id, entry);
  reconcile();
}

/** The ack of a held candidate was answered: one not shown by now is released. */
export function settle(entry: PdfEntry): void {
  if (held.get(entry.id) === entry) held.delete(entry.id);
  if (useDocuments.getState().shown !== entry) release(entry);
}

function swap(next: PdfEntry | null) {
  const old = useDocuments.getState().shown;
  if (old === next) return;
  useDocuments.setState({ shown: next, opening: false, error: null, painted: null });
  release(old);
}

/**
 * Brings the displayed document in line with the backend's latest status
 * and whether a pane is mounted. Called on every status and mount change.
 */
function reconcile(): void {
  const status = lastStatus;
  const wanted = mounted > 0 ? (status?.lastGood ?? null) : null;
  const { shown } = useDocuments.getState();
  if (shown && wanted && shown.id === wanted.id) return;
  const candidate = wanted ? held.get(wanted.id) : undefined;
  if (candidate) {
    held.delete(candidate.id);
    swap(candidate);
    return;
  }
  if (!wanted) {
    if (shown) swap(null);
    else if (useDocuments.getState().opening || useDocuments.getState().error) {
      useDocuments.setState({ opening: false, error: null });
    }
    return;
  }
  // Another Main Document (or none shown): nothing of the old one stays.
  if (shown && shown.mainDocument !== wanted.mainDocument) swap(null);
  void display(wanted);
}

/** Opens the Last Good Artifact `a` for display (no ack: the backend already promoted it). */
async function display(a: Artifact): Promise<void> {
  if (!displaySource || displaying.has(a.id) || gaveUp === a.id) return;
  const { opener, source } = displaySource(a);
  const mine = epoch;
  displaying.add(a.id);
  useDocuments.setState({ opening: !useDocuments.getState().shown, error: null });
  const stillWanted = () => mine === epoch && mounted > 0 && lastStatus?.lastGood?.id === a.id;
  let error: ViewerError = "unreadable";
  try {
    for (let attempt = 0; attempt < 2 && stillWanted(); attempt++) {
      try {
        const entry = await openEntry(a, source, opener);
        if (stillWanted() && useDocuments.getState().shown?.id !== a.id) swap(entry);
        else release(entry);
        return;
      } catch (e) {
        if (isTooLarge(e)) error = "tooLarge";
        else if (isDocumentError(e)) error = "invalid";
        else if (!(e instanceof PdfPaintError)) continue; // Transient (IPC, timeout): once more.
        break;
      }
    }
    if (stillWanted()) {
      gaveUp = a.id;
      useDocuments.setState({ opening: false, error });
    }
  } finally {
    displaying.delete(a.id);
    if (useDocuments.getState().opening && !stillWanted()) useDocuments.setState({ opening: false });
  }
}

/** The backend's latest `artifact_status` of the active Main Document. */
export function statusChanged(status: ArtifactStatus | null): void {
  lastStatus = status;
  reconcile();
}

/** How the manager reads an Artifact's PDF (set by the Workspace's Artifact hook). */
export function setDisplaySource(next: ((a: Artifact) => PdfSourceFor) | null): void {
  displaySource = next;
}

/** A pane that shows the PDF mounted; the returned function unmounts it. */
export function attachPane(): () => void {
  mounted += 1;
  gaveUp = null;
  reconcile();
  let attached = true;
  return () => {
    if (!attached) return;
    attached = false;
    mounted -= 1;
    reconcile();
  };
}

/** The displayed document's first page was painted. */
export function painted(entry: PdfEntry): void {
  if (useDocuments.getState().shown === entry) useDocuments.setState({ painted: entry.id });
}

/** A read of the displayed document failed after it opened: show it, keep what is painted. */
export function readFailed(entry: PdfEntry): void {
  if (useDocuments.getState().shown === entry) useDocuments.setState({ error: "unreadable" });
}

/** The Workspace closed (or another opened): every document and open in flight is released. */
export function releaseAll(): void {
  epoch += 1;
  gaveUp = null;
  lastStatus = null;
  displaySource = null;
  const shown = useDocuments.getState().shown;
  useDocuments.setState({ shown: null, opening: false, error: null, painted: null });
  release(shown);
  held.clear();
  for (const load of [...live]) destroyLoad(load);
}

/** Tests: whether any PDF.js load is still alive. */
export function liveLoads(): number {
  return live.size;
}
