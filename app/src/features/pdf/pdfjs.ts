// The PDF.js side of the viewer (M5-01): opens a PDF through
// `PDFDataRangeTransport`, whose ranges come from the binary IPC command
// `artifact_read_pdf` (TRD §6) through a bounded, de-duplicating loader
// (`transport.ts`). pdfjs-dist is pinned (VERSION_MATRIX); its worker and the
// data it would otherwise fetch by URL (CMaps, standard fonts, the JS
// fallbacks of its wasm decoders) are bundled locally by Vite
// (`app/vite.pdfjs.ts`), so nothing is fetched remotely and the CSP stays as
// it is (`connect-src` has no `'self'`, `script-src 'self'` has no
// `'wasm-unsafe-eval'`, owner decision D9). Loaded lazily: the editor never
// pays for PDF.js until a PDF is opened.

import { createRangeLoader } from "./transport";

/** Bytes of one PDF, read in ranges (`end` exclusive). */
export interface PdfSource {
  length: number;
  read(begin: number, end: number): Promise<Uint8Array>;
}

/** What the viewer uses of PDF.js's `PageViewport`. */
export interface PdfViewport {
  width: number;
  height: number;
}

/** What the viewer uses of PDF.js's `RenderTask`. */
export interface PdfRenderTask {
  promise: Promise<unknown>;
  /** The promise then rejects with `RenderingCancelledException`. */
  cancel(): void;
}

/** What the viewer uses of PDF.js's `PDFPageProxy`. */
export interface PdfPage {
  getViewport(params: { scale: number }): PdfViewport;
  render(params: { canvas: HTMLCanvasElement; viewport: PdfViewport; transform?: number[] }): PdfRenderTask;
  /** Frees the page's parsed resources once nothing renders it. */
  cleanup(): unknown;
}

/** What the viewer uses of PDF.js's `PDFDocumentProxy`. */
export interface PdfDocument {
  numPages: number;
  getPage(pageNumber: number): Promise<PdfPage>;
}

/**
 * One opened PDF, owned by the document manager (`documents.ts`): it is
 * released only through `destroy`, which ends PDF.js's loading task (pdfjs-dist
 * 6 has no `PDFDocumentProxy.destroy()`) and its worker.
 */
export interface PdfLoad {
  /** The document; rejects as PDF.js does, or when a read fails first. */
  promise: Promise<PdfDocument>;
  /**
   * Rejects when a range read fails at any time (IPC error, released
   * Artifact): a page waiting for those bytes would otherwise wait forever.
   */
  failed: Promise<never>;
  destroy(): Promise<void>;
}

/** Starts opening a PDF; the caller owns the returned load and must destroy it. */
export type PdfOpener = (source: PdfSource) => PdfLoad;

/** TRD §6: initial limit for PDFs the viewer opens. */
export const MAX_PDF_BYTES = 100 * 1024 * 1024;
/** PDF.js's default range chunk. */
export const CHUNK = 64 * 1024;
/** `artifact_read_pdf` calls in flight at once per document. */
export const MAX_READS_IN_FLIGHT = 4;
/** Largest single `artifact_read_pdf` call (the backend's cap is 16 MiB). */
export const MAX_READ_BYTES = 4 * 1024 * 1024;

/** PDF.js did not open the PDF in time: says nothing about the PDF itself. */
export class PdfTimeoutError extends Error {
  override name = "PdfTimeoutError";
}

/**
 * The PDF itself is broken, as PDF.js reports it: not a PDF, a structure it
 * can't parse, encrypted. Anything else (an IPC read that failed, a timeout,
 * the worker) is transient and says nothing about the document. pdfjs-dist
 * 6.5 sends a `FormatError` from its worker as an `UnknownErrorException`
 * whose details start with "FormatError".
 */
export function isDocumentError(e: unknown): boolean {
  const name = (e as { name?: unknown } | null)?.name;
  if (
    name === "InvalidPDFException" ||
    name === "FormatError" ||
    name === "MissingPDFException" ||
    name === "PasswordException"
  ) {
    return true;
  }
  const details = String((e as { details?: unknown } | null)?.details ?? "");
  return name === "UnknownErrorException" && details.startsWith("FormatError");
}

/** e2e probe: counts the render tasks the viewer canceled (inert unless a test sets it to a number). */
export function countCancellation(): void {
  const g = globalThis as { __LATEX_EDITOR_PDF_CANCELS__?: number };
  if (typeof g.__LATEX_EDITOR_PDF_CANCELS__ === "number") g.__LATEX_EDITOR_PDF_CANCELS__ += 1;
}

/** A render task canceled on purpose (left the window, replaced, unmounted): never an error. */
export function isRenderingCancelled(e: unknown): boolean {
  return (e as { name?: unknown } | null)?.name === "RenderingCancelledException";
}

/**
 * e2e probe: every range PDF.js asked for, so a test can check that no read
 * went outside them (`__LATEX_EDITOR_MOCK_READS__` records the reads).
 */
const requestProbe = () =>
  (globalThis as { __LATEX_EDITOR_PDF_REQUESTS__?: [number, number][] }).__LATEX_EDITOR_PDF_REQUESTS__;

function fromBase64(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/**
 * PDF.js's `BinaryDataFactory`, asked on the main thread (`useWorkerFetch:
 * false`) for CMaps and standard fonts. A `fetch` of a same-origin URL is
 * blocked by the CSP (`connect-src` has no `'self'`), so the files are
 * bundled as lazily imported modules (allowed by `script-src 'self'`).
 */
class BundledDataFactory {
  async fetch({ kind, filename }: { kind: string; filename: string }): Promise<Uint8Array> {
    const { files } = await import("virtual:pdfjs-data");
    // The CMap name comes from the PDF: only an own entry of the bundled list is loaded.
    const list = kind === "cMapUrl" || kind === "standardFontDataUrl" ? files[kind] : {};
    const load = Object.hasOwn(list, filename) ? list[filename] : undefined;
    if (!load) throw new Error(`No bundled PDF.js data for ${kind} ${filename}`);
    return fromBase64((await load()).default);
  }
}

export const openWithPdfJs: PdfOpener = (source) => {
  let failRead: (e: unknown) => void = () => {};
  const failed = new Promise<never>((_, reject) => {
    failRead = reject;
  });
  failed.catch(() => {});
  let destroyed = false;
  let task: { promise: Promise<unknown>; destroy(): Promise<void> } | null = null;
  const loader = createRangeLoader({ read: source.read, maxInFlight: MAX_READS_IN_FLIGHT, maxRead: MAX_READ_BYTES });

  const opened = (async () => {
    const [pdfjs, worker, data] = await Promise.all([
      import("pdfjs-dist"),
      import("pdfjs-dist/build/pdf.worker.min.mjs?url"),
      import("virtual:pdfjs-data"),
    ]);
    if (destroyed) throw new Error("PDF released before it opened");
    pdfjs.GlobalWorkerOptions.workerSrc = worker.default;
    const range = new pdfjs.PDFDataRangeTransport(source.length, null);
    range.requestDataRange = (begin: number, end: number) => {
      requestProbe()?.push([begin, end]);
      loader.request(begin, end).then(
        (bytes) => {
          if (!destroyed) range.onDataRange(begin, bytes);
        },
        (e) => {
          if (!destroyed) failRead(e);
        },
      );
    };
    range.abort = () => loader.abort();
    // Hardened like the M0-04 spike and the M4-05 harness: no XFA, no system
    // fonts, no scripting (pdf.sandbox is never loaded; the viewer has no
    // annotation layer, so no links, attachments or actions run). PDF.js's
    // default error handling (no `stopAtErrors`): a page with a broken part
    // (an image, a figure from another tool) is painted as far as it goes,
    // as other viewers do, and never fails the Build. No wasm (D9): the CSP
    // has no 'wasm-unsafe-eval', so PDF.js uses its JS decoders (JPEG 2000,
    // JBIG2/CCITT, PostScript functions) from `wasmUrl` and draws ICC-based
    // colours with their alternate colour space.
    const t = pdfjs.getDocument({
      range,
      rangeChunkSize: CHUNK,
      disableAutoFetch: true,
      disableStream: true,
      enableXfa: false,
      useSystemFonts: false,
      useWasm: false,
      useWorkerFetch: false,
      BinaryDataFactory: BundledDataFactory,
      wasmUrl: new URL(data.wasmDir, document.baseURI).href,
      disableWorkerRendering: true,
    });
    task = t;
    return (await t.promise) as unknown as PdfDocument;
  })();
  opened.catch(() => {});

  return {
    promise: Promise.race([opened, failed]),
    failed,
    async destroy() {
      if (destroyed) return;
      destroyed = true;
      loader.abort();
      await task?.destroy().catch(() => {});
    },
  };
};
