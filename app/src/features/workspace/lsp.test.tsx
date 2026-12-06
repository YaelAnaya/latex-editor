import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { LSP_STATE_EVENT, type LspStatus } from "@/shared/ipc";
import { defaultHandlers } from "@/shared/ipc/mock-bridge";
import { renderWorkspace } from "@/test-utils";

type Rendered = Awaited<ReturnType<typeof renderWorkspace>>;

const emitter = (r: Rendered) => {
  let sequence = 0;
  return (payload: LspStatus, opts: { seq?: number; projectId?: string; gen?: number } = {}) =>
    act(async () => {
      r.bridge.emit(LSP_STATE_EVENT, {
        projectId: opts.projectId ?? r.id,
        workspaceGeneration: opts.gen ?? 1,
        sequence: opts.seq ?? sequence++,
        emittedAt: "2026-12-05T10:00:00Z",
        payload,
      });
    });
};

const status = () => screen.getByText(/^TexLab: /);

describe("TexLab status (M3-01)", () => {
  it("shows the snapshot taken after subscribing, then follows the events", async () => {
    const r = await renderWorkspace();
    await waitFor(() => expect(status()).toHaveTextContent("TexLab: ready"));
    const emit = emitter(r);
    await emit({ state: "degraded" });
    expect(status()).toHaveTextContent("TexLab: restarting…");
    await emit({ state: "ready" });
    expect(status()).toHaveTextContent("TexLab: ready");
  });

  it("a failure offers Restart; a missing sidecar explains instead", async () => {
    const base = defaultHandlers();
    const restart = vi.fn(base.lsp_restart);
    const r = await renderWorkspace({ handlers: { ...base, lsp_restart: restart } });
    await waitFor(() => expect(status()).toHaveTextContent("TexLab: ready"));
    const emit = emitter(r);
    await emit({ state: "failed", reason: "lsp.failed" });
    expect(status()).toHaveTextContent("TexLab: unavailable");
    expect(status().parentElement).toHaveAttribute("title", expect.stringMatching(/stopped working/));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Restart TexLab" })));
    expect(restart).toHaveBeenCalledWith({ projectId: r.id });
    expect(status()).toHaveTextContent("TexLab: starting…");

    await emit({ state: "failed", reason: "lsp.missing" });
    expect(screen.queryByRole("button", { name: "Restart TexLab" })).not.toBeInTheDocument();
    expect(status().parentElement).toHaveAttribute("title", expect.stringMatching(/isn't included/));
  });

  it("drops stale and foreign events; a sequence gap takes a fresh snapshot", async () => {
    const base = defaultHandlers();
    const start = vi.fn(base.lsp_start);
    const r = await renderWorkspace({ handlers: { ...base, lsp_start: start } });
    await waitFor(() => expect(status()).toHaveTextContent("TexLab: ready"));
    const emit = emitter(r);
    await emit({ state: "degraded" }, { seq: 0 });
    await emit({ state: "failed" }, { seq: 0 }); // stale (same sequence)
    await emit({ state: "failed" }, { projectId: "00000000-0000-4000-8000-0000000000ff", seq: 1 });
    await emit({ state: "failed" }, { gen: 0, seq: 5 }); // older Workspace
    expect(status()).toHaveTextContent("TexLab: restarting…");
    const calls = start.mock.calls.length;
    await emit({ state: "degraded" }, { seq: 4 }); // 1..3 lost
    await waitFor(() => expect(start.mock.calls.length).toBe(calls + 1));
    await waitFor(() => expect(status()).toHaveTextContent("TexLab: ready"));
  });
});
