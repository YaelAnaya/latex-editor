import { afterEach, describe, expect, it } from "vitest";
import { layoutPages, type ViewPosition } from "./layout";
import { PdfView, type ViewState } from "./PdfView";
import type { PdfDocument, PdfRenderTask } from "./pdfjs";

// M5-02: the page surface keeps its position and zoom across a new PDF of
// the same Main Document (the page clamped when there are fewer pages),
// shows the new pages only once those at that position are painted, and
// starts where the viewer state says (a re-shown pane, a restart).

const W = 612;
const H = 792;

function doc(pages: number, manual = false) {
  const pending: { page: number; finish(): void }[] = [];
  const d: PdfDocument = {
    numPages: pages,
    getPage: async (n) => ({
      getViewport: ({ scale }) => ({ width: W * scale, height: H * scale }),
      render: (): PdfRenderTask => {
        if (!manual) return { promise: Promise.resolve(), cancel: () => {} };
        let finish = () => {};
        const promise = new Promise<void>((r) => {
          finish = r;
        });
        pending.push({ page: n, finish });
        return { promise, cancel: () => {} };
      },
      cleanup: () => true,
    }),
  };
  return { doc: d, pending };
}

function scroller() {
  const el = document.createElement("div");
  Object.defineProperty(el, "clientWidth", { value: W + 32 });
  Object.defineProperty(el, "clientHeight", { value: 800 });
  document.body.append(el);
  return el;
}

const flush = async () => {
  for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0));
};
const frame = () => new Promise((r) => requestAnimationFrame(r));

let views: PdfView[] = [];
afterEach(() => {
  for (const v of views) v.destroy();
  views = [];
  document.body.innerHTML = "";
});

const make = (
  el: HTMLElement,
  d: PdfDocument,
  opts: Partial<ConstructorParameters<typeof PdfView>[3]> = {},
): PdfView => {
  const v = new PdfView(el, d, { width: W, height: H }, { pageLabel: (n) => `Page ${n}`, ...opts });
  views.push(v);
  return v;
};

describe("PDF page surface: position and zoom (M5-02)", () => {
  it("starts at the stored page, offset and zoom", async () => {
    const el = scroller();
    const v = make(el, doc(5).doc, { zoom: 1.5, position: () => ({ page: 3, offset: 0.4 }) });
    await flush();
    const tops = layoutPages(Array.from({ length: 5 }, () => ({ width: W * 1.5, height: H * 1.5 }))).tops;
    expect(el.scrollTop).toBeCloseTo((tops[2] ?? 0) + 0.4 * H * 1.5, 6);
    expect(v.currentScale).toBe(1.5);
    expect(v.position().page).toBe(3);
    expect(v.position().offset).toBeCloseTo(0.4, 6);
    expect(el.querySelector('[data-page="3"]')?.getAttribute("data-state")).toBe("rendered");
  });

  it("a new PDF with as many pages keeps page, offset and zoom, and shows only once those pages are painted", async () => {
    const el = scroller();
    const old = make(el, doc(5).doc, { zoom: 1.5, position: () => ({ page: 3, offset: 0.4 }) });
    await flush();
    const before = el.scrollTop;
    old.freeze();
    const next = doc(5, true);
    let revealed = false;
    const v = make(el, next.doc, {
      hidden: true,
      zoom: old.zoom,
      position: () => old.position(),
      onReveal: () => {
        revealed = true;
        old.destroy();
      },
    });
    await flush();
    // It paints from page 3 outwards (not from page 1), while the old pages stay.
    expect(next.pending[0]?.page).toBe(3);
    // Page 3 alone isn't enough when page 4 is in view too.
    next.pending[0]?.finish();
    await flush();
    expect(revealed).toBe(false);
    for (const p of next.pending) p.finish();
    await flush();
    expect(revealed).toBe(true);
    expect(Math.abs(el.scrollTop - before)).toBeLessThanOrEqual(1);
    expect(v.position().page).toBe(3);
    expect(v.position().offset).toBeCloseTo(0.4, 6);
    expect(v.currentScale).toBe(1.5);
  });

  it("a new PDF with fewer pages shows the last page from its top", async () => {
    const el = scroller();
    const old = make(el, doc(5).doc, { position: () => ({ page: 3, offset: 0.4 }) });
    await flush();
    old.freeze();
    const v = make(el, doc(2).doc, {
      hidden: true,
      zoom: old.zoom,
      position: () => old.position(),
      onReveal: () => old.destroy(),
    });
    await flush();
    expect(v.position()).toEqual({ page: 2, offset: 0 });
    const tops = layoutPages([
      { width: W, height: H },
      { width: W, height: H },
    ]).tops;
    expect(el.scrollTop).toBe(tops[1]);
  });

  it("a pane hidden and shown again restores the position it reported", async () => {
    const el = scroller();
    let stored: (ViewPosition & { zoom: ViewState["zoom"] }) | null = null;
    const first = make(el, doc(8).doc, {
      onView: (s) => {
        stored = { ...s.position, zoom: s.zoom };
      },
    });
    await flush();
    const tops = layoutPages(Array.from({ length: 8 }, () => ({ width: W, height: H }))).tops;
    el.scrollTop = (tops[5] ?? 0) + 200;
    el.dispatchEvent(new Event("scroll"));
    await frame();
    await flush();
    first.setZoom("fitPage");
    await flush();
    const top = el.scrollTop;
    expect(stored).toMatchObject({ page: 6, zoom: "fitPage" });
    // Hidden: the view goes; shown again: a new view from what was reported.
    first.destroy();
    el.scrollTop = 0;
    const saved = stored as unknown as ViewPosition & { zoom: ViewState["zoom"] };
    const again = make(el, doc(8).doc, { zoom: saved.zoom, position: () => saved });
    await flush();
    expect(again.zoom).toBe("fitPage");
    expect(Math.abs(el.scrollTop - top)).toBeLessThanOrEqual(1);
  });

  it("a zoom keeps the same fraction of the page at the top in view", async () => {
    const el = scroller();
    const v = make(el, doc(6).doc, { zoom: 1, position: () => ({ page: 4, offset: 0.5 }) });
    await flush();
    v.setZoom(2);
    await flush();
    expect(v.currentScale).toBe(2);
    expect(v.position().page).toBe(4);
    expect(v.position().offset).toBeCloseTo(0.5, 6);
    expect(el.querySelector<HTMLElement>('[data-page="4"]')?.style.width).toBe(`${2 * W}px`);
    v.goTo({ page: 6, offset: 0 });
    await frame();
    expect(v.position()).toEqual({ page: 6, offset: 0 });
    expect(v.currentPage()).toBe(6);
  });
});
