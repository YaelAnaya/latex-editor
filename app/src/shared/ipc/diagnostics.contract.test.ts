import { describe, expect, it } from "vitest";
import fixtures from "./generated/fixtures.json";
import { DIAGNOSTICS_EVENT, ipc, type LogChunk, setBridge } from "./index";
import { createMockBridge, mockBuildTiming } from "./mock-bridge";

describe("Build diagnostics and log contract (M4-04)", () => {
  it("Rust-serialized diagnostics, log cursor and event name match the frontend", () => {
    expect(fixtures.diagnosticsEventName).toBe(DIAGNOSTICS_EVENT);
    const p = fixtures.buildDiagnosticsEvent.payload;
    expect(p).toMatchObject({ status: "failed", errorCode: "TOOL_FAILED", failedTool: null });
    expect(p.diagnostics[0]).toMatchObject({
      source: "build",
      severity: "error",
      accuracy: "exact",
      stale: false,
      location: { path: "capítulos/roto.tex", range: { start: { line: 2, character: 0 } } },
    });
    expect(p.diagnostics[0]?.message.split("\n")).toEqual(["Undefined control sequence.", "l.3 \\foo"]);
    // Unlocated: no location and no accuracy, never an empty placeholder.
    expect(p.diagnostics[1]).not.toHaveProperty("location");
    expect(p.diagnostics[1]).not.toHaveProperty("accuracy");
    expect(p.compiled).toEqual([{ path: "capítulos/roto.tex", sha256: "ab".repeat(32) }]);
    expect(fixtures.buildLogsInput).toEqual({
      projectId: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d",
      buildId: "8d1f2c3e-1b2a-4c5d-8e9f-0a1b2c3d4e5f",
      cursor: { stdout: 4096, stderr: 12 },
    });
  });

  it("the mock streams a Build's log with byte offsets and resumes from a cursor", async () => {
    const saved = { ...mockBuildTiming };
    Object.assign(mockBuildTiming, { preparing: 5, running: 20, validating: 5 });
    try {
      setBridge(createMockBridge());
      const ws = await ipc.projectCreateDialog({ title: "Año", language: "es", bibliography: false, git: false }, "x");
      const projectId = ws?.project.id ?? "";
      const out = await ipc.buildRequest({ projectId, trigger: "manual", requestId: "r" });
      const buildId = out.status.active?.buildId ?? "";
      await new Promise((r) => setTimeout(r, 80));
      const chunks: LogChunk[] = [];
      await ipc.buildLogs({ projectId, buildId }, (c) => chunks.push(c));
      await new Promise((r) => setTimeout(r, 20));
      const text = chunks.map((c) => c.text).join("");
      expect(text).toContain("This is pdfTeX");
      expect(chunks[0]?.offset).toBe(0);
      const bytes = new TextEncoder().encode(text).length;
      // Resuming at the end sends nothing more; from the middle, exactly the rest.
      const again: LogChunk[] = [];
      await ipc.buildLogs({ projectId, buildId, cursor: { stdout: bytes, stderr: 0 } }, (c) => again.push(c));
      await new Promise((r) => setTimeout(r, 20));
      expect(again).toEqual([]);
      await ipc.buildLogs({ projectId, buildId, cursor: { stdout: 10, stderr: 0 } }, (c) => again.push(c));
      await new Promise((r) => setTimeout(r, 20));
      expect(again.map((c) => c.offset)).toEqual([10]);
      expect(again[0]?.text).toBe(new TextDecoder().decode(new TextEncoder().encode(text).slice(10)));
      await expect(ipc.buildLogs({ projectId, buildId: "nope" }, () => {})).rejects.toMatchObject({
        appError: { code: "NOT_FOUND" },
      });
    } finally {
      Object.assign(mockBuildTiming, saved);
    }
  });
});
