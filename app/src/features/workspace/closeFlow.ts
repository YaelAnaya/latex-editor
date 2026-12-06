// Closing a Project or the app (APP_FLOW §7): unsaved changes are saved, discarded
// or the close is canceled; then Recovery Drafts and the session are flushed.
import { create } from "zustand";
import { discardDraft } from "@/features/editor/drafts";
import { useEditor } from "@/features/editor/editorStore";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { endSession, persistNow } from "./session";

export type CloseChoice = "save" | "discard" | "cancel";

interface CloseFlow {
  /** Files with unsaved changes the user is being asked about (empty: no question). */
  dirty: string[];
  answer: ((c: CloseChoice) => void) | null;
}

export const useCloseFlow = create<CloseFlow>(() => ({ dirty: [], answer: null }));

let pending: Promise<boolean> | null = null;

async function resolveChanges(): Promise<boolean> {
  if (!useWorkspace.getState().current) return true;
  const dirtySet = useBuffers.getState().dirty;
  const dirty = useEditor.getState().tabs.filter((p) => dirtySet.has(p));
  if (dirty.length > 0) {
    const choice = await new Promise<CloseChoice>((answer) => useCloseFlow.setState({ dirty, answer }));
    useCloseFlow.setState({ dirty: [], answer: null });
    if (choice === "cancel") return false;
    // A failed or conflicting save keeps the Workspace open with its tabs.
    if (choice === "save" && !(await useEditor.getState().saveAll())) return false;
    if (choice === "discard") await Promise.all(dirty.map((p) => discardDraft(p)));
  }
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
