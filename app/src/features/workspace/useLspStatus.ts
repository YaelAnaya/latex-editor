import { useEffect } from "react";
import { create } from "zustand";
import { createSequenceTracker, events, ipc, type LspStatus } from "@/shared/ipc";

/** The open Workspace's TexLab status (M3-01); null until known. */
export const useLsp = create<{ status: LspStatus | null }>(() => ({ status: null }));

/**
 * Follows `workspace://lsp-state`: subscribe first, then take the snapshot from
 * `lsp_start` (which also starts TexLab if it isn't running); a sequence gap
 * takes a fresh snapshot (BACKEND_SCHEMA §5).
 */
export function useLspStatus(projectId: string | undefined) {
  useEffect(() => {
    useLsp.setState({ status: null });
    if (!projectId) return;
    const tracker = createSequenceTracker();
    let live = true;
    let off: (() => void) | undefined;
    // An event newer than the snapshot request wins over the snapshot.
    let seen = 0;
    const snapshot = () => {
      const asked = seen;
      return ipc.lspStart(projectId).then(
        (status) => live && seen === asked && useLsp.setState({ status }),
        () => live && seen === asked && useLsp.setState({ status: { state: "failed", reason: "lsp.failed" } }),
      );
    };
    void events
      .onLspState((env) => {
        if (!live || env.projectId !== projectId) return;
        const delivery = tracker.accept(env);
        if (delivery === "stale") return;
        seen += 1;
        if (delivery === "gap") void snapshot();
        else useLsp.setState({ status: env.payload });
      })
      .then((unlisten) => {
        if (live) off = unlisten;
        else unlisten();
        void snapshot();
      });
    return () => {
      live = false;
      off?.();
    };
  }, [projectId]);
}

/** "Restart language server" (after a failure). */
export async function restartLsp(projectId: string) {
  try {
    useLsp.setState({ status: await ipc.lspRestart(projectId) });
  } catch {
    useLsp.setState({ status: { state: "failed", reason: "lsp.failed" } });
  }
}
