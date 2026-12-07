// The SyncTeX actions' logic (M5-04): guards before calling, the sequence
// token, empty answers, `STALE_VERSION`, outside the CropBox, alternatives,
// the chooser, and what clears a result. The editor, the reveal and the Build
// are stubbed; the IPC answers are controlled per call.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Artifact, PageBoxes, SyncBox, SyncLocation } from "@/shared/ipc";
import { setBridge } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { useArtifacts } from "./artifactStore";

const editor = vi.hoisted(() => ({
  active: "main.tex" as string | null,
  line: 8,
  dirty: new Set<string>(),
  disk: new Map<string, string>(),
  compiled: { build: null as { buildId: string } | null, hashes: {} as Record<string, string> },
  revealed: [] as { path: string; line: number }[],
  builds: 0,
}));

vi.mock("@/features/editor/editorStore", () => ({
  useEditor: { getState: () => ({ active: editor.active }) },
}));
vi.mock("@/features/editor/registry", () => ({
  getBuffer: (path: string) =>
    path === editor.active || editor.disk.has(path)
      ? {
          path,
          snapshot: { diskHash: editor.disk.get(path) ?? "h0" },
          state: {
            doc: { lineAt: () => ({ number: editor.line }) },
            selection: { main: { head: 0 } },
          },
        }
      : undefined,
  isDirty: (b: { path: string }) => editor.dirty.has(b.path),
}));
vi.mock("@/features/lsp/navigation", () => ({ paneView: () => null, isMac: false }));
vi.mock("@/features/diagnostics/reveal", () => ({
  revealPosition: async (path: string, pos: { line: number }) => {
    editor.revealed.push({ path, line: pos.line + 1 });
    return true;
  },
}));
vi.mock("@/features/diagnostics/buildDiagnostics", () => ({
  useBuildDiagnostics: { getState: () => ({ build: editor.compiled.build, compiled: editor.compiled.hashes }) },
}));
vi.mock("@/features/build/buildStore", () => ({
  requestBuild: async () => {
    editor.builds += 1;
    return null;
  },
}));

const {
  artifactChanged,
  chooseLocation,
  cycleAlternative,
  dismissMessage,
  markUnitBlocked,
  resetSync,
  saveAndBuild,
  syncForward,
  syncInverse,
  useSync,
} = await import("./sync");

const A4: PageBoxes = { media: [0, 0, 595.276, 841.89], crop: [0, 0, 595.276, 841.89], rotate: 0 };
const artifact = (over: Partial<Artifact> = {}): Artifact => ({
  id: "a1",
  buildId: "b1",
  mainDocument: "main.tex",
  byteLength: 1000,
  hasSyncTex: true,
  viewerValidated: true,
  stale: false,
  builtAt: "2026-12-06T10:00:00Z",
  ...over,
});
const box = (page: number, y: number): SyncBox => ({ page, x: 70.87, y, width: 453.54, height: 6.83 });

/** Answers per command, each call taking the next one (a function, or a promise the test resolves later). */
type Answer = unknown | (() => Promise<unknown>);
let answers: Record<string, Answer[]> = {};
let calls: { command: string; args: unknown }[] = [];
function deferred<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

beforeEach(() => {
  answers = { artifact_page_boxes: [[A4, A4]] };
  calls = [];
  setBridge({
    invoke: async (command, args) => {
      calls.push({ command, args });
      const list = answers[command] ?? [];
      const next = list.length > 1 ? list.shift() : list[0];
      if (typeof next === "function") return (await (next as () => Promise<unknown>)()) as never;
      if (next instanceof Error || (next && typeof next === "object" && "code" in next)) throw next;
      return next as never;
    },
    listen: async () => () => {},
    channel: () => null,
  });
  useWorkspace.setState({ current: { project: { id: "p1" } } as never });
  useArtifacts.setState({ status: { mainDocument: "main.tex", lastGood: artifact(), candidate: null } });
  Object.assign(editor, { active: "main.tex", line: 8, builds: 0 });
  editor.dirty.clear();
  editor.disk.clear();
  editor.revealed.length = 0;
  editor.compiled = { build: null, hashes: {} };
  resetSync();
});
afterEach(() => {
  useWorkspace.setState({ current: null });
  useArtifacts.setState({ status: null });
});

const syncCalls = () => calls.filter((c) => c.command.startsWith("sync_"));
const flush = () => new Promise((r) => setTimeout(r, 0));

describe("forward", () => {
  it("sends the cursor's file and line only and shows the best box, announced", async () => {
    answers.sync_forward = [[box(1, 93.35)]];
    await syncForward();
    expect(syncCalls()).toEqual([
      {
        command: "sync_forward",
        args: { input: { projectId: "p1", artifactId: "a1", path: "main.tex", line: 8 } },
      },
    ]);
    const s = useSync.getState();
    expect(s.highlight).toMatchObject({ artifactId: "a1", current: 0, outside: [false] });
    expect(s.message).toBeNull();
    expect(s.announcement).toMatchObject({ kind: "match", page: 1, index: 1, total: 1 });
  });

  it("an empty answer is 'no match' and never a highlight", async () => {
    answers.sync_forward = [[]];
    await syncForward();
    expect(useSync.getState()).toMatchObject({ highlight: null, message: { kind: "noMatch", direction: "pdf" } });
  });

  it("refuses before calling: a dirty buffer, a disk hash known to differ from the compiled one", async () => {
    editor.dirty.add("main.tex");
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "stale", path: "main.tex" });
    editor.dirty.clear();
    // The Build diagnostics of this Artifact's Build carry the compiled hash.
    editor.compiled = { build: { buildId: "b1" }, hashes: { "main.tex": "compiled" } };
    editor.disk.set("main.tex", "other");
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "stale", path: "main.tex" });
    // Another Build's hashes say nothing about this Artifact.
    editor.compiled = { build: { buildId: "b0" }, hashes: { "main.tex": "compiled" } };
    answers.sync_forward = [[box(1, 93.35)]];
    await syncForward();
    expect(useSync.getState().message).toBeNull();
    expect(syncCalls()).toHaveLength(1);
  });

  it("STALE_VERSION from the backend gets the same notice", async () => {
    answers.sync_forward = [
      {
        code: "STALE_VERSION",
        messageKey: "sync.stale",
        retryable: false,
        details: { path: "main.tex", reason: "diskChanged" },
      },
    ];
    await syncForward();
    expect(useSync.getState()).toMatchObject({ highlight: null, message: { kind: "stale", path: "main.tex" } });
  });

  it("hasSyncTex: false and a /UserUnit block call nothing", async () => {
    useArtifacts.setState({
      status: { mainDocument: "main.tex", lastGood: artifact({ hasSyncTex: false }), candidate: null },
    });
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "unavailable", reason: "noSyncTex" });
    useArtifacts.setState({ status: { mainDocument: "main.tex", lastGood: artifact(), candidate: null } });
    markUnitBlocked("a1");
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "unavailable", reason: "userUnit" });
    expect(syncCalls()).toEqual([]);
  });

  it("no PDF, no source file: said, not called", async () => {
    useArtifacts.setState({ status: { mainDocument: "main.tex", lastGood: null, candidate: null } });
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "noPdf" });
    useArtifacts.setState({ status: { mainDocument: "main.tex", lastGood: artifact(), candidate: null } });
    editor.active = null;
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "noSource" });
    expect(syncCalls()).toEqual([]);
  });

  it("a box outside the visible CropBox is reported instead of shown", async () => {
    answers.artifact_page_boxes = [[{ ...A4, crop: [40, 80, 520, 760] }]];
    answers.sync_forward = [[box(1, 74.9)]];
    await syncForward();
    expect(useSync.getState()).toMatchObject({ message: { kind: "outside" }, highlight: { outside: [true] } });
    expect(useSync.getState().announcement).toBeNull();
  });

  it("only the latest action's answer counts", async () => {
    const slow = deferred<SyncBox[]>();
    answers.sync_forward = [() => slow.promise, [box(2, 70)]];
    const first = syncForward();
    editor.line = 17;
    await syncForward();
    slow.resolve([box(1, 93.35)]);
    await first;
    expect(useSync.getState().highlight?.boxes).toEqual([box(2, 70)]);
    expect(useSync.getState().announcement).toMatchObject({ page: 2 });
  });

  it("alternatives cycle both ways and wrap, each one announced", async () => {
    answers.sync_forward = [[box(1, 700), box(1, 760), box(2, 80)]];
    await syncForward();
    const seen = () => {
      const a = useSync.getState().announcement;
      return a?.kind === "match" ? `${a.page}:${a.index}/${a.total}` : "";
    };
    expect(seen()).toBe("1:1/3");
    cycleAlternative(1);
    expect(seen()).toBe("1:2/3");
    cycleAlternative(1);
    expect(seen()).toBe("2:3/3");
    cycleAlternative(1);
    expect(seen()).toBe("1:1/3");
    cycleAlternative(-1);
    expect(seen()).toBe("2:3/3");
    expect(syncCalls()).toHaveLength(1);
  });

  it("an answer asked of a replaced Artifact is dropped (forward)", async () => {
    const slow = deferred<SyncBox[]>();
    answers.sync_forward = [() => slow.promise];
    const asked = syncForward();
    await flush();
    // A new Build's PDF became the Last Good Artifact meanwhile.
    useArtifacts.setState({ status: { mainDocument: "main.tex", lastGood: artifact({ id: "a2" }), candidate: null } });
    artifactChanged("a2");
    slow.resolve([box(1, 93.35)]);
    await asked;
    expect(useSync.getState()).toMatchObject({ highlight: null, message: null });
    // Even when only the store changed (no notification yet), the answer is checked against the shown PDF.
    const late = deferred<SyncBox[]>();
    answers.sync_forward = [() => late.promise];
    const again = syncForward();
    await flush();
    useArtifacts.setState({ status: { mainDocument: "main.tex", lastGood: artifact({ id: "a3" }), candidate: null } });
    late.resolve([box(1, 93.35)]);
    await again;
    expect(useSync.getState().highlight).toBeNull();
  });

  it("STALE_VERSION says why: different revision (Save and build), not in the PDF, deleted", async () => {
    const stale = (reason: string) => ({
      code: "STALE_VERSION",
      messageKey: "sync.stale",
      retryable: false,
      details: { path: "refs.bib", reason },
    });
    answers.sync_forward = [stale("notInBuild"), stale("deleted"), stale("diskChanged")];
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "notInBuild", path: "refs.bib" });
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "deleted", path: "refs.bib" });
    await syncForward();
    expect(useSync.getState().message).toEqual({ kind: "stale", path: "refs.bib" });
  });

  it("a notice shows the hidden PDF pane; at compact width the pane takes the focus", async () => {
    const { useWorkspaceUi } = await import("@/features/workspace/workspaceStore");
    useWorkspaceUi.setState({ pdfVisible: false });
    editor.active = null;
    await syncForward();
    expect(useWorkspaceUi.getState().pdfVisible).toBe(true);
    const width = window.innerWidth;
    Object.defineProperty(window, "innerWidth", { value: 800, configurable: true });
    try {
      useWorkspaceUi.setState({ compactPane: "editor" });
      editor.active = "main.tex";
      answers.sync_forward = [[box(1, 93.35)]];
      await syncForward();
      expect(useWorkspaceUi.getState().compactPane).toBe("pdf");
      const { takePdfFocus } = await import("./sync");
      expect(takePdfFocus()).toBe(true);
      expect(takePdfFocus()).toBe(false);
    } finally {
      Object.defineProperty(window, "innerWidth", { value: width, configurable: true });
    }
  });

  it("a new Last Good Artifact clears the result; the same one keeps it", async () => {
    answers.sync_forward = [[box(1, 93.35)]];
    await syncForward();
    artifactChanged("a1");
    expect(useSync.getState().highlight).not.toBeNull();
    artifactChanged("a2");
    expect(useSync.getState().highlight).toBeNull();
  });
});

describe("inverse", () => {
  const at = async () => ({ page: 1, point: { x: 297.6, y: 100.2 } });
  const loc = (path: string, line: number): SyncLocation => ({ path, line, column: null });

  it("one location: the editor opens there (reveal) and it is announced", async () => {
    answers.sync_inverse = [[loc("main.tex", 8)]];
    await syncInverse(at, "a1");
    expect(calls.find((c) => c.command === "sync_inverse")?.args).toEqual({
      input: { projectId: "p1", artifactId: "a1", page: 1, x: 297.6, y: 100.2 },
    });
    expect(editor.revealed).toEqual([{ path: "main.tex", line: 8 }]);
    expect(useSync.getState().announcement).toMatchObject({ kind: "source", path: "main.tex", line: 8 });
  });

  it("several: a chooser (dirty alternatives dropped); a dirty best location is refused", async () => {
    editor.disk.set("capítulos/sección.tex", "h0");
    editor.disk.set("notes.tex", "h0");
    editor.dirty.add("notes.tex");
    answers.sync_inverse = [[loc("main.tex", 8), loc("notes.tex", 2), loc("capítulos/sección.tex", 4)]];
    await syncInverse(at, "a1");
    expect(useSync.getState().chooser?.locations).toEqual([loc("main.tex", 8), loc("capítulos/sección.tex", 4)]);
    expect(editor.revealed).toEqual([]);
    await chooseLocation(loc("capítulos/sección.tex", 4), "a1");
    expect(useSync.getState().chooser).toBeNull();
    expect(editor.revealed).toEqual([{ path: "capítulos/sección.tex", line: 4 }]);

    answers.sync_inverse = [[loc("notes.tex", 2)]];
    await syncInverse(at, "a1");
    expect(useSync.getState().message).toEqual({ kind: "stale", path: "notes.tex" });
    expect(editor.revealed).toHaveLength(1);
  });

  it("nothing found, no selection, another Artifact: said, no jump", async () => {
    answers.sync_inverse = [[]];
    await syncInverse(at, "a1");
    expect(useSync.getState().message).toEqual({ kind: "noMatch", direction: "source" });
    await syncInverse(async () => ({ kind: "noSelection" }), "a1");
    expect(useSync.getState().message).toEqual({ kind: "noSelection" });
    await syncInverse(at, "old");
    expect(useSync.getState().message).toEqual({ kind: "noPdf" });
    expect(editor.revealed).toEqual([]);
    expect(syncCalls()).toHaveLength(1);
  });

  it("an answer asked of a replaced Artifact never jumps (inverse)", async () => {
    const slow = deferred<SyncLocation[]>();
    answers.sync_inverse = [() => slow.promise];
    const asked = syncInverse(at, "a1");
    await flush();
    useArtifacts.setState({ status: { mainDocument: "main.tex", lastGood: artifact({ id: "a2" }), candidate: null } });
    artifactChanged("a2");
    slow.resolve([loc("main.tex", 8)]);
    await asked;
    expect(editor.revealed).toEqual([]);
    expect(useSync.getState().message).toBeNull();
    // A chooser of the old PDF: choosing in it does nothing either.
    await chooseLocation(loc("main.tex", 8), "a1");
    expect(editor.revealed).toEqual([]);
  });

  it("only the latest action's answer jumps", async () => {
    const slow = deferred<SyncLocation[]>();
    answers.sync_inverse = [() => slow.promise, [loc("main.tex", 12)]];
    const first = syncInverse(at, "a1");
    await flush(); // its call is in flight
    await syncInverse(at, "a1");
    slow.resolve([loc("main.tex", 8)]);
    await first;
    expect(editor.revealed).toEqual([{ path: "main.tex", line: 12 }]);
  });
});

describe("notices", () => {
  it("Save and build runs a manual Build (the M4-01 guard saves first) and the focus goes back", async () => {
    const origin = document.createElement("button");
    document.body.append(origin);
    origin.focus();
    editor.dirty.add("main.tex");
    await syncForward();
    const other = document.createElement("button");
    document.body.append(other);
    other.focus();
    saveAndBuild();
    await flush();
    expect(editor.builds).toBe(1);
    expect(useSync.getState().message).toBeNull();
    expect(document.activeElement).toBe(origin);
    // Dismiss too.
    await syncForward();
    other.focus();
    dismissMessage();
    expect(document.activeElement).toBe(origin);
    origin.remove();
    other.remove();
  });
});
