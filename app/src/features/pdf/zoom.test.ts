import { describe, expect, it } from "vitest";
import { clampPosition, layoutPages, positionAt, scrollTopFor } from "./layout";
import {
  clampScale,
  fitPageScale,
  fitWidthScale,
  parsePageField,
  scaleFor,
  ZOOM_STEPS,
  zoomIn,
  zoomOut,
  zoomPercent,
} from "./zoom";

// M5-02: zoom steps and clamps, fit width / fit page from the pane and page
// sizes, the page field, and the normalized position kept across updates.

const LETTER = { width: 612, height: 792 };

describe("zoom (M5-02)", () => {
  it("steps through 25, 50, 75, 100, 125, 150, 200, 300, 400 % and stops at both ends", () => {
    expect(ZOOM_STEPS).toEqual([0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4]);
    const up: number[] = [];
    for (let s = 0.25; up.length < 10; ) {
      s = zoomIn(s);
      up.push(s);
    }
    expect(up).toEqual([0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4, 4, 4]);
    expect(zoomOut(0.5)).toBe(0.25);
    expect(zoomOut(0.25)).toBe(0.25);
    expect(zoomIn(4)).toBe(4);
    // From a fit scale between steps, to the next step in that direction.
    expect(zoomIn(0.83)).toBe(1);
    expect(zoomOut(0.83)).toBe(0.75);
    // A fit scale a hair off a step counts as that step.
    expect(zoomIn(1.0004)).toBe(1.25);
    expect(zoomOut(0.9996)).toBe(0.75);
  });

  it("clamps any scale to 25–400 %", () => {
    expect(clampScale(0.1)).toBe(0.25);
    expect(clampScale(9)).toBe(4);
    expect(clampScale(Number.NaN)).toBe(1);
    expect(clampScale(Number.POSITIVE_INFINITY)).toBe(1);
    expect(scaleFor(12, { width: 500, height: 500 }, LETTER)).toBe(4);
    expect(zoomPercent(1.5)).toBe("150%");
    expect(zoomPercent(0.25)).toBe("25%");
  });

  it("fit width and fit page come from the pane and the page size (16 px padding)", () => {
    // 644 px wide pane: 612 px of page → 100 %.
    expect(fitWidthScale(644, 612)).toBe(1);
    expect(scaleFor("fitWidth", { width: 644, height: 300 }, LETTER)).toBe(1);
    // Fit page: the height decides in a short wide pane, the width in a narrow tall one.
    expect(fitPageScale({ width: 2000, height: 824 }, LETTER)).toBe(1);
    expect(fitPageScale({ width: 338, height: 2000 }, LETTER)).toBeCloseTo(0.5, 5);
    expect(scaleFor("fitPage", { width: 2000, height: 428 }, LETTER)).toBeCloseTo(0.5, 5);
    // Clamped like any other zoom; a pane not laid out yet gives 100 %.
    expect(fitPageScale({ width: 50, height: 50 }, LETTER)).toBe(0.25);
    expect(fitWidthScale(0, 612)).toBe(1);
    expect(fitPageScale({ width: 0, height: 0 }, LETTER)).toBe(1);
  });

  it("the page field clamps to 1..N and ignores what isn't a page number", () => {
    expect(parsePageField("3", 12)).toBe(3);
    expect(parsePageField(" 12 ", 12)).toBe(12);
    expect(parsePageField("0", 12)).toBe(1);
    expect(parsePageField("13", 12)).toBe(12);
    expect(parsePageField("999999999999", 12)).toBe(12);
    expect(parsePageField("", 12)).toBeNull();
    expect(parsePageField("abc", 12)).toBeNull();
    expect(parsePageField("2.5", 12)).toBeNull();
    expect(parsePageField("-1", 12)).toBeNull();
    expect(parsePageField("1", 0)).toBeNull();
  });
});

describe("normalized position (M5-02, TRD §6)", () => {
  const pages = (n: number, scale = 1) =>
    layoutPages(Array.from({ length: n }, () => ({ width: 612 * scale, height: 792 * scale }))).tops;
  const heights = (n: number, scale = 1) => Array.from({ length: n }, () => 792 * scale);

  it("is the page at the top of the view and the fraction of it scrolled past", () => {
    const tops = pages(5);
    expect(positionAt(tops, heights(5), 0)).toEqual({ page: 1, offset: 0 });
    const at = (tops[2] ?? 0) + 0.4 * 792;
    const p = positionAt(tops, heights(5), at);
    expect(p.page).toBe(3);
    expect(p.offset).toBeCloseTo(0.4, 10);
    expect(scrollTopFor(tops, heights(5), p)).toBeCloseTo(at, 6);
  });

  it("a page top a fraction of a pixel below a whole scrollTop is the page at the top", () => {
    const tops = [16, 820.4];
    expect(positionAt(tops, [792, 792], 820)).toEqual({ page: 2, offset: 0 });
  });

  it("does not depend on the zoom: the same page and offset at 150 %", () => {
    const p = { page: 3, offset: 0.4 };
    const tops = pages(5, 1.5);
    const top = scrollTopFor(tops, heights(5, 1.5), p);
    const back = positionAt(tops, heights(5, 1.5), top);
    expect(back.page).toBe(3);
    expect(back.offset).toBeCloseTo(0.4, 10);
  });

  it("an update with the same page count keeps page and offset; fewer pages clamp to the last page from its top", () => {
    expect(clampPosition({ page: 3, offset: 0.4 }, 5)).toEqual({ page: 3, offset: 0.4 });
    expect(clampPosition({ page: 3, offset: 0.4 }, 2)).toEqual({ page: 2, offset: 0 });
    expect(clampPosition({ page: 2, offset: 0.4 }, 2)).toEqual({ page: 2, offset: 0.4 });
    expect(clampPosition({ page: 0, offset: 0.4 }, 2)).toEqual({ page: 1, offset: 0 });
    expect(clampPosition({ page: 1, offset: 7 }, 2)).toEqual({ page: 1, offset: 1 });
    expect(clampPosition({ page: Number.NaN, offset: Number.NaN }, 2)).toEqual({ page: 1, offset: 0 });
    // The scroll position of the clamped page.
    const tops = pages(2);
    expect(scrollTopFor(tops, heights(2), { page: 3, offset: 0.4 })).toBe(tops[1]);
  });
});
