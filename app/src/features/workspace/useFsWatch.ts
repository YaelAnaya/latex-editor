import { useEffect } from "react";
import { useEditor } from "@/features/editor/editorStore";
import { useExplorer } from "@/features/explorer/explorerStore";
import { createSequenceTracker, events } from "@/shared/ipc";

/**
 * Follows the Project watcher (M2-05): each batch refreshes the Explorer and
 * reconciles open buffers. A rescan or a sequence gap means events were lost, so
 * everything is re-checked. Events of another Project or an older Workspace are dropped.
 * Nothing here saves, so a reload can never trigger a write (no save loops).
 */
export function useFsWatch(projectId: string | undefined) {
  useEffect(() => {
    if (!projectId) return;
    const tracker = createSequenceTracker();
    let live = true;
    let off: (() => void) | undefined;
    void events
      .onFsChanged((env) => {
        if (!live || env.projectId !== projectId) return;
        const delivery = tracker.accept(env);
        if (delivery === "stale") return;
        if (delivery === "gap" || env.payload.rescan) {
          void useExplorer.getState().refreshAll();
          void useEditor.getState().recheckAll();
          return;
        }
        void useExplorer.getState().applyChanges(env.payload.changes);
        void useEditor.getState().external(env.payload.changes);
      })
      .then((unlisten) => {
        if (live) off = unlisten;
        else unlisten();
      });
    return () => {
      live = false;
      off?.();
    };
  }, [projectId]);
}
