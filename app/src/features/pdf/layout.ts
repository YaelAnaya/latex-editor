// Pure geometry of the PDF viewer (M5-01): where each page sits in the
// continuous vertical scroll, which pages are in view, which hold a canvas
// (the render window), how a page whose real size arrives late is corrected
// without moving what is on screen, and how big a canvas may be. Every value
// here is a CSS pixel; the device pixel ratio only sizes canvases
// (`canvasSize`), never layout (M0-04 finding 7).

export interface Size {
  width: number;
  height: number;
}

/** Space around the pages and between two pages, in CSS pixels. */
export const PAGE_PADDING = 16;
export const PAGE_GAP = 12;
/** Pages kept rendered on each side of the page in view (TRD §6). */
export const WINDOW_MARGIN = 2;
/** Scale bounds (TRD §6: zoom 25–400 %); M5-02 adds the controls. */
export const MIN_SCALE = 0.25;
export const MAX_SCALE = 4;
/**
 * Largest canvas, in device pixels (width × height). Past it the canvas gets
 * fewer device pixels per CSS pixel: a high zoom on a Retina display loses
 * sharpness instead of failing (WebKit gives up on very large or too many
 * large canvases and paints them blank). 2^24 is PDF.js's own cap on iOS
 * WebKit; an A4 page at 400 % and DPR 2 (~57 MP) is reduced to it.
 */
export const MAX_CANVAS_PIXELS = 2 ** 24;

export interface PageLayout {
  /** Top edge of each page. */
  tops: number[];
  /** Height of the scrolled content. */
  height: number;
  /** Width of the scrolled content (the widest page plus padding). */
  width: number;
}

/** Stacks pages of `sizes` (already scaled) top to bottom. */
export function layoutPages(sizes: readonly Size[], padding = PAGE_PADDING, gap = PAGE_GAP): PageLayout {
  const tops: number[] = [];
  let y = padding;
  let widest = 0;
  sizes.forEach((s, i) => {
    tops.push(y);
    y += s.height + (i < sizes.length - 1 ? gap : 0);
    widest = Math.max(widest, s.width);
  });
  return { tops, height: y + padding, width: widest + 2 * padding };
}

export interface Visible {
  /** First and last page (0-based) that intersect the view. */
  first: number;
  last: number;
  /** The page under the centre of the view (or the nearest one). */
  current: number;
}

/** Index of the first page whose bottom edge is below `y`. */
function firstBelow(tops: readonly number[], heights: readonly number[], y: number): number {
  let lo = 0;
  let hi = tops.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if ((tops[mid] ?? 0) + (heights[mid] ?? 0) <= y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/**
 * The pages intersecting `scrollTop .. scrollTop + viewHeight`. A view with
 * no height (not laid out yet) sees the first page.
 */
export function visiblePages(
  tops: readonly number[],
  heights: readonly number[],
  scrollTop: number,
  viewHeight: number,
): Visible | null {
  const n = tops.length;
  if (n === 0) return null;
  if (viewHeight <= 0) return { first: 0, last: 0, current: 0 };
  const bottom = scrollTop + viewHeight;
  const first = Math.min(n - 1, firstBelow(tops, heights, scrollTop));
  let last = first;
  while (last + 1 < n && (tops[last + 1] ?? Infinity) < bottom) last += 1;
  const centre = scrollTop + viewHeight / 2;
  // The page whose box (or the gap after it) holds the centre.
  let current = Math.min(n - 1, firstBelow(tops, heights, centre));
  if ((tops[current] ?? 0) > centre && current > first) current -= 1;
  return { first, last, current: Math.max(first, Math.min(last, current)) };
}

/**
 * The pages that hold a canvas: the page in view ±`margin`, widened to every
 * page in view (several only when pages are small next to the view). With
 * up to three pages in view that is at most 2·margin + 1 canvases.
 */
export function renderWindow(v: Visible, count: number, margin = WINDOW_MARGIN): { first: number; last: number } {
  return {
    first: Math.max(0, Math.min(v.first, v.current - margin)),
    last: Math.min(count - 1, Math.max(v.last, v.current + margin)),
  };
}

/**
 * Scroll anchoring: the page at the top of the view keeps its position on
 * screen when pages are resized (a page's real size replacing the first
 * page's placeholder size, a different scale). `keepFraction` keeps the same
 * fraction of the anchor page at the top (scale changes); otherwise the
 * same number of pixels (the anchor page's own size changed only if it was
 * the one corrected, and its top edge stays put).
 */
export function anchoredScrollTop(
  before: { tops: readonly number[]; heights: readonly number[] },
  after: { tops: readonly number[]; heights: readonly number[] },
  scrollTop: number,
  keepFraction = false,
): number {
  const n = before.tops.length;
  if (n === 0 || scrollTop <= 0) return scrollTop;
  const anchor = Math.min(n - 1, firstBelow(before.tops, before.heights, scrollTop));
  const oldTop = before.tops[anchor] ?? 0;
  const newTop = after.tops[anchor] ?? 0;
  const into = scrollTop - oldTop;
  if (!keepFraction) return Math.max(0, newTop + into);
  const oldH = before.heights[anchor] ?? 1;
  const newH = after.heights[anchor] ?? 1;
  return Math.max(0, newTop + (oldH > 0 ? (into / oldH) * newH : into));
}

export interface CanvasSize {
  /** Device pixels of the canvas. */
  width: number;
  height: number;
  /** Device pixels per CSS pixel on each axis (the render transform). */
  scaleX: number;
  scaleY: number;
}

/**
 * The canvas for a page of `cssWidth × cssHeight` CSS pixels: `dpr` device
 * pixels per CSS pixel, reduced so the canvas stays within `maxPixels`.
 */
export function canvasSize(
  cssWidth: number,
  cssHeight: number,
  dpr: number,
  maxPixels = MAX_CANVAS_PIXELS,
): CanvasSize {
  const area = Math.max(1, cssWidth * cssHeight);
  let ratio = dpr > 0 ? dpr : 1;
  if (area * ratio * ratio > maxPixels) ratio = Math.sqrt(maxPixels / area);
  const width = Math.max(1, Math.floor(cssWidth * ratio));
  const height = Math.max(1, Math.floor(cssHeight * ratio));
  return {
    width,
    height,
    scaleX: cssWidth > 0 ? width / cssWidth : 1,
    scaleY: cssHeight > 0 ? height / cssHeight : 1,
  };
}

/** The scale that fits a page `pageWidth` points wide into `viewWidth` CSS pixels. */
export function fitWidthScale(viewWidth: number, pageWidth: number, padding = PAGE_PADDING): number {
  if (!(viewWidth > 0) || !(pageWidth > 0)) return 1;
  const s = (viewWidth - 2 * padding) / pageWidth;
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, s));
}

/**
 * Where the view is, as stored per Main Document (TRD §6 "normalized
 * offset", M5-02): the one-based page at the top of the view and the
 * fraction of its height scrolled past (0..1). Independent of the zoom.
 */
export interface ViewPosition {
  page: number;
  offset: number;
}

/** The position of `scrollTop`: the page whose box (or the gap after it) is at the top of the view. */
export function positionAt(tops: readonly number[], heights: readonly number[], scrollTop: number): ViewPosition {
  const n = tops.length;
  if (n === 0) return { page: 1, offset: 0 };
  let i = Math.min(n - 1, firstBelow(tops, heights, scrollTop));
  // `scrollTop` is whole pixels in WebKit: a page top a fraction below it is the page at the top.
  if (i + 1 < n && (tops[i + 1] ?? Infinity) - scrollTop < 1) i += 1;
  const h = heights[i] ?? 0;
  const into = scrollTop - (tops[i] ?? 0);
  return { page: i + 1, offset: h > 0 ? Math.min(1, Math.max(0, into / h)) : 0 };
}

/** The `scrollTop` that shows `p` (page clamped to the document, offset to 0..1). */
export function scrollTopFor(tops: readonly number[], heights: readonly number[], p: ViewPosition): number {
  const n = tops.length;
  if (n === 0) return 0;
  const { page, offset } = clampPosition(p, n);
  return Math.max(0, (tops[page - 1] ?? 0) + offset * (heights[page - 1] ?? 0));
}

/**
 * `p` for a document of `count` pages: a page past the end (a new PDF with
 * fewer pages) becomes the last page, from its top.
 */
export function clampPosition(p: ViewPosition, count: number): ViewPosition {
  if (count < 1) return { page: 1, offset: 0 };
  const page = Number.isFinite(p.page) ? Math.trunc(p.page) : 1;
  if (page > count) return { page: count, offset: 0 };
  if (page < 1) return { page: 1, offset: 0 };
  const offset = Number.isFinite(p.offset) ? Math.min(1, Math.max(0, p.offset)) : 0;
  return { page, offset };
}
