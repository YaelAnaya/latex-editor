// `.latexmkrc` notice (ADR-0015, brief §6): Builds always run latexmk with
// `-norc`, so a Project's rc file is never executed. When one is in the
// Project Folder (its root, or next to the Main Document, where latexmk would
// look for it), the Workspace says it is ignored. Purely informational: the
// policy itself is enforced by the backend's closed argv.
import { useEffect } from "react";
import { create } from "zustand";
import { events, ipc } from "@/shared/ipc";

/** The names latexmk reads from a document's directory. */
export const RC_NAMES = [".latexmkrc", "latexmkrc"];

const baseName = (p: string) => p.slice(p.lastIndexOf("/") + 1);
const parentOf = (p: string) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");

interface LatexmkrcState {
  projectId: string | null;
  /** rc files found (Project-relative paths). */
  files: string[];
  /** The user read the explanation and hid the notice for this Workspace. */
  dismissed: boolean;
  /** The "More info" dialog is open. */
  info: boolean;
}

export const useLatexmkrc = create<LatexmkrcState>(() => ({
  projectId: null,
  files: [],
  dismissed: false,
  info: false,
}));

/** Bumped by every check: only the latest one may set the result (checks can finish out of order). */
let latest = 0;

/** Lists the Project root and the Main Document's folder for rc files. */
export async function checkLatexmkrc(projectId: string, mainDocument: string | null): Promise<void> {
  const token = ++latest;
  const dirs = [...new Set(["", mainDocument ? parentOf(mainDocument) : ""])];
  const found: string[] = [];
  for (const dir of dirs) {
    try {
      const entries = await ipc.fsList(projectId, dir);
      for (const e of entries) if (e.kind === "file" && RC_NAMES.includes(e.name)) found.push(e.path);
    } catch {
      // A folder that can't be listed has nothing to warn about.
    }
  }
  if (token === latest && useLatexmkrc.getState().projectId === projectId) useLatexmkrc.setState({ files: found });
}

/** Checks when the Workspace opens or its Main Document changes, and again when an rc file changes on disk. */
export function useLatexmkrcCheck(projectId: string | undefined, mainDocument: string | null) {
  // Each opened Workspace starts with no notice dismissed.
  useEffect(() => {
    if (!projectId) return;
    useLatexmkrc.setState({ projectId, files: [], dismissed: false, info: false });
    return () => useLatexmkrc.setState({ projectId: null, files: [], dismissed: false, info: false });
  }, [projectId]);
  useEffect(() => {
    if (!projectId) return;
    void checkLatexmkrc(projectId, mainDocument);
    let live = true;
    let off: (() => void) | undefined;
    void events
      .onFsChanged((env) => {
        if (!live || env.projectId !== projectId) return;
        if (env.payload.rescan || env.payload.changes.some((c) => RC_NAMES.includes(baseName(c.path))))
          void checkLatexmkrc(projectId, mainDocument);
      })
      .then((unlisten) => {
        if (live) off = unlisten;
        else unlisten();
      });
    return () => {
      live = false;
      off?.();
    };
  }, [projectId, mainDocument]);
}
