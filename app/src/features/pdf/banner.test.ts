import { describe, expect, it } from "vitest";
import type { Artifact, BuildStatus } from "@/shared/ipc";
import { nextOutcomes, type Outcomes, paneMessages } from "./banner";

// M5-02 (APP_FLOW §4, UX brief §6): which banner, badges and empty state the
// PDF pane shows, from the Build outcomes it follows and the Artifact status.

type Last = NonNullable<BuildStatus["last"]>;
const build = (buildId: string, status: Last["status"], mainDocument = "main.tex"): Last => ({
  buildId,
  trigger: "manual",
  mainDocument,
  engine: "pdflatex",
  status,
  errorCode: status === "failed" ? "TOOL_FAILED" : null,
  failedTool: null,
});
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
const outcomesOf = (...lasts: Last[]): Outcomes => lasts.reduce<Outcomes>((o, l) => nextOutcomes(o, l), {});

describe("Build outcomes per Main Document", () => {
  it("a canceled Build changes nothing; a later finished Build replaces the outcome", () => {
    const failed = outcomesOf(build("b2", "failed"));
    expect(failed).toEqual({ "main.tex": { buildId: "b2", failed: true } });
    expect(nextOutcomes(failed, build("b3", "canceled"))).toBe(failed);
    expect(outcomesOf(build("b2", "failed"), build("b3", "canceled"), build("b4", "succeeded"))).toEqual({
      "main.tex": { buildId: "b4", failed: false },
    });
    // A rejected candidate turns its (succeeded) Build into a failed one.
    expect(outcomesOf(build("b5", "succeeded"), build("b5", "failed"))).toEqual({
      "main.tex": { buildId: "b5", failed: true },
    });
    expect(nextOutcomes(failed, null)).toBe(failed);
  });

  it("each Main Document keeps its own outcome", () => {
    const o = outcomesOf(build("b1", "failed", "main.tex"), build("b2", "succeeded", "otro.tex"));
    expect(o["main.tex"]?.failed).toBe(true);
    expect(o["otro.tex"]?.failed).toBe(false);
  });
});

describe("banner truth table", () => {
  it("failed with a Last Good Artifact: 'Result of the last successful build' with its time, and the badge", () => {
    const m = paneMessages({
      lastGood: artifact(),
      outcome: { buildId: "b2", failed: true },
      notice: null,
      error: null,
    });
    expect(m.banner).toEqual({ kind: "failed", builtAt: "2026-12-06T10:00:00Z", buildId: "b2" });
    expect(m).toMatchObject({ failedBadge: true, outOfDate: false, empty: null });
  });

  it("failed without a Last Good Artifact: the 'No PDF yet' empty state, no banner", () => {
    const m = paneMessages({ lastGood: null, outcome: { buildId: "b1", failed: true }, notice: null, error: null });
    expect(m).toEqual({ banner: null, failedBadge: false, outOfDate: false, empty: "noPdfYet" });
    expect(paneMessages({ lastGood: null, outcome: undefined, notice: null, error: null }).empty).toBe("noPdf");
  });

  it("failed, then canceled: still failed", () => {
    const outcome = outcomesOf(build("b2", "failed"), build("b3", "canceled"))["main.tex"];
    expect(paneMessages({ lastGood: artifact(), outcome, notice: null, error: null }).banner?.kind).toBe("failed");
  });

  it("stale only: the stale banner and the 'Out of date' badge", () => {
    const m = paneMessages({
      lastGood: artifact({ stale: true }),
      outcome: { buildId: "b1", failed: false },
      notice: null,
      error: null,
    });
    expect(m).toEqual({ banner: { kind: "stale" }, failedBadge: false, outOfDate: true, empty: null });
  });

  it("failed and stale: the failed banner wins, the 'Out of date' badge stays", () => {
    const m = paneMessages({
      lastGood: artifact({ stale: true }),
      outcome: { buildId: "b2", failed: true },
      notice: null,
      error: null,
    });
    expect(m.banner?.kind).toBe("failed");
    expect(m).toMatchObject({ failedBadge: true, outOfDate: true });
  });

  it("a successful Build clears the failed banner", () => {
    const outcome = outcomesOf(build("b2", "failed"), build("b3", "succeeded"))["main.tex"];
    expect(paneMessages({ lastGood: artifact(), outcome, notice: null, error: null })).toEqual({
      banner: null,
      failedBadge: false,
      outOfDate: false,
      empty: null,
    });
  });

  it("a Main Document switch shows the other Main Document's own outcome", () => {
    const outcomes = outcomesOf(build("b1", "failed", "main.tex"), build("b2", "succeeded", "otro.tex"));
    const other = paneMessages({
      lastGood: artifact({ mainDocument: "otro.tex" }),
      outcome: outcomes["otro.tex"],
      notice: null,
      error: null,
    });
    expect(other.banner).toBeNull();
    // A Main Document never built in this session has no outcome: no banner.
    expect(
      paneMessages({ lastGood: artifact({ mainDocument: "nuevo.tex" }), outcome: undefined, notice: null, error: null })
        .banner,
    ).toBeNull();
  });

  it("the M5-01 notices use the same banner: a viewer error, then a candidate notice, then failed, then stale", () => {
    const failedStale = { lastGood: artifact({ stale: true }), outcome: { buildId: "b2", failed: true } };
    expect(paneMessages({ ...failedStale, notice: "tooLarge", error: "unreadable" }).banner).toEqual({
      kind: "error",
      error: "unreadable",
    });
    expect(paneMessages({ ...failedStale, notice: "tooLarge", error: null }).banner).toEqual({
      kind: "notice",
      notice: "tooLarge",
    });
  });
});
