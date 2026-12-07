import { describe, expect, it } from "vitest";
import { COMMANDS } from "./commands";
import { IpcError, isAppError, toAppError } from "./errors";
import { createSequenceTracker } from "./events";
import fixtures from "./generated/fixtures.json";
import { BUILD_STATE_EVENT, FS_CHANGED_EVENT, ipc, setBridge } from "./index";
import { createMockBridge, mockBuildTiming } from "./mock-bridge";
import { isAppInfo, isSettings } from "./validate";

describe("IPC contract (fixtures written by crates/contract)", () => {
  it("the TS command map, the mock and the Rust contract list the same commands", () => {
    const rust = [...fixtures.commands].sort();
    expect(Object.keys(COMMANDS).sort()).toEqual(rust);
    expect(Object.keys(createMockBridge().handlers).sort()).toEqual(rust);
  });

  it("Rust-serialized DTOs pass the frontend validators", () => {
    expect(isAppError(fixtures.appError)).toBe(true);
    expect(isAppInfo(fixtures.appInfo)).toBe(true);
    expect(isSettings(fixtures.settings)).toBe(true);
    expect(fixtures.settingsPatch).toEqual({ theme: "light" });
    expect(fixtures.logEvent).toMatchObject({ workspaceGeneration: 1, sequence: 7, payload: { stream: "stdout" } });
    expect(fixtures.events.fsChanged).toBe(FS_CHANGED_EVENT);
    expect(fixtures.fsChangedEvent).toMatchObject({
      workspaceGeneration: 2,
      sequence: 0,
      payload: {
        rescan: false,
        changes: [{ path: "capítulos/intro.tex", kind: "file" }, { kind: "removed" }, { kind: "dir" }],
      },
    });
    expect(fixtures.fsChangedEvent.payload.changes[1]).not.toHaveProperty("diskHash");
  });

  it("Build DTOs (M4-01, clean M4-02, failedTool M4-03): request, outcome, state event and settings", () => {
    expect(fixtures.events.buildState).toBe(BUILD_STATE_EVENT);
    expect(fixtures.buildRequest).toEqual({
      projectId: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d",
      trigger: "manual",
      requestId: "r1",
      activePath: "capítulos/intro.tex",
      clean: true,
    });
    expect(fixtures.buildStateEvent).toMatchObject({
      sequence: 5,
      payload: {
        state: "running",
        pending: "auto",
        last: { status: "failed", errorCode: "TOOL_FAILED", failedTool: "biber" },
        available: true,
      },
    });
    expect(fixtures.buildRequestOutcome).toMatchObject({ disposition: "queued", mainDocumentChanged: true });
    expect(fixtures.buildStatusIdle).toEqual({
      state: "idle",
      active: null,
      pending: null,
      last: null,
      available: false,
    });
    expect(fixtures.buildCancelInput).toEqual({ projectId: "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d" });
    expect(fixtures.workspaceState.settings).toEqual({
      engine: "pdflatex",
      autoBuild: true,
      autoSave: false,
      debounceMs: 800,
      timeoutSeconds: 120,
    });
    expect(fixtures.projectUpdateSettings.patch).toEqual({ debounceMs: 10 });
  });

  it("the mock clamps Project settings like the backend", async () => {
    const bridge = createMockBridge();
    setBridge(bridge);
    const ws = await ipc.projectOpenDialog("Open");
    const id = ws?.project.id ?? "";
    expect(await ipc.projectUpdateSettings(id, { debounceMs: 10, timeoutSeconds: 9999, engine: "xelatex" })).toEqual({
      engine: "xelatex",
      autoBuild: true,
      autoSave: false,
      debounceMs: 300,
      timeoutSeconds: 600,
    });
    // Without Trust nothing starts.
    const err = await ipc.buildRequest({ projectId: id, trigger: "manual", requestId: "r" }).catch((e: unknown) => e);
    expect((err as IpcError).appError.code).toBe("NOT_TRUSTED");
    expect((await ipc.buildStatus(id)).state).toBe("idle");
  });

  it("a mock Build left running by one bridge never emits into the next one", async () => {
    const saved = { ...mockBuildTiming };
    Object.assign(mockBuildTiming, { preparing: 5, running: 5, validating: 5, canceling: 5 });
    try {
      setBridge(createMockBridge());
      const ws = await ipc.projectOpenDialog("Open");
      const id = ws?.project.id ?? "";
      await ipc.projectSetTrust({ projectId: id, change: "grant", confirmed: false });
      await ipc.buildRequest({ projectId: id, trigger: "manual", requestId: "r" });
      // The next test's bridge: the first Build's phase timers must stay silent.
      const next = createMockBridge();
      const seen: unknown[] = [];
      await next.listen(BUILD_STATE_EVENT, (env) => seen.push(env));
      await new Promise((r) => setTimeout(r, 60));
      expect(seen).toEqual([]);
    } finally {
      Object.assign(mockBuildTiming, saved);
    }
  });
});

describe("errors", () => {
  it("rejections always become AppError", () => {
    expect(toAppError(fixtures.appError)).toBe(fixtures.appError);
    expect(toAppError("invalid args `patch` for command `settings_update`")).toMatchObject({
      code: "INTERNAL",
      messageKey: "error.ipc",
    });
    expect(toAppError(new Error("x")).details).toEqual({ message: "x" });
    expect(isAppError({ code: "NOPE", messageKey: "k", retryable: false })).toBe(false);
  });

  it("the client wraps backend errors in IpcError", async () => {
    setBridge(createMockBridge());
    const err = await ipc.settingsUpdate({ editorFontSize: 99 }).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(IpcError);
    expect((err as IpcError).appError).toMatchObject({
      code: "INVALID_ARGUMENT",
      details: { field: "editorFontSize" },
    });
  });
});

describe("event sequence tracking", () => {
  const env = (workspaceGeneration: number, sequence: number) => ({
    workspaceGeneration,
    sequence,
    emittedAt: "",
    payload: null,
  });

  it("accepts in-order events, flags gaps and drops stale ones", () => {
    const t = createSequenceTracker();
    expect([env(1, 0), env(1, 1), env(1, 3), env(1, 2), env(1, 3)].map((e) => t.accept(e))).toEqual([
      "ok",
      "ok",
      "gap",
      "stale",
      "stale",
    ]);
    expect(t.accept(env(2, 0))).toBe("ok");
    expect(t.accept(env(1, 9))).toBe("stale");
    expect(t.accept(env(3, 4))).toBe("gap");
  });

  it("the mock delivers envelopes to listeners", async () => {
    const bridge = createMockBridge();
    const got: number[] = [];
    const off = await bridge.listen<null>("workspace://build-state", (e) => got.push(e.sequence));
    bridge.emit("workspace://build-state", env(1, 0));
    off();
    bridge.emit("workspace://build-state", env(1, 1));
    expect(got).toEqual([0]);
  });
});

describe("trust through the IPC client (mock mirrors the backend state machine)", () => {
  const id = "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d";

  it("untrusted → grant → restricted shell-escape needs confirmation → revoke", async () => {
    setBridge(createMockBridge());
    expect(await ipc.projectCapabilities(id)).toEqual({
      build: false,
      git: false,
      shellEscape: null,
      texlabPath: false,
    });
    const early = await ipc
      .projectSetTrust({ projectId: id, change: "enableRestrictedShellEscape", confirmed: true })
      .catch((e: IpcError) => e.appError.code);
    expect(early).toBe("NOT_TRUSTED");
    expect((await ipc.projectSetTrust({ projectId: id, change: "grant", confirmed: false })).build).toBe(true);
    const unconfirmed = await ipc
      .projectSetTrust({ projectId: id, change: "enableRestrictedShellEscape", confirmed: false })
      .catch((e: IpcError) => e.appError.messageKey);
    expect(unconfirmed).toBe("error.needsConfirmation");
    expect(
      (await ipc.projectSetTrust({ projectId: id, change: "enableRestrictedShellEscape", confirmed: true }))
        .shellEscape,
    ).toBe("restricted");
    expect(await ipc.projectSetTrust({ projectId: id, change: "revoke", confirmed: false })).toEqual({
      build: false,
      git: false,
      shellEscape: null,
      texlabPath: false,
    });
    expect(await ipc.projectCapabilities("not-a-uuid").catch((e: IpcError) => e.appError.code)).toBe(
      "INVALID_ARGUMENT",
    );
  });

  it("Rust-serialized toolchain and capability DTOs have the expected shapes", () => {
    expect(fixtures.toolchainReport.tools.map((t) => t.state)).toEqual(["ready", "missing", "invalid"]);
    expect(fixtures.capabilities).toEqual({ build: true, git: true, shellEscape: "restricted", texlabPath: true });
    expect(fixtures.projectSetTrust).toMatchObject({ change: "enableRestrictedShellEscape", confirmed: true });
  });
});
