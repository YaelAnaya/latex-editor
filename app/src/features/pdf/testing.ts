// Vitest stand-in for PDF.js (jsdom has no module worker): reads the whole PDF
// through the ranged source in PDF.js-sized chunks and accepts it when it
// starts with a PDF header and ends with `%%EOF`. Real PDF.js runs in the
// Playwright tests (e2e/pdf.spec.ts).
import type { PdfOpener } from "./pdfjs";

export const CHUNK = 64 * 1024;

export const structuralOpener: PdfOpener = async (source) => {
  const parts: Uint8Array[] = [];
  for (let at = 0; at < source.length; at += CHUNK) {
    parts.push(await source.read(at, Math.min(source.length, at + CHUNK)));
  }
  const text = new TextDecoder("latin1").decode(
    parts.reduce((all, p) => {
      const next = new Uint8Array(all.length + p.length);
      next.set(all);
      next.set(p, all.length);
      return next;
    }, new Uint8Array()),
  );
  if (!text.startsWith("%PDF-") || !text.trimEnd().endsWith("%%EOF") || !text.includes("/Type /Page")) {
    // Named like PDF.js's own error for a broken document.
    throw Object.assign(new Error("not a PDF"), { name: "InvalidPDFException" });
  }
  return { pages: 1 };
};
