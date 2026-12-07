// The one place where SyncTeX coordinates meet the page on screen (M5-04,
// TRD §6; promoted from the M0-04 spike's `geometry.ts`). Pure functions.
//
//   SyncTeX space: big points, origin at the top-left corner of the page's
//     MediaBox, y down, before any /Rotate (what `sync_forward` returns and
//     `sync_inverse` takes, owner decision D6).
//   PDF user space: points, origin at the bottom-left of the user space (the
//     MediaBox gives where the page lies in it), y up.
//   Page CSS: CSS pixels from the top-left corner of the page container, after
//     the zoom, the page's /Rotate plus any viewer rotation, and the CropBox
//     (PDF.js's viewport maps PDF user space to it: `PageViewport.transform`).
//
// PDF.js doesn't expose the MediaBox (`page.view` is the CropBox), so it comes
// from the backend (`artifact_page_boxes`). The device pixel ratio never enters
// here: it only sizes canvases (M0-04 finding 7). Nothing assumes
// `y = height - y`: the MediaBox's own top edge is used, whatever its origin.

import type { PageBoxes } from "@/shared/ipc";

/** An affine transform `[a, b, c, d, e, f]` as PDF.js writes it (`x' = a·x + c·y + e`, `y' = b·x + d·y + f`). */
export type Matrix = readonly [number, number, number, number, number, number];
export interface Point {
  x: number;
  y: number;
}
/** An axis-aligned rectangle in page CSS pixels. */
export interface CssRect {
  left: number;
  top: number;
  width: number;
  height: number;
}
/** A SyncTeX line box: left edge `x`, top edge `y` (SyncTeX space), `width`, `height`. */
export interface SyncRect {
  x: number;
  y: number;
  width: number;
  height: number;
}
/** What the transform needs of a page's boxes (`artifact_page_boxes`). */
export type PageGeometry = Pick<PageBoxes, "media" | "crop">;

/** Applies `m` to a point. */
export function apply(m: Matrix, p: Point): Point {
  return { x: m[0] * p.x + m[2] * p.y + m[4], y: m[1] * p.x + m[3] * p.y + m[5] };
}

/** The inverse of `m`; throws for a singular matrix (a viewport at scale 0). */
export function invert(m: Matrix): Matrix {
  const det = m[0] * m[3] - m[1] * m[2];
  if (!Number.isFinite(det) || Math.abs(det) < 1e-12) throw new Error("singular page transform");
  return [
    m[3] / det,
    -m[1] / det,
    -m[2] / det,
    m[0] / det,
    (m[2] * m[5] - m[3] * m[4]) / det,
    (m[1] * m[4] - m[0] * m[5]) / det,
  ];
}

/** SyncTeX space → PDF user space: x from the MediaBox's left edge, y down from its top edge. */
export function syncTexToPdf(page: PageGeometry, p: Point): Point {
  return { x: page.media[0] + p.x, y: page.media[3] - p.y };
}

/** PDF user space → SyncTeX space. */
export function pdfToSyncTex(page: PageGeometry, p: Point): Point {
  return { x: p.x - page.media[0], y: page.media[3] - p.y };
}

/**
 * SyncTeX space → page CSS pixels. `viewport` is PDF.js's
 * `page.getViewport({ scale, rotation }).transform` for the page as shown.
 */
export function syncTexToCss(viewport: Matrix, page: PageGeometry, p: Point): Point {
  return apply(viewport, syncTexToPdf(page, p));
}

/**
 * Page CSS pixels (relative to the page container's top-left corner, not a
 * canvas pixel) → SyncTeX space: what `sync_inverse` takes.
 */
export function cssToSyncTex(viewport: Matrix, page: PageGeometry, p: Point): Point {
  return pdfToSyncTex(page, apply(invert(viewport), p));
}

/**
 * A SyncTeX box as the axis-aligned rectangle of its four corners in page CSS
 * pixels (a rotated page turns a line box on its side).
 */
export function syncBoxToCss(viewport: Matrix, page: PageGeometry, box: SyncRect): CssRect {
  const corners = [
    { x: box.x, y: box.y },
    { x: box.x + box.width, y: box.y },
    { x: box.x, y: box.y + box.height },
    { x: box.x + box.width, y: box.y + box.height },
  ].map((c) => syncTexToCss(viewport, page, c));
  const xs = corners.map((c) => c.x);
  const ys = corners.map((c) => c.y);
  const left = Math.min(...xs);
  const top = Math.min(...ys);
  return { left, top, width: Math.max(...xs) - left, height: Math.max(...ys) - top };
}

/** The centre of a SyncTeX box (SyncTeX space). */
export function boxCentre(box: SyncRect): Point {
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

/**
 * Whether a box lies outside the page's visible area (the CropBox, PDF.js's
 * `page.view`): its centre is not inside it, so PDF.js paints nothing (or
 * only a sliver) there and the viewer says so instead of scrolling to it
 * (M0-04 finding 5). Pure PDF user space: no zoom or rotation involved.
 */
export function outsideCrop(page: PageGeometry, box: SyncRect): boolean {
  const c = syncTexToPdf(page, boxCentre(box));
  const [x0, y0, x1, y1] = page.crop;
  const eps = 1e-6;
  return (
    c.x < Math.min(x0, x1) - eps ||
    c.x > Math.max(x0, x1) + eps ||
    c.y < Math.min(y0, y1) - eps ||
    c.y > Math.max(y0, y1) + eps
  );
}

/**
 * SyncTeX counts in big points of the default user space; a page whose
 * `/UserUnit` is not 1 would need a unit correction no fixture covers, so
 * sync is disabled for that Artifact (TRD §6). PDF.js's `page.userUnit`.
 */
export function unitSupported(userUnit: number | undefined): boolean {
  return userUnit === undefined || userUnit === 1;
}

/** The point inside a rectangle given in viewport (client) pixels, relative to the page container's own rectangle. */
export function pageRelative(page: { left: number; top: number }, client: Point): Point {
  return { x: client.x - page.left, y: client.y - page.top };
}
