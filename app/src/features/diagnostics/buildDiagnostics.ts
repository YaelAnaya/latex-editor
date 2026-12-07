// Build diagnostics (M4-04, FR-09 Build part): what the last Build that ended
// reported, from `workspace://diagnostics`. Kept apart from the language
// server's (store.ts): a new Build replaces only these, and LSP updates never
// touch them. A canceled Build sends nothing, so the previous ones stay.
//
// Stale: the backend sends, for each file a diagnostic points at, the hash it
// compiled. Once that file no longer matches (an edit in its buffer, a save, a
// change on disk), its diagnostics are marked stale until the next Build.
// Jumps follow edits made since: positions are mapped from the compiled text.
import type { Text } from "@codemirror/state";
import { useEffect } from "react";
import { create } from "zustand";
import { useBuild } from "@/features/build/buildStore";
import { getBuffer, isDirty, onBufferEvent } from "@/features/editor/registry";
import { changesBetween } from "@/features/lsp/workspace";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { type BuildDiagnostics, createSequenceTracker, events, onBuildDiagnostics } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { offsetOf } from "./reveal";
import type { Diagnostic, Position } from "./store";

export interface BuildSummary {
  buildId: string;
  status: BuildDiagnostics["status"];
  errorCode: string | null;
  failedTool: string | null;
  /** Where a failure is explained: Problems or the Build log (APP_FLOW §4). */
  explainedIn: "problems" | "log";
}

interface BuildDiagnosticsStore {
  /** The Build these come from; null before any Build ended in this Workspace. */
  build: BuildSummary | null;
  items: Diagnostic[];
  /** Project path → SHA-256 of the text that Build compiled. */
  compiled: Record<string, string>;
  receive(payload: BuildDiagnostics): void;
  /** Recomputes whether `path`'s diagnostics are stale. */
  refresh(path: string): void;
  clear(): void;
}

/** Failures that end a Build before latexmk runs: no log to look at. */
const BEFORE_RUN = new Set(["LIMIT_EXCEEDED", "CONFLICT", "NOT_FOUND", "PATH_DENIED", "IO_ERROR", "INVALID_ARGUMENT"]);

/**
 * Where a failed Build is explained (M4-04): Problems when its log has errors,
 * it failed before latexmk ran or a named tool failed; the Build log otherwise
 * (a timeout, no PDF).
 */
function explainedIn(p: BuildDiagnostics): "problems" | "log" {
  const inProblems =
    p.diagnostics.some((d) => d.severity === "error") ||
    !!p.failedTool ||
    BEFORE_RUN.has(p.errorCode ?? "") ||
    p.errorCode === "INTERNAL";
  return inProblems ? "problems" : "log";
}

/**
 * Opens the bottom panel where Build `buildId`'s failure is explained (the PDF
 * pane's failed banner, M5-02): by the rule above when its diagnostics are the
 * ones shown, the Build log otherwise (its candidate was rejected after it
 * ended, or its diagnostics were replaced).
 */
export function showBuildFailure(buildId: string | null): void {
  useWorkspaceUi.setState({ bottomVisible: true, bottomTab: failureTab(buildId) });
}

/** The bottom tab `showBuildFailure` opens for Build `buildId` (Problems for null), so its button can say which. */
export function failureTab(buildId: string | null): "problems" | "log" {
  if (buildId === null) return "problems";
  const build = useBuildDiagnostics.getState().build;
  return build && build.buildId === buildId ? build.explainedIn : "log";
}

/** The compiled text of open, unchanged files: positions are mapped from it. */
const bases = new Map<string, Text>();
/**
 * The latest disk hash the watcher reported per path (null: removed), kept
 * across Builds: a file not open that changed after its Build's snapshot, even
 * before that Build's diagnostics arrived, still compares as changed.
 */
const disk = new Map<string, string | null>();

function isStale(path: string, compiled: Record<string, string>): boolean {
  const want = compiled[path];
  if (!want) return false;
  const b = getBuffer(path);
  if (b) return isDirty(b) || b.snapshot.diskHash !== want;
  return disk.has(path) && disk.get(path) !== want;
}

function captureBasis(path: string, compiled: Record<string, string>) {
  const b = getBuffer(path);
  if (b && !isDirty(b) && b.snapshot.diskHash === compiled[path]) bases.set(path, b.baseDoc);
}

export const useBuildDiagnostics = create<BuildDiagnosticsStore>((set, get) => ({
  build: null,
  items: [],
  compiled: {},
  receive: (p) => {
    bases.clear();
    const compiled = Object.fromEntries(p.compiled.map((f) => [f.path, f.sha256]));
    for (const path of Object.keys(compiled)) captureBasis(path, compiled);
    const items: Diagnostic[] = p.diagnostics.map((d) => ({
      id: d.id,
      source: "build",
      severity: d.severity,
      message: d.message,
      ...(d.code ? { code: d.code } : {}),
      ...(d.location ? { location: d.location } : {}),
      ...(d.accuracy ? { accuracy: d.accuracy } : {}),
      buildId: p.buildId,
      stale: d.location ? isStale(d.location.path, compiled) : false,
    }));
    // A failure the log doesn't explain (a missing or failing tool, a timeout,
    // no PDF…) is still a problem: one unlocated row, worded by the UI.
    const explained = p.errorCode === "TOOL_FAILED" && !p.failedTool && items.some((d) => d.severity === "error");
    if (p.status === "failed" && !explained)
      items.unshift({
        id: `build-${p.buildId}-outcome`,
        source: "build",
        severity: "error",
        message: p.errorCode ?? "",
        buildId: p.buildId,
        outcome: { errorCode: p.errorCode, failedTool: p.failedTool },
        stale: false,
      });
    set({
      build: {
        buildId: p.buildId,
        status: p.status,
        errorCode: p.errorCode,
        failedTool: p.failedTool,
        explainedIn: explainedIn(p),
      },
      items,
      compiled,
    });
  },
  refresh: (path) => {
    const { compiled, items } = get();
    if (!compiled[path]) return;
    const stale = isStale(path, compiled);
    if (!items.some((d) => d.location?.path === path && d.stale !== stale)) return;
    set({ items: items.map((d) => (d.location?.path === path ? { ...d, stale } : d)) });
  },
  clear: () => {
    bases.clear();
    disk.clear();
    set({ build: null, items: [], compiled: {} });
  },
}));

/** Offset in the buffer's current text of a Build diagnostic's position (mapped across edits since the Build). */
export function buildOffset(path: string, doc: Text, p: Position): number {
  const basis = bases.get(path);
  if (!basis || basis === doc) return offsetOf(doc, p);
  return changesBetween(basis, doc).mapPos(offsetOf(basis, p), 1);
}

onBufferEvent((path, e) => {
  const { compiled, refresh } = useBuildDiagnostics.getState();
  if (!compiled[path] || e === "selection") return;
  if (e === "open" && !bases.has(path)) captureBasis(path, compiled);
  if (e === "close") bases.delete(path);
  refresh(path);
});

/**
 * Follows `workspace://diagnostics` for the open Workspace. Each payload is a
 * Build's whole set, so a sequence gap needs no snapshot. A failed Build opens
 * the bottom panel where its explanation is: Problems when it has errors (or
 * failed before latexmk ran), the Build log otherwise (APP_FLOW §4).
 */
export function useBuildDiagnosticsStream(projectId: string | undefined) {
  useEffect(() => {
    useBuildDiagnostics.getState().clear();
    if (!projectId) return;
    const tracker = createSequenceTracker();
    const fsTracker = createSequenceTracker();
    let live = true;
    const offs: (() => void)[] = [];
    const keep = (p: Promise<() => void>) =>
      void p.then((off) => {
        if (live) offs.push(off);
        else off();
      });
    keep(
      onBuildDiagnostics((env) => {
        if (!live || env.projectId !== projectId || tracker.accept(env) === "stale") return;
        const p = env.payload;
        const before = useBuildDiagnostics.getState().build;
        useBuildDiagnostics.getState().receive(p);
        if (p.status !== "failed") return;
        // Automatic Builds run after every save: only the first failure of a
        // streak moves the panel; a manual Build's failure always does.
        const status = useBuild.getState().status;
        const trigger =
          status?.active?.buildId === p.buildId
            ? status.active.trigger
            : status?.last?.buildId === p.buildId
              ? status.last.trigger
              : "manual";
        if (trigger === "auto" && before?.status === "failed") return;
        useWorkspaceUi.setState({ bottomVisible: true, bottomTab: explainedIn(p) });
      }),
    );
    // Files that aren't open: a change on disk makes their diagnostics stale.
    keep(
      events.onFsChanged((env) => {
        if (!live || env.projectId !== projectId || fsTracker.accept(env) === "stale") return;
        const { compiled, refresh } = useBuildDiagnostics.getState();
        for (const c of env.payload.changes) {
          if (c.kind !== "file" && c.kind !== "removed") continue;
          disk.set(c.path, c.kind === "file" ? (c.diskHash ?? null) : null);
          if (compiled[c.path]) refresh(c.path);
        }
      }),
    );
    return () => {
      live = false;
      for (const off of offs) off();
    };
  }, [projectId]);
}

// Diagnostics belong to one Project.
useWorkspace.subscribe((s, prev) => {
  if (s.current?.project.id !== prev.current?.project.id) useBuildDiagnostics.getState().clear();
});
