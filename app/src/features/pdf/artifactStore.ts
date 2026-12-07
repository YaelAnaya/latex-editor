import { useEffect } from "react";
import { create } from "zustand";
import {
  type Artifact,
  type ArtifactStatus,
  type ArtifactVerdict,
  createSequenceTracker,
  events,
  ipc,
} from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import {
  hold,
  openEntry,
  type PdfEntry,
  PdfPaintError,
  release,
  releaseAll,
  setDisplaySource,
  settle,
  statusChanged,
  useDocuments,
} from "./documents";
import { isDocumentError, MAX_PDF_BYTES, openWithPdfJs, type PdfOpener, type PdfSource } from "./pdfjs";
import { loadViewerState, resetViewerState } from "./viewerState";

/**
 * Why the newest candidate was left un-acked: over the viewer's limit, or it
 * couldn't be read (IPC errors, timeouts) even after a retry. The Build is not
 * failed for it; the backend discards the candidate when a newer one arrives
 * or the Workspace closes, and the Last Good Artifact stays.
 */
export type ArtifactNotice = "tooLarge" | "unreadable";

interface ArtifactStore {
  /**
   * The active Main Document's Last Good Artifact (its `builtAt` is in the
   * failed banner, "Result of the last successful build", M5-02) and pending candidate.
   * From the backend only; null until the first snapshot.
   */
  status: ArtifactStatus | null;
  /** The candidate the viewer is opening. */
  checking: string | null;
  notice: ArtifactNotice | null;
}

export const useArtifacts = create<ArtifactStore>(() => ({ status: null, checking: null, notice: null }));
// The document manager follows every snapshot (`documents.ts`).
useArtifacts.subscribe((s, prev) => {
  if (s.status !== prev.status) statusChanged(s.status);
});

let opener: PdfOpener = openWithPdfJs;
/** Tests replace PDF.js (jsdom has no worker). */
export function setPdfOpener(next: PdfOpener): void {
  opener = next;
}

const current = () => useWorkspace.getState().current;
const isOpen = (projectId: string) => current()?.project.id === projectId;

/** An Artifact's PDF, read in ranges through `artifact_read_pdf`. */
const sourceFor = (projectId: string, a: Artifact): PdfSource => ({
  length: a.byteLength,
  read: (begin, end) => ipc.artifactReadPdf(projectId, a.id, begin, end).then((b) => new Uint8Array(b)),
});

/** Bumped per snapshot request: an answer older than the latest is dropped. */
let asked = 0;

/** Takes a fresh `artifact_status` of the active Main Document (Stale is recomputed). */
export async function refreshArtifacts(projectId: string): Promise<void> {
  const mine = ++asked;
  try {
    const status = await ipc.artifactStatus(projectId);
    if (mine === asked && isOpen(projectId)) useArtifacts.setState({ status });
  } catch {
    // Closed meanwhile, or the backend refused: keep what is shown.
  }
}

/**
 * `artifact_ack` answers with the status of the candidate's Main Document,
 * which is newer than any snapshot still in flight: when it is the active
 * one it is applied at once, so the promoted candidate is shown without
 * waiting for (or being overtaken by) an older snapshot.
 */
function applyAckStatus(projectId: string, status: ArtifactStatus) {
  const shown = useArtifacts.getState().status;
  if (!isOpen(projectId) || !shown || shown.mainDocument !== status.mainDocument) return;
  asked += 1;
  useArtifacts.setState({ status });
}

/** Validations in flight by Artifact id: the event and the snapshot may both ask. */
const inFlight = new Map<string, Promise<ArtifactVerdict | null>>();
/** Candidates already answered (or left un-acked) in this Workspace: never opened twice. */
const answered = new Map<string, ArtifactVerdict | null>();
/** The newest candidate the viewer was asked about: only its problems are shown. */
let newest: string | null = null;
/**
 * The newest candidate per Main Document and the abort of its open: a newer
 * one stops the older open (its reads and worker) and its ack is never sent,
 * since the backend would refuse it (it superseded the older one).
 */
const newestOf = new Map<string, { id: string; abort: AbortController }>();

/** Marks when a candidate arrived, for the first-page paint measure (NFR-03, `PdfPane`). */
export const candidateMark = (id: string) => `pdf-candidate:${id}`;
export function clearCandidateMark(id: string): void {
  try {
    performance.clearMarks(candidateMark(id));
  } catch {
    // No User Timing: nothing to clear.
  }
}

/**
 * Opens a candidate once (`openEntry`: the document and its first page
 * painted, through ranged binary IPC) and answers `artifact_ack`. `valid`
 * promotes it to Last Good Artifact, and the opened document is kept and
 * shown as soon as the backend reports the promotion; `invalid` is sent only
 * when PDF.js says the document itself is broken while opening it
 * ([`isDocumentError`]), which fails the Build with ARTIFACT_INVALID, and the
 * previous document stays. A read error or a timeout is retried once, then
 * the candidate is left un-acked (`unreadable`), like one over the viewer's
 * limit (`tooLarge`) or whose first page PDF.js couldn't paint
 * (`PdfPaintError`): the Build is not failed for what the viewer couldn't
 * do. A candidate replaced by a newer one of its Main Document is abandoned
 * without an ack. The backend decides; a refused ack (superseded, canceled,
 * closed) releases its document and changes nothing. One answer per
 * candidate. Returns the verdict sent, or null when none was sent.
 */
export function validateCandidate(
  projectId: string,
  a: Artifact,
  open: PdfOpener = opener,
): Promise<ArtifactVerdict | null> {
  const running = inFlight.get(a.id);
  if (running) return running;
  if (answered.has(a.id)) return Promise.resolve(answered.get(a.id) ?? null);
  newest = a.id;
  const before = newestOf.get(a.mainDocument);
  if (before && before.id !== a.id) before.abort.abort();
  const abort = new AbortController();
  newestOf.set(a.mainDocument, { id: a.id, abort });
  const p = validate(projectId, a, open, abort.signal)
    .then((v) => {
      // Answers outlive neither their Workspace nor a reopened one.
      if (isOpen(projectId)) answered.set(a.id, v);
      return v;
    })
    .finally(() => {
      inFlight.delete(a.id);
      if (newestOf.get(a.mainDocument)?.id === a.id) newestOf.delete(a.mainDocument);
      // Measured only once it is on screen (PdfPane); otherwise it never will be.
      if (useDocuments.getState().shown?.id !== a.id) clearCandidateMark(a.id);
    });
  inFlight.set(a.id, p);
  return p;
}

const superseded = (a: Artifact) => {
  const n = newestOf.get(a.mainDocument);
  return n !== undefined && n.id !== a.id;
};

async function validate(
  projectId: string,
  a: Artifact,
  open: PdfOpener,
  signal: AbortSignal,
): Promise<ArtifactVerdict | null> {
  useArtifacts.setState({ checking: a.id, notice: null });
  let outcome: ArtifactVerdict | ArtifactNotice = "unreadable";
  let entry: PdfEntry | null = null;
  if (a.byteLength <= 0) outcome = "invalid";
  else if (a.byteLength > MAX_PDF_BYTES) outcome = "tooLarge";
  else {
    const source = sourceFor(projectId, a);
    for (let attempt = 0; attempt < 2 && isOpen(projectId) && !signal.aborted; attempt++) {
      try {
        entry = await openEntry(a, source, open, signal);
        outcome = "valid";
        break;
      } catch (e) {
        if (isDocumentError(e)) {
          outcome = "invalid";
          break;
        }
        // Drawing page 1 failed: retrying would fail the same way.
        if (e instanceof PdfPaintError) break;
        // Transient (IPC, timeout): once more, then give up without a verdict.
      }
    }
  }
  if (useArtifacts.getState().checking === a.id) useArtifacts.setState({ checking: null });
  if (!isOpen(projectId) || signal.aborted || superseded(a)) {
    // Closed, or a newer candidate replaced it: the backend would refuse any answer.
    release(entry);
    return null;
  }
  if (outcome === "tooLarge" || outcome === "unreadable") {
    if (newest === a.id) useArtifacts.setState({ notice: outcome });
    await refreshArtifacts(projectId);
    return null;
  }
  if (entry) hold(entry);
  try {
    applyAckStatus(projectId, await ipc.artifactAck(projectId, a.id, outcome));
  } catch {
    // Superseded, canceled or closed: the backend refused it; nothing changed.
  }
  await refreshArtifacts(projectId);
  // Not shown by now (refused, hidden pane, another Main Document): released.
  if (entry) settle(entry);
  return outcome;
}

/**
 * Follows the Artifact streams of the open Workspace: subscribe first, then
 * take the snapshot (BACKEND_SCHEMA §5). Every candidate is validated by the
 * viewer; promotions and Project Folder changes (Stale) refresh the snapshot.
 * Closing the Workspace releases every PDF the viewer opened.
 */
export function usePdfArtifacts(projectId: string | undefined, mainDocument: string | null | undefined) {
  useEffect(() => {
    useArtifacts.setState({ status: null, checking: null, notice: null });
    if (!projectId) return;
    void loadViewerState(projectId);
    let live = true;
    setDisplaySource((a) => ({ opener, source: sourceFor(projectId, a) }));
    const offs: (() => void)[] = [];
    const candidates = createSequenceTracker();
    const ready = createSequenceTracker();
    const changes = createSequenceTracker();
    let refreshTimer: ReturnType<typeof setTimeout> | undefined;
    const refresh = () => {
      if (live) void refreshArtifacts(projectId);
    };
    const keep = (off: () => void) => {
      if (live) offs.push(off);
      else off();
    };
    void Promise.all([
      events
        .onArtifactCandidate((env) => {
          if (!live || env.projectId !== projectId) return;
          const d = candidates.accept(env);
          if (d === "stale") return;
          if (d === "gap") refresh();
          performance.mark(candidateMark(env.payload.id));
          void validateCandidate(projectId, env.payload);
        })
        .then(keep),
      events
        .onArtifactReady((env) => {
          if (!live || env.projectId !== projectId || ready.accept(env) === "stale") return;
          refresh();
        })
        .then(keep),
      // Stale follows the disk: an external change (never an unsaved edit) refreshes it.
      events
        .onFsChanged((env) => {
          if (!live || env.projectId !== projectId || changes.accept(env) === "stale") return;
          clearTimeout(refreshTimer);
          refreshTimer = setTimeout(refresh, 300);
        })
        .then(keep),
    ]).then(async () => {
      if (!live) return;
      await refreshArtifacts(projectId);
      // A candidate announced before we subscribed still gets its answer.
      const pending = useArtifacts.getState().status?.candidate;
      // Only when no event announced a candidate of that Main Document meanwhile (it would be newer).
      if (live && pending && !newestOf.has(pending.mainDocument) && useArtifacts.getState().checking !== pending.id) {
        void validateCandidate(projectId, pending);
      }
    });
    return () => {
      live = false;
      clearTimeout(refreshTimer);
      for (const off of offs) off();
      answered.clear();
      for (const n of newestOf.values()) n.abort.abort();
      newestOf.clear();
      useArtifacts.setState({ status: null, checking: null, notice: null });
      releaseAll();
      // Flushed by the close flow before the Project closed (`persistNow`).
      resetViewerState();
    };
  }, [projectId]);

  // The active Main Document changed (selector, `% !TEX root`): its own Artifacts.
  useEffect(() => {
    if (projectId && mainDocument !== undefined) void refreshArtifacts(projectId);
  }, [projectId, mainDocument]);
}
