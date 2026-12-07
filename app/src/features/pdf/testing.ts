// Vitest stand-ins for PDF.js (jsdom has no module worker and no canvas).
// `structuralOpener` reads the whole PDF through the ranged source in
// PDF.js-sized chunks and accepts it when it starts with a PDF header, ends
// with `%%EOF` and has a page. Real PDF.js runs in the Playwright tests
// (e2e/pdf.spec.ts).
import { CHUNK, type PdfDocument, type PdfLoad, type PdfOpener, type PdfPage, type PdfSource } from "./pdfjs";

export { CHUNK };

/** A load made by a fake opener: counts its `destroy` calls (PDF.js's `loadingTask.destroy()`). */
export interface FakeLoad extends PdfLoad {
  destroys: number;
  source: PdfSource;
}

/** Every load the fake openers made since the last `resetFakeLoads`. */
export const fakeLoads: FakeLoad[] = [];
export function resetFakeLoads(): void {
  fakeLoads.length = 0;
}

/** A document of `pages` Letter pages whose renders finish at once. */
export function fakeDocument(pages = 1): PdfDocument & { rendered: number[] } {
  const rendered: number[] = [];
  const page = (n: number): PdfPage => ({
    getViewport: ({ scale }) => ({ width: 612 * scale, height: 792 * scale }),
    render: () => {
      rendered.push(n);
      return { promise: Promise.resolve(), cancel: () => {} };
    },
    cleanup: () => true,
  });
  return { numPages: pages, getPage: async (n) => page(n), rendered };
}

/** Wraps `open` as a `PdfOpener` whose loads are recorded in `fakeLoads`. */
export function fakeOpener(open: (source: PdfSource) => Promise<PdfDocument>): PdfOpener {
  return (source) => {
    const promise = open(source);
    promise.catch(() => {});
    const load: FakeLoad = {
      promise,
      failed: new Promise<never>(() => {}),
      destroys: 0,
      source,
      destroy: async () => {
        load.destroys += 1;
      },
    };
    fakeLoads.push(load);
    return load;
  };
}

export const structuralOpener: PdfOpener = fakeOpener(async (source) => {
  const parts: Uint8Array[] = [];
  for (let at = 0; at < source.length; at += CHUNK) {
    parts.push(await source.read(at, Math.min(source.length, at + CHUNK)));
  }
  const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let o = 0;
  for (const p of parts) {
    all.set(p, o);
    o += p.length;
  }
  const text = new TextDecoder("latin1").decode(all);
  const pages = text.match(/\/Type \/Page\b(?!s)/g)?.length ?? 0;
  if (!text.startsWith("%PDF-") || !text.trimEnd().endsWith("%%EOF") || pages === 0) {
    // Named like PDF.js's own error for a broken document.
    throw Object.assign(new Error("not a PDF"), { name: "InvalidPDFException" });
  }
  return fakeDocument(pages);
});
