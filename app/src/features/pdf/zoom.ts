// Zoom and page navigation of the PDF viewer (M5-02), pure: the fixed zoom
// steps (TRD §6: 25–400 %), the fit modes the pane recomputes when it is
// resized, and the page field's parsing. CSS pixels throughout.

import type { FitMode, ViewerZoom } from "@/shared/ipc";
import { fitWidthScale, MAX_SCALE, MIN_SCALE, PAGE_PADDING, type Size } from "./layout";

export type { FitMode };
export { fitWidthScale };
/** A fit mode or a fixed scale (1 = 100 %). */
export type Zoom = ViewerZoom;

/** The zoom steps of the toolbar and the keyboard (no pinch or wheel zoom). */
export const ZOOM_STEPS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4] as const;
/** First open of a Main Document (notes, "Defaults"): 100 % would scroll sideways in a 320 px pane. */
export const DEFAULT_ZOOM: Zoom = "fitWidth";
/** Two scales this close are the same step (a fit scale may land a hair off one). */
const EPSILON = 1e-3;

export const isFitMode = (z: unknown): z is FitMode => z === "fitWidth" || z === "fitPage";

export function clampScale(scale: number): number {
  if (!Number.isFinite(scale)) return 1;
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale));
}

/** The next step above `scale` (from a fit scale too); 400 % stays. */
export function zoomIn(scale: number): number {
  return ZOOM_STEPS.find((s) => s > scale + EPSILON) ?? MAX_SCALE;
}

/** The next step below `scale`; 25 % stays. */
export function zoomOut(scale: number): number {
  return [...ZOOM_STEPS].reverse().find((s) => s < scale - EPSILON) ?? MIN_SCALE;
}

/** The scale that fits a whole page (width and height) into the view. */
export function fitPageScale(view: Size, page: Size, padding = PAGE_PADDING): number {
  if (!(view.width > 0) || !(view.height > 0) || !(page.width > 0) || !(page.height > 0)) return 1;
  return clampScale(Math.min((view.width - 2 * padding) / page.width, (view.height - 2 * padding) / page.height));
}

/** The scale a zoom means for a view of `view` and a page of `page` (points). */
export function scaleFor(zoom: Zoom, view: Size, page: Size): number {
  if (zoom === "fitWidth") return fitWidthScale(view.width, page.width);
  if (zoom === "fitPage") return fitPageScale(view, page);
  return clampScale(zoom);
}

/** "150%". */
export function zoomPercent(scale: number): string {
  return `${Math.round(scale * 100)}%`;
}

/**
 * The page the page field asks for: a whole number clamped to 1..`count`;
 * null for anything else (empty, letters, `2.5`), which leaves the view as it is.
 */
export function parsePageField(text: string, count: number): number | null {
  const t = text.trim();
  if (!/^\d+$/.test(t) || count < 1) return null;
  const n = Number(t);
  return Math.min(count, Math.max(1, n));
}
