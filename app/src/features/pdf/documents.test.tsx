import { act, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { requestBuild, useBuild } from "@/features/build/buildStore";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { ipc } from "@/shared/ipc";
import { MOCK_CORRUPT_PDF_MARKER } from "@/shared/ipc/mock-artifacts";
import { defaultHandlers, type Handlers, mockBuildTiming } from "@/shared/ipc/mock-bridge";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { renderWorkspace } from "@/test-utils";
import { refreshArtifacts, setPdfOpener, useArtifacts, validateCandidate } from "./artifactStore";
import { liveLoads, useDocuments } from "./documents";
import type { PdfOpener } from "./pdfjs";
import { fakeLoads, fakeOpener, resetFakeLoads, structuralOpener } from "./testing";

// M5-01: the document manager with a fake PdfOpener (jsdom has no PDF.js
// worker). Every load the opener makes is a PDF.js loading task; each must be
// destroyed exactly once, when its document is replaced, rejected, hidden,
// switched away from or closed.

const saved = { ...mockBuildTiming };
beforeEach(() => {
  Object.assign(mockBuildTiming, { preparing: 5, running: 10, validating: 5, canceling: 5 });
  resetFakeLoads();
  setPdfOpener(structuralOpener);
});
afterEach(() => {
  Object.assign(mockBuildTiming, saved);
  setPdfOpener(structuralOpener);
});

/** The mock's handlers, recording the acks sent (refused ones included). */
function recorded(overrides: Partial<Handlers> = {}) {
  const base = defaultHandlers();
  const acks: string[] = [];
  const handlers: Partial<Handlers> = {
    ...base,
    artifact_ack: (args) => {
      acks.push(args.input.verdict);
      return base.artifact_ack(args);
    },
    ...overrides,
  };
  return { base, handlers, acks };
}

const shownId = () => useDocuments.getState().shown?.id ?? null;
const lastGoodId = () => useArtifacts.getState().status?.lastGood?.id ?? null;

/** Builds the active Main Document and waits until its new Last Good Artifact is on screen. */
async function buildShown() {
  const before = lastGoodId();
  await act(async () => void (await requestBuild("manual")));
  await waitFor(() => expect(lastGoodId()).not.toBe(before));
  await waitFor(() => expect(shownId()).toBe(lastGoodId()));
  return shownId() ?? "";
}

async function saveMain(id: string, prefix: string) {
  const text = await ipc.fsReadText(id, "main.tex");
  await ipc.fsSave({
    projectId: id,
    path: "main.tex",
    text: `${prefix}\n${text.text}`,
    expectedDiskHash: text.diskHash,
    buffer: { generation: "g", version: 1 },
    eol: "LF",
    bom: false,
  });
}

const destroys = () => fakeLoads.map((l) => l.destroys);

describe("PDF document manager (M5-01)", () => {
  it("a candidate is opened once, acked valid, then replaces the displayed document, which is released", async () => {
    const r = recorded();
    await renderWorkspace({ handlers: r.handlers });
    const a = await buildShown();
    expect(r.acks).toEqual(["valid"]);
    // The validated load itself is what is shown: no second open.
    expect(fakeLoads).toHaveLength(1);
    expect(await screen.findByRole("document", { name: "PDF pages" })).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Page 1 of 1" })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByText("PDF ready, 1 page.")).toBeInTheDocument());

    const b = await buildShown();
    expect(b).not.toBe(a);
    expect(r.acks).toEqual(["valid", "valid"]);
    expect(fakeLoads).toHaveLength(2);
    // The replaced document's loading task was destroyed once; the new one lives.
    expect(destroys()).toEqual([1, 0]);
    expect(useDocuments.getState().shown?.load).toBe(fakeLoads[1]);
  });

  it("isDocumentError gives invalid; the previous document stays on screen and alive", async () => {
    const r = recorded();
    const { id } = await renderWorkspace({ handlers: r.handlers });
    const a = await buildShown();
    await saveMain(id, MOCK_CORRUPT_PDF_MARKER);
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(r.acks).toEqual(["valid", "invalid"]));
    await waitFor(() =>
      expect(useBuild.getState().status?.last).toMatchObject({ status: "failed", errorCode: "ARTIFACT_INVALID" }),
    );
    expect(shownId()).toBe(a);
    // The corrupt PDF's load was released; the shown one was not touched.
    expect(destroys()).toEqual([0, 1]);
  });

  it("a transient error is retried once, then the candidate is left un-acked with the notice", async () => {
    let failing = false;
    const r = recorded();
    const read = r.handlers.artifact_read_pdf;
    const { id } = await renderWorkspace({
      handlers: {
        ...r.handlers,
        artifact_read_pdf: (args) => {
          if (failing) throw { code: "IO_ERROR", messageKey: "error.io", retryable: true };
          return read?.(args) as ArrayBuffer;
        },
      },
    });
    const a = await buildShown();
    failing = true;
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(useArtifacts.getState().notice).toBe("unreadable"));
    expect(r.acks).toEqual(["valid"]);
    expect((await ipc.artifactStatus(id)).candidate).not.toBeNull();
    expect(shownId()).toBe(a);
    // Two attempts, each released; the shown document is untouched.
    expect(destroys()).toEqual([0, 1, 1]);
    expect(await screen.findByText(/couldn't be read. Build again to retry/)).toBeInTheDocument();
  });

  it("a candidate superseded while it opens is abandoned at once: its load is released and no ack is sent", async () => {
    const r = recorded();
    await renderWorkspace({ handlers: r.handlers });
    await buildShown();
    // The next candidate's open never finishes on its own.
    let first = true;
    const gated: PdfOpener = (source) => {
      if (!first) return structuralOpener(source);
      first = false;
      const load = structuralOpener(source);
      return { ...load, promise: new Promise<never>(() => {}) };
    };
    setPdfOpener(gated);
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(useArtifacts.getState().checking).not.toBeNull());
    const superseded = useArtifacts.getState().checking;
    expect(destroys()).toEqual([0, 0]);
    setPdfOpener(structuralOpener);
    // A newer Build of the same Main Document: the older open stops now, not after 2 × 30 s.
    const c = await buildShown();
    expect(c).not.toBe(superseded);
    expect(r.acks).toEqual(["valid", "valid"]);
    expect(destroys()).toEqual([1, 1, 0]);
    expect(lastGoodId()).toBe(c);
    expect(liveLoads()).toBe(1);
  });

  it("an ack the backend refuses releases that document and changes nothing", async () => {
    let refuse = false;
    const r = recorded();
    const ack = r.handlers.artifact_ack;
    await renderWorkspace({
      handlers: {
        ...r.handlers,
        artifact_ack: (args) => {
          if (refuse) {
            r.acks.push(`refused ${args.input.verdict}`);
            throw { code: "CONFLICT", messageKey: "artifact.notCandidate", retryable: false };
          }
          return ack?.(args) as ReturnType<Handlers["artifact_ack"]>;
        },
      },
    });
    const a = await buildShown();
    const shownLoad = useDocuments.getState().shown?.load;
    refuse = true;
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(r.acks).toEqual(["valid", "refused valid"]));
    await waitFor(() => expect(liveLoads()).toBe(1));
    expect(shownId()).toBe(a);
    expect(useDocuments.getState().shown?.load).toBe(shownLoad);
    expect(destroys()).toEqual([0, 1]);
  });

  it("exactly one ack per candidate even when the event and the snapshot both report it", async () => {
    const r = recorded();
    const { id } = await renderWorkspace({ handlers: r.handlers });
    let opened = 0;
    let unblock: () => void = () => {};
    const gate = new Promise<void>((done) => {
      unblock = done;
    });
    setPdfOpener((source) => {
      opened += 1;
      const load = structuralOpener(source);
      return { ...load, promise: gate.then(() => load.promise) };
    });
    await act(async () => void (await requestBuild("manual")));
    // The snapshot reports the same candidate the event announced, while it is being opened…
    await waitFor(() => expect(useArtifacts.getState().checking).not.toBeNull());
    const candidate = (await ipc.artifactStatus(id)).candidate;
    expect(candidate).not.toBeNull();
    let both: unknown[] = [];
    await act(async () => {
      const again = validateCandidate(id, candidate as NonNullable<typeof candidate>);
      unblock();
      both = [await again];
    });
    await waitFor(() => expect(shownId()).toBe(candidate?.id));
    expect(both).toEqual(["valid"]);
    // …and again once answered.
    await act(async () => void (await validateCandidate(id, candidate as NonNullable<typeof candidate>)));
    expect(r.acks).toEqual(["valid"]);
    expect(opened).toBe(1);
  });

  it("replacement, unmount, Main Document switch and Workspace close each destroy a loading task once", async () => {
    await renderWorkspace({ handlers: recorded().handlers });
    await buildShown();
    // Replacement.
    const b = await buildShown();
    expect(destroys()).toEqual([1, 0]);

    // Unmount (the pane is hidden): the shown document is released.
    act(() => useWorkspaceUi.setState({ pdfVisible: false }));
    await waitFor(() => expect(shownId()).toBeNull());
    expect(destroys()).toEqual([1, 1]);
    // A Build while hidden: validated, acked, promoted, then released (nothing shows it).
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(lastGoodId()).not.toBe(b));
    await waitFor(() => expect(liveLoads()).toBe(0));
    expect(destroys()).toEqual([1, 1, 1]);
    // Shown again: the Last Good Artifact is opened for display (no ack).
    act(() => useWorkspaceUi.setState({ pdfVisible: true }));
    await waitFor(() => expect(shownId()).toBe(lastGoodId()));
    expect(destroys()).toEqual([1, 1, 1, 0]);

    // Main Document switch: its own Artifacts (none yet): the document is released.
    await act(async () => useWorkspace.getState().setMainDocument("capítulos/intro.tex"));
    await waitFor(() => expect(useArtifacts.getState().status?.mainDocument).toBe("capítulos/intro.tex"));
    await waitFor(() => expect(shownId()).toBeNull());
    expect(destroys()).toEqual([1, 1, 1, 1]);
    const intro = await buildShown();
    // Back to main.tex: intro's document is released, main.tex's Last Good opened again.
    await act(async () => useWorkspace.getState().setMainDocument("main.tex"));
    await waitFor(() => expect(shownId()).not.toBe(intro));
    await waitFor(() => expect(shownId()).not.toBeNull());
    expect(destroys()).toEqual([1, 1, 1, 1, 1, 0]);

    // Workspace close: everything is released, nothing leaks.
    await act(async () => useWorkspace.getState().close());
    await waitFor(() => expect(liveLoads()).toBe(0));
    expect(destroys()).toEqual([1, 1, 1, 1, 1, 1]);
    expect(shownId()).toBeNull();
  });

  it("a close while a candidate is being opened releases that load too", async () => {
    await renderWorkspace({ handlers: recorded().handlers });
    let unblock: () => void = () => {};
    const gate = new Promise<void>((done) => {
      unblock = done;
    });
    setPdfOpener((source) => {
      const load = structuralOpener(source);
      return { ...load, promise: gate.then(() => load.promise) };
    });
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(useArtifacts.getState().checking).not.toBeNull());
    await act(async () => useWorkspace.getState().close());
    expect(destroys()).toEqual([1]);
    await act(async () => unblock());
    await waitFor(() => expect(liveLoads()).toBe(0));
    expect(destroys()).toEqual([1]);
  });

  it("a Last Good Artifact that can't be opened for display says so (no ack) and is not retried per snapshot", async () => {
    const r = recorded();
    await renderWorkspace({ handlers: r.handlers });
    await buildShown();
    act(() => useWorkspaceUi.setState({ pdfVisible: false }));
    await waitFor(() => expect(shownId()).toBeNull());
    let opens = 0;
    setPdfOpener(
      fakeOpener(async () => {
        opens += 1;
        throw Object.assign(new Error("broken"), { name: "InvalidPDFException" });
      }),
    );
    act(() => useWorkspaceUi.setState({ pdfVisible: true }));
    expect(await screen.findByText(/last successful build couldn't be opened/)).toBeInTheDocument();
    expect(opens).toBe(1);
    expect(r.acks).toEqual(["valid"]);
    // A later snapshot (Stale, a promotion of another Main Document…) doesn't reopen it.
    await act(async () => refreshArtifacts(useWorkspace.getState().current?.project.id ?? ""));
    expect(opens).toBe(1);
    expect(liveLoads()).toBe(0);
  });

  it("a read that fails after the document opened becomes the error state, never a hang", async () => {
    let fail: (e: unknown) => void = () => {};
    setPdfOpener((source) => {
      const load = structuralOpener(source);
      const failed = new Promise<never>((_, reject) => {
        fail = reject;
      });
      failed.catch(() => {});
      return {
        ...load,
        failed,
        // Page 1 opens; later pages wait for bytes that never come.
        promise: load.promise.then((doc) => ({
          numPages: 3,
          getPage: (n: number) => (n === 1 ? doc.getPage(1) : new Promise<never>(() => {})),
        })),
      };
    });
    await renderWorkspace({ handlers: recorded().handlers });
    await buildShown();
    await act(async () => fail({ code: "IO_ERROR", messageKey: "error.io", retryable: true }));
    expect(await screen.findByText("The PDF couldn't be read. Build again to retry.")).toBeInTheDocument();
    // What was painted stays.
    expect(shownId()).toBe(lastGoodId());
  });

  /** An opener whose documents open but whose first page fails to paint with `error`. */
  const paintFails = (error: unknown): PdfOpener =>
    fakeOpener(async () => ({
      numPages: 1,
      getPage: async () => ({
        getViewport: ({ scale }) => ({ width: 612 * scale, height: 792 * scale }),
        render: () => ({ promise: Promise.reject(error), cancel: () => {} }),
        cleanup: () => true,
      }),
    }));

  it("a format error while painting page 1 never fails the Build: left un-acked with the notice, not retried", async () => {
    const r = recorded();
    await renderWorkspace({ handlers: r.handlers });
    setPdfOpener(paintFails({ name: "UnknownErrorException", details: "FormatError: Bad image dictionary" }));
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(useArtifacts.getState().notice).toBe("unreadable"));
    expect(r.acks).toEqual([]);
    expect(useBuild.getState().status?.last?.status).not.toBe("failed");
    expect(lastGoodId()).toBeNull();
    // Painting fails the same way every time: one attempt.
    expect(destroys()).toEqual([1]);
    expect(liveLoads()).toBe(0);
  });

  it("a PDF without pages is a broken document: acked invalid", async () => {
    const r = recorded();
    await renderWorkspace({ handlers: r.handlers });
    setPdfOpener(fakeOpener(async () => ({ numPages: 0, getPage: () => new Promise<never>(() => {}) })));
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(r.acks).toEqual(["invalid"]));
    expect(liveLoads()).toBe(0);
  });

  it("the focus on the pages moves to the pane when they go away (Main Document switch)", async () => {
    await renderWorkspace({ handlers: recorded().handlers });
    await buildShown();
    const pages = await screen.findByRole("document", { name: "PDF pages" });
    act(() => pages.focus());
    expect(document.activeElement).toBe(pages);
    await act(async () => useWorkspace.getState().setMainDocument("capítulos/intro.tex"));
    await waitFor(() => expect(shownId()).toBeNull());
    expect(document.activeElement).toBe(screen.getByRole("region", { name: "PDF" }));
  });

  it("valid means painted: a first page that fails for a transient reason is retried, then left un-acked", async () => {
    const r = recorded();
    await renderWorkspace({ handlers: r.handlers });
    setPdfOpener(paintFails(new Error("Worker was destroyed")));
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(useArtifacts.getState().notice).toBe("unreadable"));
    expect(r.acks).toEqual([]);
    expect(destroys()).toEqual([1, 1]);
  });
});
