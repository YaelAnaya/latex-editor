import { EditorView } from "@codemirror/view";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useEditor } from "@/features/editor/editorStore";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import type { LogChunk, LogCursor } from "@/shared/ipc";
import { mockBuildTiming, postToChannel } from "@/shared/ipc/mock-bridge";
import { renderWorkspace } from "@/test-utils";
import { LOG_ROW } from "./BuildLogPanel";
import { followBuildLog, useBuildLog } from "./buildLog";
import { requestBuild, useBuild } from "./buildStore";

const view = () => EditorView.findFromDOM(document.querySelector(".cm-editor") as HTMLElement) as EditorView;
const logView = () => screen.getByRole("log", { name: "Build log" });
const rowsInDom = () => document.querySelectorAll("[data-row]");

// Whole Builds run in these tests: room for a loaded machine.
vi.setConfig({ testTimeout: 20_000 });

const saved = { ...mockBuildTiming };
beforeEach(() => {
  Object.assign(mockBuildTiming, { preparing: 10, running: 1500, validating: 10, canceling: 10 });
  useBuildLog.setState({ show: { stdout: true, stderr: true }, follow: true });
});
afterEach(() => Object.assign(mockBuildTiming, saved));

describe("Build log tab (M4-04)", () => {
  it("streams the running Build's output, filters per stream and names the process without a percentage", async () => {
    await renderWorkspace();
    await act(async () => void (await useEditor.getState().open("capítulos/intro.tex")));
    await screen.findByRole("tab", { name: /intro\.tex/, selected: true });
    act(() => {
      const line = view().state.doc.line(2);
      view().dispatch({ changes: { from: line.from, to: line.to, insert: "\\noExisteNada" } });
    });
    act(() => useWorkspaceUi.setState({ bottomTab: "log" }));
    expect(screen.getByText("No builds yet.")).toBeInTheDocument();
    await act(async () => void (await requestBuild("manual")));
    // Output arrives while latexmk runs, before the Build ends.
    await screen.findByText(/This is pdfTeX/);
    expect(useBuild.getState().status?.state).toBe("running");
    expect(screen.getByText(/^latexmk · pdfLaTeX · running… · \d+ s$/)).toBeInTheDocument();
    expect(screen.queryByText(/%/)).not.toBeInTheDocument();
    // The list is not a live region: lines are never announced (the status bar announces the state).
    expect(logView()).toHaveAttribute("aria-live", "off");
    await waitFor(() => expect(useBuild.getState().status?.last?.status).toBe("failed"), { timeout: 5000 });
    // Errors switch the bottom panel to Problems; the log keeps its content.
    act(() => useWorkspaceUi.setState({ bottomTab: "log" }));
    await screen.findByText("./capítulos/intro.tex:2: Undefined control sequence.");
    expect(screen.getByText(/^latexmk · pdfLaTeX · failed · \d+ s$/)).toBeInTheDocument();
    expect(screen.getAllByText("Latexmk: Errors, so I did not complete making targets")).toHaveLength(2);

    // Per-stream filters; they survive switching tabs.
    fireEvent.click(screen.getByRole("button", { name: "Output" }));
    expect(screen.getByRole("button", { name: "Output" })).toHaveAttribute("aria-pressed", "false");
    expect(screen.queryByText(/This is pdfTeX/)).not.toBeInTheDocument();
    expect(screen.getAllByText("Latexmk: Errors, so I did not complete making targets")).toHaveLength(1);
    act(() => useWorkspaceUi.setState({ bottomTab: "problems" }));
    act(() => useWorkspaceUi.setState({ bottomTab: "log" }));
    expect(await screen.findByRole("button", { name: "Output" })).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(screen.getByRole("button", { name: "Output" }));
    fireEvent.click(screen.getByRole("button", { name: "Error output" }));
    expect(screen.getAllByText("Latexmk: Errors, so I did not complete making targets")).toHaveLength(1);
    expect(screen.getByText(/This is pdfTeX/)).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Follow output" })).toBeChecked();

    // "Show the build log" from the status bar opens it.
    act(() => useWorkspaceUi.setState({ bottomVisible: false, bottomTab: "refs" }));
    fireEvent.click(screen.getByRole("button", { name: /^Build: failed/ }));
    expect(useWorkspaceUi.getState()).toMatchObject({ bottomVisible: true, bottomTab: "log" });
  });

  it("invalid bytes never shift the cursor: the stream continues and a reconnect resumes after them", async () => {
    const { bridge, id } = await renderWorkspace();
    const calls: (LogCursor | undefined)[] = [];
    // Like the backend: stdout `a\xE9b\nnext\n`, the invalid byte decoded as U+FFFD
    // (3 bytes of text for 1 of source); `end` counts the source.
    bridge.handlers.build_logs = ({ input, onChunk }) => {
      calls.push(input.cursor);
      queueMicrotask(() => {
        if ((input.cursor?.stdout ?? 0) === 0) {
          postToChannel(onChunk, { stream: "stdout", offset: 0, end: 4, text: "a�b\n", truncated: false });
          postToChannel(onChunk, { stream: "stdout", offset: 4, end: 9, text: "next\n", truncated: false });
        } else {
          postToChannel(onChunk, { stream: "stdout", offset: 9, end: 14, text: "more\n", truncated: false });
        }
      });
      return null;
    };
    act(() => useWorkspaceUi.setState({ bottomTab: "log" }));
    await act(async () => {
      await followBuildLog(id, "00000000-0000-4000-9000-000000000079");
    });
    await screen.findByText("next");
    expect(screen.getByText("a�b")).toBeInTheDocument();
    expect(useBuildLog.getState().cursor.stdout).toBe(9);
    await act(async () => {
      await followBuildLog(id, "00000000-0000-4000-9000-000000000079");
    });
    await screen.findByText("more");
    expect(calls).toEqual([
      { stdout: 0, stderr: 0 },
      { stdout: 9, stderr: 0 },
    ]);
    expect(useBuildLog.getState().cursor.stdout).toBe(14);
  });

  it("a 20 MiB-class log stays virtualized, shows its truncation and resumes from the cursor after a reconnect", async () => {
    const { bridge, id } = await renderWorkspace();
    const calls: (LogCursor | undefined)[] = [];
    // The source bytes, as the process wrote them: 200,000 lines, every 1000th
    // with a Latin-1 byte that isn't UTF-8. Chunks of about 60 KB end on a
    // line; offsets and `end` count these bytes, the text is their decoding.
    const encoder = new TextEncoder();
    const decoder = new TextDecoder();
    const lineBytes = Array.from({ length: 200_000 }, (_, i) => {
      const b = encoder.encode(`línea ${String(i).padStart(6, "0")} (ñ)${i % 1000 === 0 ? "é" : ""}\n`);
      if (i % 1000 !== 0) return b;
      const latin1 = new Uint8Array(b.length - 1);
      latin1.set(b.subarray(0, b.length - 3));
      latin1[b.length - 3] = 0xe9;
      latin1[b.length - 2] = 0x0a;
      return latin1;
    });
    const chunks: LogChunk[] = [];
    let offset = 0;
    let group: Uint8Array[] = [];
    let size = 0;
    const flush = (last: boolean) => {
      const bytes = new Uint8Array(size);
      let k = 0;
      for (const b of group) {
        bytes.set(b, k);
        k += b.length;
      }
      chunks.push({ stream: "stdout", offset, end: offset + size, text: decoder.decode(bytes), truncated: last });
      offset += size;
      group = [];
      size = 0;
    };
    lineBytes.forEach((b, i) => {
      group.push(b);
      size += b.length;
      if (size >= 60_000 || i === lineBytes.length - 1) flush(i === lineBytes.length - 1);
    });
    const total = offset;
    const textBytes = chunks.reduce((n, c) => n + encoder.encode(c.text).length, 0);
    expect(textBytes).toBeGreaterThan(total); // the text is longer than its source
    bridge.handlers.build_logs = ({ input, onChunk }) => {
      calls.push(input.cursor);
      const from = input.cursor?.stdout ?? 0;
      queueMicrotask(() => {
        if (from >= total) {
          postToChannel(onChunk, { stream: "stderr", offset: 0, end: 14, text: "Latexmk: done\n", truncated: false });
          return;
        }
        for (const c of chunks) if (c.offset >= from) postToChannel(onChunk, c);
      });
      return null;
    };
    act(() => useWorkspaceUi.setState({ bottomTab: "log" }));
    await act(async () => {
      await followBuildLog(id, "00000000-0000-4000-9000-000000000077");
    });
    await waitFor(() => expect(useBuildLog.getState().cursor.stdout).toBe(total));
    await screen.findByText(/reached its 20 MiB limit/);
    // Only the rows in view (plus a margin) are in the DOM; following the tail shows the end.
    expect(rowsInDom().length).toBeLessThan(100);
    expect(screen.getByText("línea 199999 (ñ)")).toBeInTheDocument();
    // Scrolling up renders that part and stops following the tail.
    fireEvent.scroll(logView(), { target: { scrollTop: 100_000 * LOG_ROW } });
    expect(screen.getByText("línea 100000 (ñ)�")).toBeInTheDocument();
    expect(rowsInDom().length).toBeLessThan(100);
    expect(screen.getByRole("switch", { name: "Follow output" })).not.toBeChecked();
    fireEvent.click(screen.getByRole("switch", { name: "Follow output" }));

    // Reconnect: the stream resumes from the source bytes already received, nothing is repeated.
    await act(async () => {
      await followBuildLog(id, "00000000-0000-4000-9000-000000000077");
    });
    expect(calls).toEqual([
      { stdout: 0, stderr: 0 },
      { stdout: total, stderr: 0 },
    ]);
    await screen.findByText("Latexmk: done");
    expect(useBuildLog.getState().cursor).toEqual({ stdout: total, stderr: 14 });
  });

  it("a Build that never ran latexmk has no output", async () => {
    const { bridge, id } = await renderWorkspace();
    act(() => useWorkspaceUi.setState({ bottomTab: "log" }));
    bridge.handlers.build_logs = () => {
      throw { code: "NOT_FOUND", messageKey: "error.notFound", retryable: false };
    };
    await act(async () => {
      await followBuildLog(id, "00000000-0000-4000-9000-000000000078");
    });
    expect(await screen.findByText(/stopped before latexmk ran/)).toBeInTheDocument();
  });
});
