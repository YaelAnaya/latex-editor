import * as pdfjs from "pdfjs-dist";
import type { PDFDocumentProxy, PDFPageProxy, PageViewport } from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { convertFileSrc } from "@tauri-apps/api/core";
import { viewportFor } from "./geometry";
import { pdfBytes, pdfRange } from "./tauri";

// Local, version-identical worker bundled by Vite (no CDN).
pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

// Hardened defaults: no eval, no XFA, no scripting (pdf.sandbox is never loaded).
const BASE = { isEvalSupported: false, enableXfa: false, useSystemFonts: false } as const;

export type Transport = "ipc-whole" | "protocol-range" | "ipc-range";

/** Opens an Artifact by id through one of the three byte transports under test. */
export async function openPdf(id: string, size: number, transport: Transport, chunk = 256 * 1024): Promise<PDFDocumentProxy> {
  if (transport === "ipc-whole") {
    const data = new Uint8Array(await pdfBytes(id));
    return pdfjs.getDocument({ ...BASE, data }).promise;
  }
  if (transport === "protocol-range") {
    const url = convertFileSrc(id, "artifact");
    return pdfjs.getDocument({ ...BASE, url, rangeChunkSize: chunk, disableAutoFetch: true, disableStream: true }).promise;
  }
  // PDF.js asks for ranges; each is one binary IPC call.
  const range = new pdfjs.PDFDataRangeTransport(size, null);
  range.requestDataRange = (begin: number, end: number) => {
    pdfRange(id, begin, end).then((buf) => range.onDataRange(begin, new Uint8Array(buf)), (e) => console.error(e));
  };
  return pdfjs.getDocument({ ...BASE, range, rangeChunkSize: chunk, disableAutoFetch: true, disableStream: true }).promise;
}

export interface Rendered { el: HTMLDivElement; canvas: HTMLCanvasElement; text: HTMLDivElement; vp: PageViewport; dpr: number }

/** Renders canvas (at `dpr`) + text layer for one page into a new element appended to `host`. */
export async function renderPage(page: PDFPageProxy, host: HTMLElement, zoom: number, rotation: number, dpr: number, withText = true): Promise<Rendered> {
  const vp = viewportFor(page, zoom, rotation);
  const el = document.createElement("div");
  el.className = "page";
  el.style.width = `${vp.width}px`;
  el.style.height = `${vp.height}px`;
  el.dataset.page = String(page.pageNumber);
  el.style.setProperty("--scale-factor", String(vp.scale));
  el.style.setProperty("--total-scale-factor", String(vp.scale));
  el.style.setProperty("--user-unit", "1");
  el.style.setProperty("--scale-round-x", "1px");
  el.style.setProperty("--scale-round-y", "1px");
  const canvas = document.createElement("canvas");
  canvas.width = Math.floor(vp.width * dpr);
  canvas.height = Math.floor(vp.height * dpr);
  canvas.style.width = `${vp.width}px`;
  canvas.style.height = `${vp.height}px`;
  const text = document.createElement("div");
  text.className = "textLayer";
  el.append(canvas, text);
  host.append(el);
  await page.render({ canvas, viewport: vp, transform: dpr === 1 ? undefined : [dpr, 0, 0, dpr, 0, 0] }).promise;
  if (withText) {
    await new pdfjs.TextLayer({ textContentSource: page.streamTextContent(), container: text, viewport: vp }).render();
  }
  return { el, canvas, text, vp, dpr };
}

/** Page-relative CSS rect of the first text-layer span containing `needle`. */
export function spanRect(r: Rendered, needle: string): DOMRect | null {
  const span = [...r.text.querySelectorAll("span")].find((s) => s.textContent?.includes(needle));
  if (!span) return null;
  // Narrow to the needle itself when the span holds more text.
  const node = span.firstChild;
  const idx = span.textContent!.indexOf(needle);
  const box = r.el.getBoundingClientRect();
  let rect = span.getBoundingClientRect();
  if (node && node.nodeType === Node.TEXT_NODE) {
    const range = document.createRange();
    range.setStart(node, idx);
    range.setEnd(node, idx + needle.length);
    rect = range.getBoundingClientRect();
  }
  return new DOMRect(rect.left - box.left, rect.top - box.top, rect.width, rect.height);
}
