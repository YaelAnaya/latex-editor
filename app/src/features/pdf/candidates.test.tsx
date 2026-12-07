import { act, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { requestBuild, useBuild } from "@/features/build/buildStore";
import { type Artifact, FS_CHANGED_EVENT, ipc } from "@/shared/ipc";
import { MOCK_CORRUPT_PDF_MARKER, mockPdf, truncateInXref } from "@/shared/ipc/mock-artifacts";
import { defaultHandlers, type Handlers, mockBuildTiming } from "@/shared/ipc/mock-bridge";
import { renderWorkspace } from "@/test-utils";
import { setPdfOpener, useArtifacts, validateCandidate } from "./artifactStore";
import { isDocumentError, MAX_PDF_BYTES, PdfTimeoutError } from "./pdfjs";
import { CHUNK, fakeDocument, fakeOpener, structuralOpener } from "./testing";

const saved = { ...mockBuildTiming };
beforeEach(() => Object.assign(mockBuildTiming, { preparing: 5, running: 10, validating: 5, canceling: 5 }));
afterEach(() => {
  Object.assign(mockBuildTiming, saved);
  delete (globalThis as { __LATEX_EDITOR_MOCK_PDF__?: Uint8Array }).__LATEX_EDITOR_MOCK_PDF__;
});

/** The mock's handlers, recording the ranges read and the acks sent. */
function recorded(overrides: Partial<Handlers> = {}) {
  const base = defaultHandlers();
  const ranges: [number, number][] = [];
  const acks: string[] = [];
  const handlers: Partial<Handlers> = {
    ...base,
    artifact_read_pdf: (args) => {
      ranges.push([args.input.begin, args.input.end]);
      return base.artifact_read_pdf(args);
    },
    artifact_ack: (args) => {
      acks.push(args.input.verdict);
      return base.artifact_ack(args);
    },
    ...overrides,
  };
  return { base, handlers, ranges, acks };
}

const lastGood = () => useArtifacts.getState().status?.lastGood ?? null;

describe("PDF.js candidate validation (M4-05, kept by the M5-01 viewer)", () => {
  it("opens each candidate through ranged binary IPC and acks it; no banner while the last Build succeeded", async () => {
    // A PDF larger than one PDF.js chunk, so it is read in several ranges.
    const big = mockPdf("big");
    const padded = new TextEncoder().encode(`${new TextDecoder().decode(big.slice(0, 9))}%${"x".repeat(3 * CHUNK)}\n`);
    const rest = big.slice(9);
    const pdf = new Uint8Array(padded.length + rest.length);
    pdf.set(padded);
    pdf.set(rest, padded.length);
    // The xref offsets are now off, which the structural stand-in doesn't check (PDF.js would repair them).
    (globalThis as { __LATEX_EDITOR_MOCK_PDF__?: Uint8Array }).__LATEX_EDITOR_MOCK_PDF__ = pdf;
    const r = recorded();
    await renderWorkspace({ handlers: r.handlers });
    expect(await screen.findByText("Build the Main Document to see the PDF.")).toBeInTheDocument();
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(lastGood()).not.toBeNull());
    expect(r.acks).toEqual(["valid"]);
    expect(r.ranges.length).toBeGreaterThan(1);
    expect(r.ranges.every(([b, e]) => e - b <= CHUNK)).toBe(true);
    expect(r.ranges.at(-1)?.[1]).toBe(pdf.length);
    expect(lastGood()).toMatchObject({ mainDocument: "main.tex", viewerValidated: true });
    expect(useBuild.getState().status?.last?.status).toBe("succeeded");
    // M5-02: the "Last successful build" line is gone; the pane says the PDF is ready, with no banner.
    expect(await screen.findByText("PDF ready, 1 page.")).toBeInTheDocument();
    expect(document.querySelector('[data-page="1"] canvas')).not.toBeNull();
    expect(screen.queryByText("Build the Main Document to see the PDF.")).toBeNull();
    expect(screen.queryByText(/Result of the last successful build/)).toBeNull();
  });

  it("a PDF that can't be opened is acked invalid: the Build fails and the Last Good Artifact stays", async () => {
    const r = recorded();
    const { id } = await renderWorkspace({ handlers: r.handlers });
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(lastGood()).not.toBeNull());
    const good = lastGood();
    // The next Build's PDF is corrupt.
    const text = await ipc.fsReadText(id, "main.tex");
    await ipc.fsSave({
      projectId: id,
      path: "main.tex",
      text: `${MOCK_CORRUPT_PDF_MARKER}\n${text.text}`,
      expectedDiskHash: text.diskHash,
      buffer: { generation: "g", version: 1 },
      eol: "LF",
      bom: false,
    });
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(r.acks).toEqual(["valid", "invalid"]));
    await waitFor(() =>
      expect(useBuild.getState().status?.last).toMatchObject({ status: "failed", errorCode: "ARTIFACT_INVALID" }),
    );
    expect(lastGood()?.id).toBe(good?.id);
    expect(await screen.findByText(/PDF is missing or couldn't be opened/)).toBeInTheDocument();
    // M5-02: the PDF shown is the Last Good Artifact, and the banner says so.
    expect(await screen.findByText(/^Result of the last successful build, /)).toBeInTheDocument();
  });

  const fake = (over: Partial<Artifact> = {}): Artifact => ({
    id: "x",
    buildId: "b",
    mainDocument: "main.tex",
    byteLength: 1000,
    hasSyncTex: true,
    viewerValidated: false,
    stale: false,
    builtAt: "2026-12-06T10:00:00Z",
    ...over,
  });

  it("a PDF over the viewer's limit is left un-acked with its own message, never read", async () => {
    const r = recorded();
    const { id } = await renderWorkspace({ handlers: r.handlers });
    let verdict: unknown = "unset";
    await act(async () => {
      verdict = await validateCandidate(id, fake({ byteLength: MAX_PDF_BYTES + 1 }));
    });
    expect(verdict).toBeNull();
    expect(r.ranges).toEqual([]);
    expect(r.acks).toEqual([]);
    expect(useArtifacts.getState().notice).toBe("tooLarge");
    expect(await screen.findByText(/larger than 100 MiB/)).toBeInTheDocument();
    expect(screen.queryByText(/missing or couldn't be opened/)).toBeNull();
  });

  it("a read that fails once is retried and the PDF is acked valid", async () => {
    let failures = 1;
    const r = recorded();
    const read = r.handlers.artifact_read_pdf;
    await renderWorkspace({
      handlers: {
        ...r.handlers,
        artifact_read_pdf: (args) => {
          if (failures-- > 0) throw { code: "IO_ERROR", messageKey: "error.io", retryable: true };
          return read?.(args) as ArrayBuffer;
        },
      },
    });
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(r.acks).toEqual(["valid"]));
    await waitFor(() => expect(lastGood()).not.toBeNull());
  });

  it("reads that keep failing leave the candidate un-acked: the Build is not failed", async () => {
    const r = recorded({
      artifact_read_pdf: () => {
        throw { code: "IO_ERROR", messageKey: "error.io", retryable: true };
      },
    });
    const { id } = await renderWorkspace({ handlers: r.handlers });
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(useArtifacts.getState().notice).toBe("unreadable"));
    expect(r.acks).toEqual([]);
    expect(useBuild.getState().status?.last?.status).toBe("succeeded");
    expect((await ipc.artifactStatus(id)).candidate).not.toBeNull();
    expect(await screen.findByText(/couldn't be read. Build again to retry/)).toBeInTheDocument();
  });

  it("a timeout is retried once, then no verdict is sent", async () => {
    let calls = 0;
    setPdfOpener(
      fakeOpener(async () => {
        calls += 1;
        throw new PdfTimeoutError("slow");
      }),
    );
    try {
      const r = recorded();
      await renderWorkspace({ handlers: r.handlers });
      await act(async () => void (await requestBuild("manual")));
      await waitFor(() => expect(useArtifacts.getState().notice).toBe("unreadable"));
      expect(calls).toBe(2);
      expect(r.acks).toEqual([]);
    } finally {
      setPdfOpener(structuralOpener);
    }
  });

  it("only PDF.js's own document errors count as invalid", () => {
    expect(isDocumentError(Object.assign(new Error("x"), { name: "InvalidPDFException" }))).toBe(true);
    expect(isDocumentError({ name: "UnknownErrorException", details: "FormatError: Bad xref" })).toBe(true);
    expect(isDocumentError({ name: "UnknownErrorException", details: "Error: worker gone" })).toBe(false);
    expect(isDocumentError(new PdfTimeoutError("slow"))).toBe(false);
    expect(isDocumentError({ code: "IO_ERROR", messageKey: "error.io" })).toBe(false);
    // An image the JS decoders can't read is the image's problem, not the document's.
    expect(isDocumentError({ name: "JpxError", message: "JPX error: bad codestream" })).toBe(false);
    expect(isDocumentError({ name: "Jbig2Error", message: "JBIG2 error: unknown segment" })).toBe(false);
    expect(isDocumentError({ name: "UnknownErrorException", details: "JpxError: JPX error" })).toBe(false);
  });

  it("the same candidate is validated once even when asked twice", async () => {
    const r = recorded();
    const { id } = await renderWorkspace({ handlers: r.handlers });
    let opened = 0;
    const slow = fakeOpener(async () => {
      opened += 1;
      await new Promise((done) => setTimeout(done, 30));
      return fakeDocument(1);
    });
    const a = fake({ id: "same" });
    let both: unknown[] = [];
    await act(async () => {
      both = await Promise.all([validateCandidate(id, a, slow), validateCandidate(id, a, slow)]);
    });
    expect(opened).toBe(1);
    expect(both).toEqual(["valid", "valid"]);
  });

  it("Stale is refreshed when the Project Folder changes on disk", async () => {
    let stale = false;
    const base = defaultHandlers();
    const { bridge, id } = await renderWorkspace({
      handlers: {
        ...base,
        artifact_status: async (args) => {
          const s = await base.artifact_status(args);
          return s.lastGood ? { ...s, lastGood: { ...s.lastGood, stale } } : s;
        },
      },
    });
    await act(async () => void (await requestBuild("manual")));
    await waitFor(() => expect(lastGood()?.stale).toBe(false));
    // An external edit (the watcher reports it); unsaved edits never reach the backend.
    stale = true;
    act(() =>
      bridge.emit(FS_CHANGED_EVENT, {
        projectId: id,
        workspaceGeneration: 1,
        sequence: 0,
        emittedAt: "",
        payload: { rescan: false, changes: [{ path: "capítulos/intro.tex", kind: "file", diskHash: "ab".repeat(32) }] },
      }),
    );
    await waitFor(() => expect(lastGood()?.stale).toBe(true));
  });

  it("the mock backend's PDFs: 1, 3 and 100 pages (about 20 MB) are well formed; one cut inside its xref is not", async () => {
    const open = async (pdf: Uint8Array) => {
      const load = structuralOpener({ length: pdf.length, read: async (b, e) => pdf.slice(b, e) });
      return (await load.promise).numPages;
    };
    expect(await open(mockPdf("one"))).toBe(1);
    expect(await open(mockPdf("three", { pages: 3 }))).toBe(3);
    const big = mockPdf("hundred", { pages: 100, bytes: 20_000_000 });
    expect(big.length).toBeGreaterThan(19_000_000);
    expect(big.length).toBeLessThan(21_000_000);
    expect(await open(big)).toBe(100);
    await expect(open(truncateInXref(mockPdf("cut", { pages: 3 })))).rejects.toMatchObject({
      name: "InvalidPDFException",
    });
  });
});
