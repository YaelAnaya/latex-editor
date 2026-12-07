import { afterEach, beforeEach, describe, expect, it } from "vitest";
import geometrySection from "../../../../tests/fixtures/synctex-geometry/capítulos/sección.tex?raw";
import geometryMain from "../../../../tests/fixtures/synctex-geometry/main.tex?raw";
import type { IpcBridge } from "./bridge";
import type { AppError } from "./generated/AppError";
import fixtures from "./generated/fixtures.json";
import { ARTIFACT_CANDIDATE_EVENT, type Artifact, type EventEnvelope, type IpcError, ipc, setBridge } from "./index";
import { createMockBridge, mockBuildTiming } from "./mock-bridge";
import {
  holdsPoint,
  MAX_SYNC_RESULTS,
  type MockSyncTexOptions,
  mapSyncTexInput,
  recordedIndex,
  recordedOutput,
  syncTexEditRecords,
  syncTexViewBoxes,
} from "./mock-sync";

/** The AppError a call was refused with (fails the test if it resolved). */
async function refused(call: Promise<unknown>): Promise<AppError> {
  try {
    await call;
  } catch (e) {
    return (e as IpcError).appError;
  }
  throw new Error("expected the call to be refused");
}

describe("SyncTeX contract (M5-03, fixtures written by crates/contract)", () => {
  it("inputs, results, page boxes and error shapes have the Rust shapes", () => {
    const s = fixtures.sync;
    expect(s.forwardInput).toEqual({
      projectId: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d",
      artifactId: "a2",
      path: "capítulos/sección.tex",
      line: 4,
    });
    expect(s.forwardInputColumn).toMatchObject({ line: 8, column: 3 });
    expect(s.boxes[0]).toEqual({ page: 1, x: 70.866135, y: 763.962316, width: 453.543304, height: 8.855677 });
    expect(s.inverseInput).toEqual({
      projectId: s.forwardInput.projectId,
      artifactId: "a2",
      page: 1,
      x: 297.637,
      y: 362.856,
    });
    expect(s.locations).toEqual([
      { path: "capítulos/sección.tex", line: 4, column: null },
      { path: "main.tex", line: 12, column: 7 },
    ]);
    expect(s.pageBoxes[0]).toEqual({ media: [0, 0, 595.276, 841.89], crop: [40, 60, 530, 800], rotate: 90 });
    expect(s.pageBoxesInput).toEqual({ projectId: s.forwardInput.projectId, artifactId: "a2" });
    expect(s.staleError).toEqual({
      code: "STALE_VERSION",
      messageKey: "sync.stale",
      retryable: false,
      details: { path: "chapters/method.tex", reason: "diskChanged" },
    });
    expect(s.notInBuildError.details).toEqual({ path: "chapters/new.tex", reason: "notInBuild" });
    expect(s.unavailableError).toMatchObject({ code: "SYNC_UNAVAILABLE", messageKey: "sync.noFile" });
    expect(s.toolMissingError).toMatchObject({ code: "TOOL_MISSING", details: { tool: "synctex" } });
    expect(fixtures.commands).toEqual(expect.arrayContaining(["sync_forward", "sync_inverse", "artifact_page_boxes"]));
  });

  it("the client sends exactly the contract's inputs", async () => {
    const calls: [string, unknown][] = [];
    const fake: IpcBridge = {
      invoke: (async (command: string, args: unknown) => {
        calls.push([command, args]);
        return [];
      }) as IpcBridge["invoke"],
      listen: async () => () => {},
      channel: () => ({ mockChannel: 0 }),
    };
    setBridge(fake);
    await ipc.syncForward("p", "a", "capítulos/sección.tex", 4);
    await ipc.syncForward("p", "a", "main.tex", 8, 3);
    await ipc.syncInverse("p", "a", 2, 10.5, -3);
    await ipc.artifactPageBoxes("p", "a");
    expect(calls).toEqual([
      ["sync_forward", { input: { projectId: "p", artifactId: "a", path: "capítulos/sección.tex", line: 4 } }],
      ["sync_forward", { input: { projectId: "p", artifactId: "a", path: "main.tex", line: 8, column: 3 } }],
      ["sync_inverse", { input: { projectId: "p", artifactId: "a", page: 2, x: 10.5, y: -3 } }],
      ["artifact_page_boxes", { input: { projectId: "p", artifactId: "a" } }],
    ]);
  });
});

describe("recorded synctex output (tests/fixtures/synctex-geometry/recorded)", () => {
  it("view output becomes line boxes in the CLI's order; empty and malformed output are handled", async () => {
    expect(syncTexViewBoxes(await recordedOutput("main-view-MARKALPHA.txt"))).toEqual([
      { page: 1, x: 70.866135, y: 104.584015 - 8.798183, width: 453.543304, height: 8.798183 },
    ]);
    const alt = syncTexViewBoxes(await recordedOutput("alternatives-view-MARKZETA.txt"));
    expect(alt.map((b) => b.page)).toEqual([1, 1, 2, 2]);
    expect(syncTexViewBoxes(await recordedOutput("empty-edit.txt"))).toEqual([]);
    expect(syncTexEditRecords(await recordedOutput("empty-edit.txt"))).toEqual([]);
    const bad = syncTexViewBoxes(await recordedOutput("malformed-view.txt"));
    expect(bad).toHaveLength(1);
    expect(bad[0]?.page).toBe(2);
    let many = "SyncTeX result begin\n";
    for (let i = 0; i < 40; i++) many += `Output:o\nPage:1\nx:1\ny:2\nh:3\nv:${100 + i}\nW:5\nH:6\n`;
    expect(syncTexViewBoxes(`${many}SyncTeX result end\n`)).toHaveLength(MAX_SYNC_RESULTS);
  });

  it("inverse names map to manifest paths only", async () => {
    const index = await recordedIndex();
    const main = index.recordings.find((r) => r.mainDocument === "main.tex");
    if (!main) throw new Error("no main.tex recording");
    const [gamma] = syncTexEditRecords(await recordedOutput("main-edit-MARKGAMMA.txt"));
    expect(gamma).toMatchObject({ line: 4, column: null });
    const manifest = ["main.tex", "capítulos/sección.tex"];
    expect(mapSyncTexInput(gamma?.input ?? "", main.snapshotRoot, manifest)).toBe("capítulos/sección.tex");
    const root = "/s/src";
    expect(mapSyncTexInput("/s/src/./a/../main.tex", root, manifest)).toBe("main.tex");
    expect(mapSyncTexInput("/s/src/../x/main.tex", root, manifest)).toBeNull();
    expect(mapSyncTexInput("/usr/local/texlive/2026/texmf-dist/tex/latex/base/article.cls", root, manifest)).toBeNull();
    expect(mapSyncTexInput("/s/src/_latex-editor-out/main.aux", root, manifest)).toBeNull();
    expect(mapSyncTexInput("/s/srcx/main.tex", root, manifest)).toBeNull();
    // An NFC name TeX recorded for a file listed NFD.
    const nfd = "capítulos/sección.tex";
    expect(mapSyncTexInput("/s/src/capítulos/sección.tex", root, [nfd])).toBe(nfd);
    expect(mapSyncTexInput("/s/src/capítulos/sección.tex", root, [nfd, "capítulos/sección.tex".normalize("NFC")])).toBe(
      "capítulos/sección.tex",
    );
  });
});

describe("the mock backend's SyncTeX (M5-03)", () => {
  const saved = { ...mockBuildTiming };
  const g = globalThis as { __LATEX_EDITOR_MOCK_SYNCTEX__?: MockSyncTexOptions };
  beforeEach(() => Object.assign(mockBuildTiming, { preparing: 1, running: 1, validating: 1, canceling: 1 }));
  afterEach(() => {
    Object.assign(mockBuildTiming, saved);
    delete g.__LATEX_EDITOR_MOCK_SYNCTEX__;
  });

  /** A mock Build of the mock Project, with `main.tex` replaced by `main` first. */
  async function built(main?: string) {
    const bridge = createMockBridge();
    setBridge(bridge);
    const ws = await ipc.projectOpenDialog("Open");
    const id = ws?.project.id ?? "";
    await ipc.projectSetTrust({ projectId: id, change: "grant", confirmed: false });
    const save = async (path: string, text: string) => {
      const now = await ipc.fsReadText(id, path);
      await ipc.fsSave({
        projectId: id,
        path,
        text,
        expectedDiskHash: now.diskHash,
        buffer: { generation: "g", version: 1 },
        eol: "LF",
        bom: false,
      });
      return now.text;
    };
    if (main !== undefined) {
      // The geometry fixture's included file, so the mock Build finds it.
      await ipc.fsSave({
        projectId: id,
        path: "capítulos/sección.tex",
        text: geometrySection,
        expectedDiskHash: null,
        buffer: { generation: "g", version: 1 },
        eol: "LF",
        bom: false,
      });
      await save("main.tex", main);
    }
    const candidates: Artifact[] = [];
    await bridge.listen<Artifact>(ARTIFACT_CANDIDATE_EVENT, (e: EventEnvelope<Artifact>) => candidates.push(e.payload));
    await ipc.buildRequest({ projectId: id, trigger: "manual", requestId: "r" });
    for (let i = 0; i < 200 && candidates.length === 0; i++) await new Promise((r) => setTimeout(r, 2));
    const a = candidates[0];
    if (!a) throw new Error("no candidate");
    return { id, a, save };
  }

  it("answers nothing and one Letter page without recordings", async () => {
    const { id, a } = await built();
    expect(await ipc.syncForward(id, a.id, "main.tex", 1)).toEqual([]);
    expect(await ipc.syncInverse(id, a.id, 1, 100, 100)).toEqual([]);
    expect(await ipc.artifactPageBoxes(id, a.id)).toEqual([
      { media: [0, 0, 612, 792], crop: [0, 0, 612, 792], rotate: 0 },
    ]);
  });

  it("answers from the recorded CLI output", async () => {
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = { recorded: true };
    const { id, a } = await built(geometryMain);
    const index = await recordedIndex();
    const alpha = index.recordings.find((r) => r.mainDocument === "main.tex")?.queries[0];
    if (!alpha) throw new Error("no MARKALPHA recording");
    expect(alpha).toMatchObject({ marker: "MARKALPHA", path: "main.tex", line: 8 });
    const boxes = await ipc.syncForward(id, a.id, "main.tex", 8);
    expect(boxes).toEqual(syncTexViewBoxes(await recordedOutput(alpha.view)));
    expect(boxes[0]?.page).toBe(1);
    const at = alpha.editAt;
    expect(await ipc.syncInverse(id, a.id, at.page, at.x, at.y)).toEqual([{ path: "main.tex", line: 8, column: null }]);
    // Off every recorded line: nothing, not an error.
    expect(await ipc.syncInverse(id, a.id, 1, 5, 5)).toEqual([]);
    // Lines that are not typeset get SyncTeX's nearest line (recorded); past
    // the file's last line (main.tex has 21 lines for an editor), nothing.
    for (const line of [2, 7, 21]) expect(await ipc.syncForward(id, a.id, "main.tex", line)).not.toEqual([]);
    expect(await ipc.syncForward(id, a.id, "main.tex", 4)).toEqual([]);
    for (const line of [22, 200]) expect(await ipc.syncForward(id, a.id, "main.tex", line)).toEqual([]);
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = { recorded: true, fail: "timeout" };
    expect(await ipc.syncForward(id, a.id, "main.tex", 200)).toEqual([]);
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = { recorded: true };
    const pages = await ipc.artifactPageBoxes(id, a.id);
    expect(pages).toHaveLength(2);
    expect(pages[0]).toEqual({ media: [0, 0, 595.276, 841.89], crop: [0, 0, 595.276, 841.89], rotate: 0 });
  });

  it("mirrors the backend's inverse round trip: a line whose boxes don't hold the point is dropped", async () => {
    // As the real CLI answers `main.tex` line 9 on `multi-file`'s `Equation~\eqref` (M5-04).
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = { recorded: true, editAnswer: [{ path: "main.tex", line: 9 }] };
    const { id, a } = await built(geometryMain);
    const at = (await recordedIndex()).recordings[0]?.queries[0]?.editAt ?? { page: 1, x: 0, y: 0 };
    expect(await ipc.syncInverse(id, a.id, at.page, at.x, at.y)).toEqual([]);
    // Its own line (MARKALPHA, 8) holds the point; another marker's line (MARKBETA, 12) doesn't.
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = {
      recorded: true,
      editAnswer: [
        { path: "main.tex", line: 12 },
        { path: "main.tex", line: 8 },
      ],
    };
    expect(await ipc.syncInverse(id, a.id, at.page, at.x, at.y)).toEqual([{ path: "main.tex", line: 8, column: null }]);
    expect(holdsPoint([{ page: 1, x: 10, y: 100, width: 100, height: 10 }], 1, 9, 112)).toBe(true);
    expect(holdsPoint([{ page: 1, x: 10, y: 100, width: 100, height: 10 }], 1, 7.9, 105)).toBe(false);
    expect(holdsPoint([{ page: 1, x: 10, y: 100, width: 100, height: 10 }], 2, 50, 105)).toBe(false);
  });

  it("refuses a file that changed, was deleted or is not in the Build", async () => {
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = { recorded: true };
    const { id, a, save } = await built(geometryMain);
    const original = await save("main.tex", "changed on disk\n");
    const changed = await refused(ipc.syncForward(id, a.id, "main.tex", 8));
    expect(changed).toEqual({
      code: "STALE_VERSION",
      messageKey: "sync.stale",
      retryable: false,
      details: { path: "main.tex", reason: "diskChanged" },
    });
    const at = (await recordedIndex()).recordings[0]?.queries[0]?.editAt ?? { page: 1, x: 0, y: 0 };
    expect((await refused(ipc.syncInverse(id, a.id, at.page, at.x, at.y))).details).toEqual({
      path: "main.tex",
      reason: "diskChanged",
    });
    await save("main.tex", original);
    expect(await ipc.syncForward(id, a.id, "main.tex", 8)).toHaveLength(1);
    await ipc.fsCreate(id, "nuevo.tex", "file");
    expect(await refused(ipc.syncForward(id, a.id, "nuevo.tex", 1))).toMatchObject({
      code: "STALE_VERSION",
      messageKey: "sync.notInBuild",
      details: { path: "nuevo.tex", reason: "notInBuild" },
    });
    await ipc.fsDelete(id, "main.tex", 1);
    expect((await refused(ipc.syncForward(id, a.id, "main.tex", 8))).details).toEqual({
      path: "main.tex",
      reason: "deleted",
    });
  });

  it("refuses unknown Artifacts, other Workspaces, bad input, and reports tool failures", async () => {
    const { id, a } = await built();
    expect((await refused(ipc.syncForward(id, "nope", "main.tex", 1))).code).toBe("NOT_FOUND");
    expect((await refused(ipc.artifactPageBoxes(id, "nope"))).code).toBe("NOT_FOUND");
    const other = "11111111-2c1a-4f3b-9e5d-7a8b9c0d1e2f";
    expect((await refused(ipc.syncForward(other, a.id, "main.tex", 1))).code).toBe("PROJECT_BUSY");
    expect((await refused(ipc.syncInverse(other, a.id, 1, 1, 1))).code).toBe("PROJECT_BUSY");
    expect((await refused(ipc.syncForward(id, a.id, "main.tex", 0))).details).toEqual({ field: "line" });
    expect((await refused(ipc.syncForward(id, a.id, "../x.tex", 1))).details).toEqual({ field: "path" });
    expect((await refused(ipc.syncInverse(id, a.id, 1, Number.NaN, 1))).details).toEqual({ field: "x" });
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = { fail: "noSyncTex" };
    expect(await refused(ipc.syncInverse(id, a.id, 1, 1, 1))).toEqual({
      code: "SYNC_UNAVAILABLE",
      messageKey: "sync.noFile",
      retryable: false,
    });
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = { fail: "toolMissing" };
    expect(await refused(ipc.syncForward(id, a.id, "main.tex", 1))).toMatchObject({
      code: "TOOL_MISSING",
      messageKey: "sync.toolMissing",
      details: { tool: "synctex" },
    });
    g.__LATEX_EDITOR_MOCK_SYNCTEX__ = { fail: "timeout" };
    expect(await refused(ipc.syncInverse(id, a.id, 1, 1, 1))).toMatchObject({ code: "TIMEOUT", retryable: true });
  });
});
