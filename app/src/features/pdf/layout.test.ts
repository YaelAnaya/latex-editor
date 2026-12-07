import { describe, expect, it } from "vitest";
import {
  anchoredScrollTop,
  canvasSize,
  fitWidthScale,
  layoutPages,
  MAX_CANVAS_PIXELS,
  PAGE_GAP,
  PAGE_PADDING,
  renderWindow,
  type Size,
  visiblePages,
} from "./layout";

const letter = (scale = 1): Size => ({ width: 612 * scale, height: 792 * scale });
const pages = (n: number, size = letter()) => Array.from({ length: n }, () => size);
const geometry = (sizes: Size[]) => {
  const l = layoutPages(sizes);
  return { ...l, heights: sizes.map((s) => s.height) };
};
/** The render window at `scrollTop` in a view of `view` px. */
const windowAt = (sizes: Size[], scrollTop: number, view = 800) => {
  const g = geometry(sizes);
  const v = visiblePages(g.tops, g.heights, scrollTop, view);
  return v && { ...v, ...renderWindow(v, sizes.length) };
};

describe("page layout", () => {
  it("stacks pages with padding and gaps", () => {
    const g = layoutPages([letter(), { width: 400, height: 300 }, letter()]);
    expect(g.tops).toEqual([PAGE_PADDING, PAGE_PADDING + 792 + PAGE_GAP, PAGE_PADDING + 792 + 300 + 2 * PAGE_GAP]);
    expect(g.height).toBe(2 * PAGE_PADDING + 792 * 2 + 300 + 2 * PAGE_GAP);
    expect(g.width).toBe(612 + 2 * PAGE_PADDING);
  });
});

describe("visible range and render window (±2)", () => {
  it("1 page: only it", () => {
    expect(windowAt(pages(1), 0)).toEqual({ first: 0, last: 0, current: 0 });
  });

  it("3 pages: all three from the top, the middle and the bottom", () => {
    const sizes = pages(3);
    const bottom = geometry(sizes).height - 800;
    for (const y of [0, 700, bottom]) expect(windowAt(sizes, y)).toMatchObject({ first: 0, last: 2 });
  });

  it("100 pages at several offsets: the page in view ±2, never more than 5 with up to 3 in view", () => {
    const sizes = pages(100);
    const g = geometry(sizes);
    const top = (i: number) => g.tops[i] ?? 0;
    // At the top: pages 0–1 in view, window 0..2.
    expect(windowAt(sizes, 0)).toEqual({ first: 0, last: 2, current: 0 });
    // Page 59 at the top of an 800 px view (it fills most of it).
    expect(windowAt(sizes, top(59))).toEqual({ first: 57, last: 61, current: 59 });
    // Between two pages: the centre falls in page 60.
    expect(windowAt(sizes, top(59) + 500)).toEqual({ first: 58, last: 62, current: 60 });
    // At the very end.
    expect(windowAt(sizes, g.height - 800)).toEqual({ first: 97, last: 99, current: 99 });
    // Everywhere: at most 5 pages, all pages in view included.
    for (let y = 0; y < g.height - 800; y += 137) {
      const w = windowAt(sizes, y);
      expect(w).not.toBeNull();
      if (!w) continue;
      expect(w.last - w.first + 1).toBeLessThanOrEqual(5);
      const v = visiblePages(g.tops, g.heights, y, 800);
      expect(w.first).toBeLessThanOrEqual(v?.first ?? -1);
      expect(w.last).toBeGreaterThanOrEqual(v?.last ?? 999);
    }
  });

  it("small pages: every page in view holds a canvas, even past ±2", () => {
    const sizes = pages(100, letter(0.25));
    const w = windowAt(sizes, 0, 1600);
    expect(w?.first).toBe(0);
    expect(w?.last).toBeGreaterThanOrEqual(7);
  });

  it("a view with no height (not laid out yet) sees page 1", () => {
    const g = geometry(pages(100));
    expect(visiblePages(g.tops, g.heights, 0, 0)).toEqual({ first: 0, last: 0, current: 0 });
    expect(visiblePages([], [], 0, 800)).toBeNull();
  });
});

describe("placeholder resize with scroll anchoring", () => {
  it("a page above the view grows: the page in view stays where it is on screen", () => {
    const before = geometry(pages(10));
    // Page 5 at the top of the view, 100 px into it.
    const scrollTop = (before.tops[5] ?? 0) + 100;
    // Page 2's real size (A4 landscape) replaces the placeholder.
    const sizes = pages(10);
    sizes[2] = { width: 842, height: 595 };
    const after = geometry(sizes);
    const next = anchoredScrollTop(before, after, scrollTop);
    expect(next - (after.tops[5] ?? 0)).toBe(100);
    expect(next).toBe(scrollTop - (792 - 595));
  });

  it("a page below the view changes nothing", () => {
    const before = geometry(pages(10));
    const scrollTop = (before.tops[1] ?? 0) + 40;
    const sizes = pages(10);
    sizes[8] = { width: 612, height: 1008 };
    expect(anchoredScrollTop(before, geometry(sizes), scrollTop)).toBe(scrollTop);
  });

  it("the page in view itself is corrected: its top edge stays put", () => {
    const before = geometry(pages(10));
    const scrollTop = (before.tops[3] ?? 0) + 10;
    const sizes = pages(10);
    sizes[3] = { width: 612, height: 1008 };
    expect(anchoredScrollTop(before, geometry(sizes), scrollTop)).toBe(scrollTop);
  });

  it("a new scale keeps the same fraction of the page in view", () => {
    const before = geometry(pages(10));
    const scrollTop = (before.tops[4] ?? 0) + 792 / 4;
    const after = geometry(pages(10, letter(2)));
    expect(anchoredScrollTop(before, after, scrollTop, true)).toBe((after.tops[4] ?? 0) + (2 * 792) / 4);
  });

  it("at the top nothing moves", () => {
    const g = geometry(pages(3));
    expect(anchoredScrollTop(g, geometry(pages(3, letter(2))), 0)).toBe(0);
  });
});

describe("canvas size", () => {
  it("DPR sizes the canvas only; the transform maps CSS pixels to device pixels", () => {
    expect(canvasSize(612, 792, 2)).toEqual({ width: 1224, height: 1584, scaleX: 2, scaleY: 2 });
    expect(canvasSize(612, 792, 1)).toEqual({ width: 612, height: 792, scaleX: 1, scaleY: 1 });
  });

  it("a page at 400 % on a Retina display is capped: less sharp, never over the pixel budget", () => {
    // A4 at 400 % (CSS px) and DPR 2 would be ~57 MP.
    const c = canvasSize(595 * 4, 842 * 4, 2);
    expect(c.width * c.height).toBeLessThanOrEqual(MAX_CANVAS_PIXELS);
    expect(c.scaleX).toBeGreaterThan(1);
    expect(c.scaleX).toBeLessThan(2);
    expect(Math.abs(c.scaleX - c.scaleY)).toBeLessThan(0.01);
  });

  it("fit width fills the view between the paddings, within 25–400 %", () => {
    expect(fitWidthScale(612 + 2 * PAGE_PADDING, 612)).toBe(1);
    expect(fitWidthScale(100, 612)).toBe(0.25);
    expect(fitWidthScale(10_000, 612)).toBe(4);
    expect(fitWidthScale(0, 612)).toBe(1);
  });
});
