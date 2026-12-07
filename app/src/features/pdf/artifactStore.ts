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
import { isDocumentError, MAX_PDF_BYTES, openWithPdfJs, type PdfOpener } from "./pdfjs";

/**
 * Why the newest candidate was left un-acked: over the viewer's limit, or it
 * couldn't be read (IPC errors, timeouts) even after a retry. The Build is not
 * failed for it; the backend discards the candidate when a newer one arrives
 * or the Workspace closes, and the Last Good Artifact stays.
 */
export type ArtifactNotice = "tooLarge" | "unreadable";

interface ArtifactStore {
  /**
   * The active Main Document's Last Good Artifact (shown as "Last successful
   * build" with its `builtAt` when a later Build fails) and pending candidate.
   * From the backend only; null until the first snapshot.
   */
  status: ArtifactStatus | null;
  /** The candidate the harness is opening with PDF.js. */
  checking: string | null;
  notice: ArtifactNotice | null;
}

export const useArtifacts = create<ArtifactStore>(() => ({ status: null, checking: null, notice: null }));

let opener: PdfOpener = openWithPdfJs;
/** Tests replace PDF.js (jsdom has no worker). */
export function setPdfOpener(next: PdfOpener): void {
  opener = next;
}

const current = () => useWorkspace.getState().current;
const isOpen = (projectId: string) => current()?.project.id === projectId;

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

/** Validations in flight by Artifact id: the event and the snapshot may both ask. */
const inFlight = new Map<string, Promise<ArtifactVerdict | null>>();
/** The newest candidate the harness was asked about: only its problems are shown. */
let newest: string | null = null;

/**
 * The M4-05 harness: opens a candidate with PDF.js through ranged binary IPC
 * and answers `artifact_ack`. `valid` promotes it to Last Good Artifact;
 * `invalid` is sent only when PDF.js says the document itself is broken
 * ([`isDocumentError`]), which fails the Build with ARTIFACT_INVALID. A read
 * error or a timeout is retried once, then the candidate is left un-acked
 * (`unreadable`), like one over the viewer's limit (`tooLarge`): the Build is
 * not failed for what the viewer couldn't do. The backend decides; a
 * superseded or canceled candidate's ack is refused and nothing changes.
 * Returns the verdict sent, or null when none was sent.
 */
export function validateCandidate(
  projectId: string,
  a: Artifact,
  open: PdfOpener = opener,
): Promise<ArtifactVerdict | null> {
  const running = inFlight.get(a.id);
  if (running) return running;
  newest = a.id;
  const p = validate(projectId, a, open).finally(() => inFlight.delete(a.id));
  inFlight.set(a.id, p);
  return p;
}

async function validate(projectId: string, a: Artifact, open: PdfOpener): Promise<ArtifactVerdict | null> {
  useArtifacts.setState({ checking: a.id, notice: null });
  let outcome: ArtifactVerdict | ArtifactNotice = "unreadable";
  if (a.byteLength <= 0) outcome = "invalid";
  else if (a.byteLength > MAX_PDF_BYTES) outcome = "tooLarge";
  else {
    const source = {
      length: a.byteLength,
      read: (begin: number, end: number) =>
        ipc.artifactReadPdf(projectId, a.id, begin, end).then((b) => new Uint8Array(b)),
    };
    for (let attempt = 0; attempt < 2 && isOpen(projectId); attempt++) {
      try {
        await open(source);
        outcome = "valid";
        break;
      } catch (e) {
        if (isDocumentError(e)) {
          outcome = "invalid";
          break;
        }
        // Transient (IPC, timeout): once more, then give up without a verdict.
      }
    }
  }
  if (useArtifacts.getState().checking === a.id) useArtifacts.setState({ checking: null });
  if (!isOpen(projectId)) return null;
  if (outcome === "tooLarge" || outcome === "unreadable") {
    if (newest === a.id) useArtifacts.setState({ notice: outcome });
    await refreshArtifacts(projectId);
    return null;
  }
  try {
    await ipc.artifactAck(projectId, a.id, outcome);
  } catch {
    // Superseded, canceled or closed: the backend refused it; nothing changed.
  }
  await refreshArtifacts(projectId);
  return outcome;
}

/**
 * Follows the Artifact streams of the open Workspace: subscribe first, then
 * take the snapshot (BACKEND_SCHEMA §5). Every candidate is validated by the
 * harness; promotions and Project Folder changes (Stale) refresh the snapshot.
 */
export function useArtifactHarness(projectId: string | undefined, mainDocument: string | null | undefined) {
  useEffect(() => {
    useArtifacts.setState({ status: null, checking: null, notice: null });
    if (!projectId) return;
    let live = true;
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
      if (live && pending && useArtifacts.getState().checking !== pending.id) {
        void validateCandidate(projectId, pending);
      }
    });
    return () => {
      live = false;
      clearTimeout(refreshTimer);
      for (const off of offs) off();
    };
  }, [projectId]);

  // The active Main Document changed (selector, `% !TEX root`): its own Artifacts.
  useEffect(() => {
    if (projectId && mainDocument !== undefined) void refreshArtifacts(projectId);
  }, [projectId, mainDocument]);
}
