// The one place where SyncTeX coordinates meet PDF.js page coordinates (TRD §6).
//
//   SyncTeX: big points, origin at the MediaBox top-left, y grows downwards.
//   PDF user space: points, origin at the MediaBox bottom-left, y grows upwards.
//   Page CSS: CSS px relative to the rendered page element's top-left, after
//   zoom, the page's /Rotate plus the viewer rotation, and CropBox clipping.
//
// PDF.js's viewport maps PDF user space ↔ page CSS (it already handles the
// CropBox and rotation). PDF.js does not expose the MediaBox, so it comes from
// the backend. Device pixel ratio never enters: CSS coordinates are DPR-free.
import type { PageViewport, PDFPageProxy } from "pdfjs-dist";

export type Rect4 = [number, number, number, number];
export interface PageBoxes { media: Rect4; crop: Rect4; rotate: number }
export interface CssRect { left: number; top: number; width: number; height: number }

/** CSS px per PDF point at 100% zoom (PDF.js's PixelsPerInch.PDF_TO_CSS_UNITS). */
export const CSS_PER_PT = 96 / 72;

export function viewportFor(page: PDFPageProxy, zoom: number, viewRotation: number): PageViewport {
  // `rotation` is absolute in PDF.js: add the page's own /Rotate.
  return page.getViewport({ scale: zoom * CSS_PER_PT, rotation: (page.rotate + viewRotation) % 360 });
}

export function synctexToPdf(b: PageBoxes, x: number, y: number): [number, number] {
  return [b.media[0] + x, b.media[3] - y];
}

export function pdfToSynctex(b: PageBoxes, px: number, py: number): [number, number] {
  return [px - b.media[0], b.media[3] - py];
}

export function synctexToCss(b: PageBoxes, vp: PageViewport, x: number, y: number): [number, number] {
  const [px, py] = synctexToPdf(b, x, y);
  const [cx, cy] = vp.convertToViewportPoint(px, py);
  return [cx, cy];
}

/** Inverse search input: a page-relative CSS point (not a canvas pixel). */
export function cssToSynctex(b: PageBoxes, vp: PageViewport, cx: number, cy: number): [number, number] {
  const [px, py] = vp.convertToPdfPoint(cx, cy);
  return pdfToSynctex(b, px, py);
}

/** A SyncTeX box (left h, bottom v, width w, height) as an axis-aligned CSS rect. */
export function synctexBoxToCss(b: PageBoxes, vp: PageViewport, h: number, v: number, w: number, height: number): CssRect {
  const pts = [[h, v], [h + w, v], [h, v - height], [h + w, v - height]].map(([x, y]) => synctexToCss(b, vp, x!, y!));
  const xs = pts.map((p) => p[0]);
  const ys = pts.map((p) => p[1]);
  const left = Math.min(...xs), top = Math.min(...ys);
  return { left, top, width: Math.max(...xs) - left, height: Math.max(...ys) - top };
}
