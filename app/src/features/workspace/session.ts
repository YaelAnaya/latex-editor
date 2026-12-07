// Session restore and Recovery Draft review (FR-12). Opening a Workspace reopens
// its tabs (cursor, selection, scroll) and panels, then brings back unsaved text
// left by a crash: silently when the file is as it was, through a decision when not.
import { discardDraft, draftChanged, draftSaved, flushDrafts, resetDrafts } from "@/features/editor/drafts";
import { useEditor } from "@/features/editor/editorStore";
import { type RecoveryItem, sameText, useRecovery } from "@/features/editor/recoveryStore";
import { getBuffer, onBufferEvent, scrollTopOf } from "@/features/editor/registry";
import { disconnectLsp } from "@/features/lsp/client";
import { flushViewerState } from "@/features/pdf/viewerState";
import { type DocumentSnapshot, IpcError, ipc, type RecoveryDraft, type SessionState } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { useWorkspaceUi } from "./workspaceStore";

export const SESSION_DELAY = 1000;

let timer: ReturnType<typeof setTimeout> | undefined;
/** The Project whose session is loaded (returning from Settings doesn't reload it). */
let loadedFor: string | null = null;
/** Bumped to abandon a restore that is still running. */
let token = 0;
let restoring = false;

const projectIdNow = () => useWorkspace.getState().current?.project.id;

/** Any change worth remembering: the session is written once things settle. */
export function sessionChanged() {
  if (restoring || !loadedFor) return;
  clearTimeout(timer);
  timer = setTimeout(() => void saveSession(), SESSION_DELAY);
}

function snapshot(projectId: string): SessionState {
  const { tabs, active } = useEditor.getState();
  const ui = useWorkspaceUi.getState();
  return {
    projectId,
    activePath: active,
    layout: {
      sidebarVisible: ui.sidebarVisible,
      pdfVisible: ui.pdfVisible,
      bottomVisible: ui.bottomVisible,
      activity: ui.activity,
    },
    tabs: tabs.flatMap((path) => {
      const b = getBuffer(path);
      // A file that doesn't exist yet comes back through its Recovery Draft instead.
      if (!b || b.snapshot.diskHash === null) return [];
      const { anchor, head } = b.state.selection.main;
      const pos = (offset: number) => {
        const line = b.state.doc.lineAt(offset);
        return { line: line.number - 1, character: offset - line.from };
      };
      return [
        {
          path,
          cursor: pos(head),
          ...(anchor !== head ? { anchor: pos(anchor) } : {}),
          scrollTop: Math.max(0, scrollTopOf(b)),
        },
      ];
    }),
  };
}

/** Writes the session now (normal close, or when a change settles). */
export async function saveSession() {
  clearTimeout(timer);
  timer = undefined;
  const projectId = projectIdNow();
  if (!projectId || projectId !== loadedFor || restoring) return;
  try {
    await ipc.sessionPut(snapshot(projectId));
  } catch {
    // Best effort: the session is a convenience, never a reason to block.
  }
}

async function readDisk(projectId: string, path: string): Promise<DocumentSnapshot | null> {
  try {
    return await ipc.fsReadText(projectId, path);
  } catch (e) {
    if (e instanceof IpcError && e.appError.code === "NOT_FOUND") return null;
    throw e;
  }
}

interface Triage {
  /** The file is as the draft left it: restored as unsaved changes without asking. */
  restore: { draft: RecoveryDraft; disk: DocumentSnapshot | null }[];
  /** Changed or deleted since: the user decides. */
  pending: RecoveryItem[];
}

/** Sorts drafts by what the disk holds now; nothing is applied yet. */
async function triage(projectId: string, drafts: RecoveryDraft[]): Promise<Triage> {
  const out: Triage = { restore: [], pending: [] };
  for (const draft of drafts) {
    let disk: DocumentSnapshot | null;
    try {
      disk = await readDisk(projectId, draft.path);
    } catch {
      continue; // unreadable now (permissions, encoding): the draft stays for next time
    }
    if (disk && sameText(disk.text, draft.text))
      void discardDraft(draft.path, projectId); // nothing to recover
    else if ((disk?.diskHash ?? null) === draft.baseHash) out.restore.push({ draft, disk });
    else out.pending.push({ draft, disk });
  }
  return out;
}

async function restore(projectId: string) {
  const mine = ++token;
  const live = () => mine === token && projectIdNow() === projectId;
  restoring = true;
  try {
    const [session, drafts] = await Promise.all([
      ipc.sessionGet(projectId).catch(() => null),
      ipc.draftList(projectId).catch(() => []),
    ]);
    if (!live()) return;
    const found = await triage(projectId, drafts);
    if (!live()) return;
    const waiting = new Set(found.pending.map((i) => i.draft.path));
    if (session) {
      const { sidebarVisible, pdfVisible, bottomVisible, activity } = session.layout;
      useWorkspaceUi.setState({ sidebarVisible, pdfVisible, bottomVisible, activity });
      // A file whose recovered changes need a decision isn't reopened over them.
      for (const tab of session.tabs.filter((t) => !waiting.has(t.path))) {
        await useEditor.getState().restoreTab(tab);
        if (!live()) return;
      }
    }
    for (const { draft, disk } of found.restore) {
      useEditor.getState().recover(draft, disk);
      // The session's positions were taken on the edited text.
      const tab = session?.tabs.find((t) => t.path === draft.path);
      if (tab) useEditor.getState().placeTab(tab);
    }
    const { tabs } = useEditor.getState();
    const active = session?.activePath && tabs.includes(session.activePath) ? session.activePath : (tabs[0] ?? null);
    useEditor.setState((s) => ({
      active,
      revision: s.revision + 1,
      ...(found.restore.length > 0 ? { notice: { key: "editor.recovered", count: found.restore.length } } : {}),
    }));
    useRecovery.getState().add(found.pending);
  } finally {
    if (mine === token) restoring = false;
  }
}

/** The Workspace for `projectId` is shown: load its session once. */
export async function beginSession(projectId: string) {
  if (loadedFor === projectId) return;
  endSession();
  loadedFor = projectId;
  await restore(projectId);
}

/** The Workspace closed: forget its buffers and bookkeeping (flush first). */
export function endSession() {
  token += 1;
  restoring = false;
  loadedFor = null;
  clearTimeout(timer);
  timer = undefined;
  resetDrafts();
  useRecovery.getState().reset();
  disconnectLsp();
  useEditor.getState().reset();
}

/** Normal close: every Recovery Draft, the session and the PDF viewer state reach the database. */
export async function persistNow() {
  await flushDrafts();
  await saveSession();
  await flushViewerState();
}

// Buffers report edits, selection moves and saves; tabs and panels are watched here.
onBufferEvent((path, e) => {
  if (e === "edit") draftChanged(path);
  else if (e === "saved") draftSaved(path);
  if (e !== "open" && e !== "close") sessionChanged();
});
useEditor.subscribe((s, prev) => {
  if (s.tabs !== prev.tabs || s.active !== prev.active) sessionChanged();
});
useWorkspaceUi.subscribe((s, prev) => {
  if (
    s.sidebarVisible !== prev.sidebarVisible ||
    s.pdfVisible !== prev.pdfVisible ||
    s.bottomVisible !== prev.bottomVisible ||
    s.activity !== prev.activity
  )
    sessionChanged();
});
