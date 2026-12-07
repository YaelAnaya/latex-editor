// Closing a Project or the app (APP_FLOW §7): unsaved changes are saved, discarded
// or the close is canceled; an active Build is canceled or the user keeps
// editing; then Recovery Drafts and the session are flushed. The backend stops
// a canceled Build's whole process tree before the Project closes or the app exits.
import { create } from "zustand";
import { cancelBuild, useBuild } from "@/features/build/buildStore";
import { discardDraft } from "@/features/editor/drafts";
import { useEditor } from "@/features/editor/editorStore";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { endSession, persistNow } from "./session";

export type CloseChoice = "save" | "discard" | "cancel";
export type BuildChoice = "cancelBuild" | "keepEditing";

interface CloseFlow {
  /** Files with unsaved changes the user is being asked about (empty: no question). */
  dirty: string[];
  answer: ((c: CloseChoice) => void) | null;
  /** Set while asking "Cancel Build and close / Keep editing". */
  answerBuild: ((c: BuildChoice) => void) | null;
}

export const useCloseFlow = create<CloseFlow>(() => ({ dirty: [], answer: null, answerBuild: null }));

/** A Build that is compiling (or preparing to); one already canceling needs no question. */
const buildActive = () => {
  const state = useBuild.getState().status?.state;
  return state === "preparing" || state === "running" || state === "validating";
};

let pending: Promise<boolean> | null = null;

async function resolveChanges(): Promise<boolean> {
  if (!useWorkspace.getState().current) return true;
  const dirtySet = useBuffers.getState().dirty;
  const dirty = useEditor.getState().tabs.filter((p) => dirtySet.has(p));
  let discards: string[] = [];
  if (dirty.length > 0) {
    const choice = await new Promise<CloseChoice>((answer) => useCloseFlow.setState({ dirty, answer }));
    useCloseFlow.setState({ dirty: [], answer: null });
    if (choice === "cancel") return false;
    // A failed or conflicting save keeps the Workspace open with its tabs.
    if (choice === "save" && !(await useEditor.getState().saveAll())) return false;
    // Discarding deletes Recovery Drafts: only once the close is certain (below).
    if (choice === "discard") discards = dirty;
  }
  if (buildActive()) {
    const choice = await new Promise<BuildChoice>((answerBuild) => useCloseFlow.setState({ answerBuild }));
    useCloseFlow.setState({ answerBuild: null });
    // Keep editing: the discarded buffers are still dirty, so their drafts stay.
    if (choice === "keepEditing") return false;
    await cancelBuild();
  }
  await Promise.all(discards.map((p) => discardDraft(p)));
  await persistNow();
  return true;
}

/** Resolves unsaved changes and flushes recovery data. False: stay in the Workspace. */
export function prepareClose(): Promise<boolean> {
  pending ??= resolveChanges().finally(() => {
    pending = null;
  });
  return pending;
}

/** "Close project": back to Welcome only once nothing unsaved is left unresolved. */
export async function closeProject(): Promise<boolean> {
  if (!(await prepareClose())) return false;
  endSession();
  await useWorkspace.getState().close();
  return true;
}
