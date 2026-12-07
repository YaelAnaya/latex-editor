// The Build log tab's data (M4-04): the output of one Build, streamed by
// `build_logs` in chunks per stream (stdout/stderr) with byte offsets. The
// lines live outside React state (an append-only array; the store only counts
// them), so a 20 MiB log doesn't copy itself on every chunk. Following the same
// Build again resumes from the bytes already received.
import { useEffect } from "react";
import { create } from "zustand";
import { IpcError, ipc, type LogChunk, type LogCursor } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { useBuild } from "./buildStore";

export type Stream = "stdout" | "stderr";
export interface LogLine {
  stream: Stream;
  text: string;
}

interface BuildLogStore {
  /** The Build whose log is shown; null before any. */
  buildId: string | null;
  /** Bumped whenever lines are added (the array is appended in place). */
  version: number;
  cursor: LogCursor;
  truncated: Record<Stream, boolean>;
  /** That Build has no log (it ended before latexmk ran, or the log is gone). */
  missing: boolean;
  /** When the shown Build started and ended (this window's clock), for the elapsed time. */
  startedAt: number | null;
  endedAt: number | null;
  /** Per-stream filter and follow-tail: kept while the tab is switched. */
  show: Record<Stream, boolean>;
  follow: boolean;
  setShow(stream: Stream, on: boolean): void;
  setFollow(on: boolean): void;
}

let lines: LogLine[] = [];
const partial: Record<Stream, string> = { stdout: "", stderr: "" };

export const useBuildLog = create<BuildLogStore>((set) => ({
  buildId: null,
  version: 0,
  cursor: { stdout: 0, stderr: 0 },
  truncated: { stdout: false, stderr: false },
  missing: false,
  startedAt: null,
  endedAt: null,
  show: { stdout: true, stderr: true },
  follow: true,
  setShow: (stream, on) => set((s) => ({ show: { ...s.show, [stream]: on } })),
  setFollow: (follow) => set({ follow }),
}));

/** Every complete line, then the unfinished last line of each stream. */
export function logLines(): LogLine[] {
  const tail: LogLine[] = [];
  for (const stream of ["stdout", "stderr"] as const) if (partial[stream]) tail.push({ stream, text: partial[stream] });
  return tail.length ? [...lines, ...tail] : lines;
}

function reset(buildId: string | null) {
  if (buildId === null) followed = null;
  lines = [];
  partial.stdout = "";
  partial.stderr = "";
  useBuildLog.setState((s) => ({
    buildId,
    version: s.version + 1,
    cursor: { stdout: 0, stderr: 0 },
    truncated: { stdout: false, stderr: false },
    missing: false,
    startedAt: null,
    endedAt: null,
  }));
}

/** Bumped by every `follow`: chunks of an older stream are ignored. */
let token = 0;
/** The Build whose log was last asked for. */
let followed: string | null = null;

function append(c: LogChunk, again: () => void) {
  const s = useBuildLog.getState();
  const at = s.cursor[c.stream];
  if (c.offset !== at) {
    // A gap (or a repeat): ask again from what we have.
    if (c.offset > at) again();
    return;
  }
  const text = partial[c.stream] + c.text;
  const parts = text.split("\n");
  partial[c.stream] = parts.pop() ?? "";
  for (const p of parts) lines.push({ stream: c.stream, text: p.endsWith("\r") ? p.slice(0, -1) : p });
  useBuildLog.setState({
    version: s.version + 1,
    // The source bytes the chunk covers, never the text's length: an invalid
    // byte arrives as U+FFFD, three bytes of text for one of source.
    cursor: { ...s.cursor, [c.stream]: Math.max(at, c.end) },
    truncated: c.truncated ? { ...s.truncated, [c.stream]: true } : s.truncated,
  });
}

/**
 * Streams `buildId`'s log into the tab: from the start for another Build,
 * from the bytes already received for the same one (a reconnect).
 */
export async function followBuildLog(projectId: string, buildId: string): Promise<void> {
  if (useBuildLog.getState().buildId !== buildId) reset(buildId);
  followed = buildId;
  const mine = ++token;
  const again = () => {
    if (mine === token) void followBuildLog(projectId, buildId);
  };
  try {
    await ipc.buildLogs({ projectId, buildId, cursor: useBuildLog.getState().cursor }, (c) => {
      if (mine === token && useBuildLog.getState().buildId === buildId) append(c, again);
    });
  } catch (e) {
    if (mine === token && e instanceof IpcError && e.appError.code === "NOT_FOUND")
      useBuildLog.setState({ missing: true });
  }
}

/**
 * Follows the running Build's log (from `running` on, when latexmk starts) and
 * keeps the elapsed time; the last Build's log is shown until another starts.
 */
export function useBuildLogStream(projectId: string | undefined) {
  useEffect(() => {
    reset(null);
    if (!projectId) return;
    const sync = () => {
      const status = useBuild.getState().status;
      const s = useBuildLog.getState();
      const active = status?.active;
      if (active && active.buildId !== s.buildId) {
        reset(active.buildId);
        useBuildLog.setState({ startedAt: Date.now() });
      }
      // After a reload of the window the backend still knows the last Build: show its log.
      if (!active && !s.buildId && status?.last) reset(status.last.buildId);
      const current = useBuildLog.getState();
      if (active && (status.state === "running" || status.state === "validating") && followed !== active.buildId) {
        void followBuildLog(projectId, active.buildId);
      }
      if (!active && current.buildId && current.startedAt && !current.endedAt)
        useBuildLog.setState({ endedAt: Date.now() });
      // A Build that ended before it was followed (it never ran, or ran too
      // briefly to be seen running): its log, or that it has none.
      if (!active && current.buildId && followed !== current.buildId) void followBuildLog(projectId, current.buildId);
    };
    sync();
    return useBuild.subscribe(sync);
  }, [projectId]);
}

// A log belongs to one Project.
useWorkspace.subscribe((s, prev) => {
  if (s.current?.project.id !== prev.current?.project.id) reset(null);
});
