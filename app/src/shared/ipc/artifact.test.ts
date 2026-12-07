import { afterEach, beforeEach, describe, expect, it } from "vitest";
import fixtures from "./generated/fixtures.json";
import {
  ARTIFACT_CANDIDATE_EVENT,
  ARTIFACT_READY_EVENT,
  type Artifact,
  BUILD_STATE_EVENT,
  type BuildStatus,
  type EventEnvelope,
  type IpcError,
  ipc,
  setBridge,
} from "./index";
import { MOCK_CORRUPT_PDF_MARKER } from "./mock-artifacts";
import { createMockBridge, mockBuildTiming } from "./mock-bridge";

describe("Artifact contract (M4-05, fixtures written by crates/contract)", () => {
  it("events, DTOs and inputs have the Rust shapes", () => {
    expect(fixtures.artifact.events).toEqual({ candidate: ARTIFACT_CANDIDATE_EVENT, ready: ARTIFACT_READY_EVENT });
    expect(fixtures.artifact.candidateEvent).toMatchObject({
      workspaceGeneration: 2,
      sequence: 0,
      payload: { id: "a2", mainDocument: "tesis.tex", viewerValidated: false, hasSyncTex: false, stale: false },
    });
    expect(fixtures.artifact.status.lastGood).toEqual({
      id: "a1",
      buildId: "11111111-1b2a-4c5d-8e9f-0a1b2c3d4e5f",
      mainDocument: "tesis.tex",
      byteLength: 48213,
      hasSyncTex: true,
      viewerValidated: true,
      stale: true,
      builtAt: "2026-12-06T09:58:00Z",
    });
    expect(fixtures.artifact.statusEmpty).toEqual({ mainDocument: null, lastGood: null, candidate: null });
    expect(fixtures.artifact.statusInput).toEqual({ projectId: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d" });
    expect(fixtures.artifact.readInput).toMatchObject({ begin: 0, end: 65536 });
    expect(fixtures.artifact.ack.verdict).toBe("invalid");
    expect(fixtures.commands).toEqual(
      expect.arrayContaining(["artifact_status", "artifact_get", "artifact_read_pdf", "artifact_ack"]),
    );
  });
});

describe("the mock backend's Artifacts (M4-05)", () => {
  const saved = { ...mockBuildTiming };
  beforeEach(() => Object.assign(mockBuildTiming, { preparing: 1, running: 1, validating: 1, canceling: 1 }));
  afterEach(() => Object.assign(mockBuildTiming, saved));

  async function trustedWorkspace() {
    const bridge = createMockBridge();
    setBridge(bridge);
    const ws = await ipc.projectOpenDialog("Open");
    const id = ws?.project.id ?? "";
    await ipc.projectSetTrust({ projectId: id, change: "grant", confirmed: false });
    const candidates: Artifact[] = [];
    const ready: Artifact[] = [];
    const builds: BuildStatus[] = [];
    await bridge.listen<Artifact>(ARTIFACT_CANDIDATE_EVENT, (e: EventEnvelope<Artifact>) => candidates.push(e.payload));
    await bridge.listen<Artifact>(ARTIFACT_READY_EVENT, (e: EventEnvelope<Artifact>) => ready.push(e.payload));
    await bridge.listen<BuildStatus>(BUILD_STATE_EVENT, (e: EventEnvelope<BuildStatus>) => builds.push(e.payload));
    const build = async () => {
      const n = candidates.length;
      await ipc.buildRequest({ projectId: id, trigger: "manual", requestId: `r${n}` });
      for (let i = 0; i < 200 && candidates.length === n; i++) await new Promise((r) => setTimeout(r, 2));
      const c = candidates.at(-1);
      if (!c || candidates.length === n) throw new Error("no candidate");
      return c;
    };
    return { bridge, id, candidates, ready, builds, build };
  }

  it("a succeeded Build publishes a candidate read in ranges; a valid ack promotes it", async () => {
    const w = await trustedWorkspace();
    expect(await ipc.artifactStatus(w.id)).toEqual({ mainDocument: "main.tex", lastGood: null, candidate: null });
    const c = await w.build();
    expect(c).toMatchObject({ mainDocument: "main.tex", viewerValidated: false });
    const head = new Uint8Array(await ipc.artifactReadPdf(w.id, c.id, 0, 5));
    expect(new TextDecoder().decode(head)).toBe("%PDF-");
    const tail = new Uint8Array(await ipc.artifactReadPdf(w.id, c.id, c.byteLength - 6, c.byteLength + 99));
    expect(new TextDecoder().decode(tail)).toBe("%%EOF\n");
    const status = await ipc.artifactAck(w.id, c.id, "valid");
    expect(status.lastGood).toMatchObject({ id: c.id, viewerValidated: true });
    expect(status.candidate).toBeNull();
    expect(w.ready.map((a) => a.id)).toEqual([c.id]);
    // Answered once: a second ack is refused.
    const again = await ipc.artifactAck(w.id, c.id, "valid").catch((e: IpcError) => e.appError.code);
    expect(again).toBe("CONFLICT");
  });

  it("superseded and unknown candidates are refused; an invalid ack keeps the Last Good Artifact", async () => {
    const w = await trustedWorkspace();
    const first = await w.build();
    await ipc.artifactAck(w.id, first.id, "valid");
    const older = await w.build();
    const newer = await w.build();
    expect(await ipc.artifactAck(w.id, older.id, "valid").catch((e: IpcError) => e.appError.code)).toBe("NOT_FOUND");
    expect(await ipc.artifactAck(w.id, "nope", "valid").catch((e: IpcError) => e.appError.code)).toBe("NOT_FOUND");
    const status = await ipc.artifactAck(w.id, newer.id, "invalid");
    expect(status.lastGood?.id).toBe(first.id);
    expect(w.builds.at(-1)?.last).toMatchObject({
      buildId: newer.buildId,
      status: "failed",
      errorCode: "ARTIFACT_INVALID",
    });
  });

  it("a Main Document marked corrupt yields bytes that are not a PDF", async () => {
    const w = await trustedWorkspace();
    const text = await ipc.fsReadText(w.id, "main.tex");
    await ipc.fsSave({
      projectId: w.id,
      path: "main.tex",
      text: `${MOCK_CORRUPT_PDF_MARKER}\n${text.text}`,
      expectedDiskHash: text.diskHash,
      buffer: { generation: "g", version: 1 },
      eol: "LF",
      bom: false,
    });
    const c = await w.build();
    const bytes = new TextDecoder().decode(await ipc.artifactReadPdf(w.id, c.id, 0, c.byteLength));
    expect(bytes).not.toContain("/Type /Page");
  });

  it("an e2e test can hold a mock Build in running until it lets go", async () => {
    const g = globalThis as { __LATEX_EDITOR_MOCK_HOLD_BUILD__?: boolean };
    g.__LATEX_EDITOR_MOCK_HOLD_BUILD__ = true;
    try {
      const w = await trustedWorkspace();
      await ipc.buildRequest({ projectId: w.id, trigger: "manual", requestId: "held" });
      await new Promise((r) => setTimeout(r, 60));
      expect((await ipc.buildStatus(w.id)).state).toBe("running");
      g.__LATEX_EDITOR_MOCK_HOLD_BUILD__ = false;
      await new Promise((r) => setTimeout(r, 80));
      expect((await ipc.buildStatus(w.id)).last?.status).toBe("succeeded");
    } finally {
      delete g.__LATEX_EDITOR_MOCK_HOLD_BUILD__;
    }
  });
});
