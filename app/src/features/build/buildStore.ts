import { useEffect } from "react";
import { create } from "zustand";
import { isSilentSave, useEditor } from "@/features/editor/editorStore";
import { onBufferEvent } from "@/features/editor/registry";
import {
  type AppError,
  type BuildRequestOutcome,
  type BuildStatus,
  type BuildTrigger,
  createSequenceTracker,
  events,
  IpcError,
  ipc,
  toAppError,
} from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";

const asAppError = (e: unknown) => (e instanceof IpcError ? e.appError : toAppError(e));

interface BuildStore {
  /** The backend's Build state (M4-01); null until the first snapshot. Never set optimistically. */
  status: BuildStatus | null;
  /** The save-all guard stopped a Build: these files couldn't be saved. */
  blocked: string[] | null;
  /** The last request was refused (NOT_TRUSTED, TOOL_MISSING, no Main Document…). */
  error: AppError | null;
  /** `% !TEX program` named an engine outside the allowlist; the Project's engine was used. */
  rejectedProgram: string | null;
  /** The failed Build whose notice the user dismissed. */
  dismissedFailure: string | null;
  dismiss(): void;
}

export const useBuild = create<BuildStore>((set) => ({
  status: null,
  blocked: null,
  error: null,
  rejectedProgram: null,
  dismissedFailure: null,
  dismiss: () => set({ blocked: null, error: null, rejectedProgram: null }),
}));

/** Busy: a Build runs (or is being canceled). */
export const isBusy = (s: BuildStatus | null) =>
  !!s && (s.state === "preparing" || s.state === "running" || s.state === "validating" || s.state === "canceling");

/** Bumped by every accepted event: a snapshot or answer requested before it is older and dropped. */
let seen = 0;
const adopt = (asked: number, status: BuildStatus) => {
  if (seen === asked) useBuild.setState({ status });
};

/**
 * Follows `workspace://build-state`: subscribe first, then take the `build_status`
 * snapshot; a sequence gap takes a fresh snapshot (BACKEND_SCHEMA §5).
 */
export function useBuildStatus(projectId: string | undefined) {
  useEffect(() => {
    useBuild.setState({ status: null, blocked: null, error: null, rejectedProgram: null });
    if (!projectId) return;
    const tracker = createSequenceTracker();
    let live = true;
    let off: (() => void) | undefined;
    const snapshot = () => {
      const asked = seen;
      return ipc.buildStatus(projectId).then(
        (status) => live && adopt(asked, status),
        () => {},
      );
    };
    void events
      .onBuildState((env) => {
        if (!live || env.projectId !== projectId) return;
        const delivery = tracker.accept(env);
        if (delivery === "stale") return;
        seen += 1;
        if (delivery === "gap") void snapshot();
        else useBuild.setState({ status: env.payload });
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

let requestCounter = 0;

/**
 * Refusals an automatic Build answers silently: the setup they point at is
 * already visible (Trust notice, toolchain, Main Document notice) and a banner
 * after every save would be noise. A manual Build shows them.
 */
const quietForAuto = (e: AppError) =>
  e.code === "NOT_TRUSTED" || e.code === "TOOL_MISSING" || e.messageKey === "build.noMainDocument";

/** Whether a Build can be requested at all (Trust, a runner); the backend still decides. */
export function canBuild(): boolean {
  const ws = useWorkspace.getState().current;
  const status = useBuild.getState().status;
  return !!ws && ws.capabilities.build && status?.available !== false;
}

/**
 * Requests a Build after saving every dirty buffer (FR-01 + FR-06). If any file
 * fails to save or conflicts, nothing is requested and the files are named:
 * unsaved buffers are never compiled. `clean` ("Clean and rebuild", manual only)
 * empties the output directory before that Build (M4-02).
 */
export async function requestBuild(
  trigger: BuildTrigger,
  { clean = false }: { clean?: boolean } = {},
): Promise<BuildRequestOutcome | null> {
  const ws = useWorkspace.getState().current;
  if (!ws) return null;
  const projectId = ws.project.id;
  const stillOpen = () => useWorkspace.getState().current?.project.id === projectId;
  const saved = await useEditor.getState().saveAllDetailed({ quiet: true, silent: true });
  if (!stillOpen()) return null;
  if (!saved.ok) {
    useBuild.setState({ blocked: saved.failed, error: null });
    return null;
  }
  useBuild.setState({ blocked: null });
  const asked = seen;
  try {
    const active = useEditor.getState().active;
    const out = await ipc.buildRequest({
      projectId,
      trigger,
      requestId: `req-${++requestCounter}`,
      ...(active ? { activePath: active } : {}),
      ...(clean && trigger === "manual" ? { clean: true } : {}),
    });
    if (!stillOpen()) return null;
    if (out.mainDocumentChanged && out.mainDocument) useWorkspace.getState().adoptMainDocument(out.mainDocument);
    useBuild.setState({ error: null, rejectedProgram: out.rejectedProgram });
    adopt(asked, out.status);
    return out;
  } catch (e) {
    const err = asAppError(e);
    if (stillOpen() && !(trigger === "auto" && quietForAuto(err))) useBuild.setState({ error: err });
    return null;
  }
}

export async function cancelBuild(): Promise<void> {
  const ws = useWorkspace.getState().current;
  if (!ws) return;
  const projectId = ws.project.id;
  const asked = seen;
  try {
    const status = await ipc.buildCancel(projectId, useBuild.getState().status?.active?.buildId);
    if (useWorkspace.getState().current?.project.id === projectId) adopt(asked, status);
  } catch (e) {
    if (useWorkspace.getState().current?.project.id === projectId) useBuild.setState({ error: asAppError(e) });
  }
}

/** Automatic Builds are requested only when Auto build is on and the Project is trusted. */
function autoBuildEffective(): boolean {
  const ws = useWorkspace.getState().current;
  return !!ws && ws.settings.autoBuild && canBuild();
}

/**
 * Automatic Builds (TRD §5): after a successful save — not on every keystroke,
 * not on a failed save — request `trigger: "auto"`; the backend debounces and
 * coalesces. With auto-save on, dirty buffers are saved after the debounce.
 */
export function useAutoBuild(projectId: string | undefined) {
  useEffect(() => {
    if (!projectId) return;
    let queued = false;
    let autoSave: ReturnType<typeof setTimeout> | undefined;
    const off = onBufferEvent((_path, e) => {
      // The guard's own saves are silent; any other successful save (Ctrl+S, auto-save,
      // a save that finished while the guard waited for it) schedules the request.
      if (e === "saved" && !isSilentSave() && autoBuildEffective() && !queued) {
        // A save-all reports one event per file: one request for the batch.
        queued = true;
        setTimeout(() => {
          queued = false;
          if (useWorkspace.getState().current?.project.id === projectId) void requestBuild("auto");
        }, 0);
      }
      if (e === "edit" && useWorkspace.getState().current?.settings.autoSave) {
        clearTimeout(autoSave);
        autoSave = setTimeout(
          () => void useEditor.getState().saveAll(),
          useWorkspace.getState().current?.settings.debounceMs ?? 800,
        );
      }
    });
    return () => {
      off();
      clearTimeout(autoSave);
    };
  }, [projectId]);
}

/**
 * Ctrl/Cmd+Enter builds from anywhere in the Workspace. Bound in the capture
 * phase so it never reaches CodeMirror, whose `Mod-Enter` inserts a blank line.
 * Shift (forward SyncTeX) and Alt combinations are left alone; dialogs keep their keys.
 */
export function useBuildShortcut() {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Enter" || !(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey || e.isComposing) return;
      if (e.target instanceof Element && e.target.closest('[role="dialog"],[role="alertdialog"]')) return;
      e.preventDefault();
      e.stopPropagation();
      // Holding the keys down builds once.
      if (!e.repeat && canBuild()) void requestBuild("manual");
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);
}
