// The PDF.js side of the M4-05 harness: opens a PDF through
// `PDFDataRangeTransport`, whose ranges come from the binary IPC command
// `artifact_read_pdf` (TRD §6). pdfjs-dist is pinned (VERSION_MATRIX) and its
// worker is bundled locally by Vite (no CDN). Loaded lazily: the editor never
// pays for PDF.js until a candidate arrives. M5-01 owns the real viewer.

/** Bytes of one PDF, read in ranges (`end` exclusive). */
export interface PdfSource {
  length: number;
  read(begin: number, end: number): Promise<Uint8Array>;
}

/** Opens a PDF far enough to trust it (document + first page); rejects if it can't. */
export type PdfOpener = (source: PdfSource) => Promise<{ pages: number }>;

/** TRD §6: initial limit for PDFs the viewer opens. */
export const MAX_PDF_BYTES = 100 * 1024 * 1024;
/** PDF.js's default range chunk. */
const CHUNK = 64 * 1024;
/** A PDF that hasn't opened by then is given up on (not judged invalid). */
const OPEN_TIMEOUT_MS = 30_000;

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

export const openWithPdfJs: PdfOpener = async (source) => {
  const [pdfjs, worker] = await Promise.all([import("pdfjs-dist"), import("pdfjs-dist/build/pdf.worker.min.mjs?url")]);
  pdfjs.GlobalWorkerOptions.workerSrc = worker.default;
  let fail: (e: unknown) => void = () => {};
  const failed = new Promise<never>((_, reject) => {
    fail = reject;
  });
  const range = new pdfjs.PDFDataRangeTransport(source.length, null);
  range.requestDataRange = (begin: number, end: number) => {
    source.read(begin, end).then((bytes) => range.onDataRange(begin, bytes), fail);
  };
  // Hardened like the M0-04 spike: no XFA, no system fonts, and no scripting
  // (pdf.sandbox is never loaded); the CSP has no 'unsafe-eval'. pdfjs-dist
  // 6.5 has no `isEvalSupported` option any more (its types reject it).
  const task = pdfjs.getDocument({
    range,
    rangeChunkSize: CHUNK,
    disableAutoFetch: true,
    disableStream: true,
    enableXfa: false,
    useSystemFonts: false,
    stopAtErrors: true,
  });
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new PdfTimeoutError("PDF.js did not open the PDF in time")), OPEN_TIMEOUT_MS);
  });
  try {
    const doc = await Promise.race([task.promise, failed, timeout]);
    await Promise.race([doc.getPage(1), failed, timeout]);
    return { pages: doc.numPages };
  } finally {
    clearTimeout(timer);
    // pdfjs-dist 6 releases a document through its loading task (TRD §6).
    await task.destroy().catch(() => {});
  }
};
