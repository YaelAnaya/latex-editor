import { afterEach, describe, expect, it } from "vitest";
import { layoutPages } from "./layout";
import { PdfView, RESIZE_DEBOUNCE_MS } from "./PdfView";
import type { PdfDocument, PdfPage, PdfRenderTask } from "./pdfjs";

// The page surface with a fake document whose renders finish only when the
// test says so (jsdom has no canvas): which pages hold a canvas, which
// render tasks are canceled, and that a cancellation is never an error.

const W = 612;
const H = 792;

function controlledDocument(pages: number) {
  const tasks: { page: number; task: PdfRenderTask; finish(): void; canceled: boolean }[] = [];
  const page = (n: number): PdfPage => ({
    getViewport: ({ scale }) => ({ width: W * scale, height: H * scale }),
    render: () => {
      let resolve: () => void = () => {};
      let reject: (e: unknown) => void = () => {};
      const promise = new Promise<void>((ok, ko) => {
        resolve = ok;
        reject = ko;
      });
      const entry = {
        page: n,
        canceled: false,
        finish: () => resolve(),
        task: {
          promise,
          cancel: () => {
            entry.canceled = true;
            reject(Object.assign(new Error("Rendering cancelled"), { name: "RenderingCancelledException" }));
          },
        },
      };
      tasks.push(entry);
      return entry.task;
    },
    cleanup: () => true,
  });
  const doc: PdfDocument = { numPages: pages, getPage: async (n) => page(n) };
  return { doc, tasks };
}

/** A scroller of 644 × 800 CSS pixels: scale 1 (fit width), about one page in view. */
function scroller() {
  const el = document.createElement("div");
  Object.defineProperty(el, "clientWidth", { value: W + 32 });
  Object.defineProperty(el, "clientHeight", { value: 800 });
  document.body.append(el);
  return el;
}

const flush = async () => {
  for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0));
};
const scrollTo = async (el: HTMLElement, top: number) => {
  el.scrollTop = top;
  el.dispatchEvent(new Event("scroll"));
  await new Promise((r) => requestAnimationFrame(r));
  await flush();
};
const canvases = (el: HTMLElement) =>
  [...el.querySelectorAll<HTMLElement>("[data-page]")]
    .filter((p) => p.querySelector("canvas"))
    .map((p) => Number(p.dataset.page));

let views: PdfView[] = [];
afterEach(() => {
  for (const v of views) v.destroy();
  views = [];
  document.body.innerHTML = "";
});

describe("PDF page surface (M5-01)", () => {
  it("only the page in view ±2 holds a canvas; pages leaving the window are canceled and released", async () => {
    const el = scroller();
    const { doc, tasks } = controlledDocument(100);
    const errors: unknown[] = [];
    let firstPaint = 0;
    const view = new PdfView(
      el,
      doc,
      { width: W, height: H },
      {
        pageLabel: (n, count) => `Page ${n} of ${count}`,
        onError: (e) => errors.push(e),
        onFirstPaint: () => {
          firstPaint += 1;
        },
      },
    );
    views.push(view);
    await flush();
    expect(el.querySelectorAll("[data-page]")).toHaveLength(100);
    expect(canvases(el)).toEqual([1, 2, 3]);
    // Page 1 is painted first.
    expect(tasks.map((t) => t.page)).toEqual([1, 2, 3]);
    tasks[0]?.finish();
    await flush();
    expect(el.querySelector('[data-page="1"]')?.getAttribute("data-state")).toBe("rendered");
    expect(firstPaint).toBe(1);

    // To page 60: pages 2 and 3 were still rendering, their tasks are canceled; page 1's canvas is freed.
    const tops = layoutPages(Array.from({ length: 100 }, () => ({ width: W, height: H }))).tops;
    await scrollTo(el, tops[59] ?? 0);
    expect(tasks.filter((t) => t.canceled).map((t) => t.page)).toEqual([2, 3]);
    expect(canvases(el)).toEqual([58, 59, 60, 61, 62]);
    expect(el.querySelector('[data-page="1"]')?.getAttribute("data-state")).toBe("placeholder");
    expect(el.querySelector('[data-page="1"] canvas')).toBeNull();

    // Destroying the view cancels what is still rendering and frees every canvas.
    view.destroy();
    expect(tasks.filter((t) => t.page >= 58).every((t) => t.canceled)).toBe(true);
    expect(el.querySelectorAll("canvas")).toHaveLength(0);
    await flush();
    expect(errors).toEqual([]);
  });

  it("DPR only sizes the canvas: device pixels and a transform, the page box stays in CSS pixels", async () => {
    const el = scroller();
    const saved = window.devicePixelRatio;
    Object.defineProperty(window, "devicePixelRatio", { value: 2, configurable: true });
    try {
      const seen: { transform?: number[] }[] = [];
      const doc: PdfDocument = {
        numPages: 1,
        getPage: async () => ({
          getViewport: ({ scale }) => ({ width: W * scale, height: H * scale }),
          render: (p) => {
            seen.push(p);
            return { promise: Promise.resolve(), cancel: () => {} };
          },
          cleanup: () => true,
        }),
      };
      views.push(new PdfView(el, doc, { width: W, height: H }, { pageLabel: (n) => `Page ${n}` }));
      await flush();
      const box = el.querySelector<HTMLElement>('[data-page="1"]');
      const canvas = box?.querySelector("canvas");
      expect(box?.style.width).toBe(`${W}px`);
      expect(box?.style.height).toBe(`${H}px`);
      expect([canvas?.width, canvas?.height]).toEqual([2 * W, 2 * H]);
      expect(seen[0]?.transform).toEqual([2, 0, 0, 2, 0, 0]);
    } finally {
      Object.defineProperty(window, "devicePixelRatio", { value: saved, configurable: true });
    }
  });

  it("a page whose real size differs from the placeholder doesn't move the page in view", async () => {
    const el = scroller();
    // Letter pages, but page 8 is A4 landscape (shorter): it is measured only once it enters the window.
    const doc: PdfDocument = {
      numPages: 12,
      getPage: async (n) => ({
        getViewport: ({ scale }) =>
          n === 8 ? { width: 842 * scale, height: 595 * scale } : { width: W * scale, height: H * scale },
        render: () => ({ promise: Promise.resolve(), cancel: () => {} }),
        cleanup: () => true,
      }),
    };
    views.push(new PdfView(el, doc, { width: W, height: H }, { pageLabel: (n) => `Page ${n}` }));
    await flush();
    const tops = layoutPages(Array.from({ length: 12 }, () => ({ width: W, height: H }))).tops;
    const page10 = el.querySelector<HTMLElement>('[data-page="10"]');
    expect(Number.parseFloat(page10?.style.top ?? "0")).toBe(tops[9]);
    // Page 10 at the top of the view, 100 px into it; page 8 enters the window and is measured.
    await scrollTo(el, (tops[9] ?? 0) + 100);
    await flush();
    expect(el.querySelector('[data-page="8"]')?.getAttribute("data-state")).toBe("rendered");
    const top10 = Number.parseFloat(page10?.style.top ?? "0");
    expect(top10).toBe((tops[9] ?? 0) - (H - 595));
    // Page 10 is where it was on screen: the same 100 px below the top of the view.
    expect(el.scrollTop - top10).toBe(100);
  });

  /** A document whose page `n` is `size(n)` points and renders at once; `renders` lists painted pages. */
  const sized = (pages: number, size: (n: number) => { width: number; height: number }) => {
    const renders: number[] = [];
    const doc: PdfDocument = {
      numPages: pages,
      getPage: async (n) => ({
        getViewport: ({ scale }) => ({ width: size(n).width * scale, height: size(n).height * scale }),
        render: () => {
          renders.push(n);
          return { promise: Promise.resolve(), cancel: () => {} };
        },
        cleanup: () => true,
      }),
    };
    return { doc, renders };
  };

  it("pages that shrink below the top of the view bring new pages into view, which are painted without a scroll", async () => {
    const el = scroller();
    // Page 1 is Letter, the others are 100 pt tall strips.
    const { doc } = sized(20, (n) => (n === 1 ? { width: W, height: H } : { width: W, height: 100 }));
    views.push(new PdfView(el, doc, { width: W, height: H }, { pageLabel: (n) => `Page ${n}` }));
    await flush();
    await scrollTo(el, 500);
    // Pages 2–4 were measured: page 5 moved up into the view (800 px from 500).
    await new Promise((r) => requestAnimationFrame(r));
    await flush();
    const top5 = Number.parseFloat(el.querySelector<HTMLElement>('[data-page="5"]')?.style.top ?? "0");
    expect(top5).toBeLessThan(500 + 800);
    expect(el.querySelector('[data-page="5"]')?.getAttribute("data-state")).toBe("rendered");
    expect(el.querySelector('[data-page="5"] canvas')).not.toBeNull();
  });

  it("a replacement view stays hidden until its page 1 is painted; the old pages stay until then", async () => {
    const el = scroller();
    const old = sized(3, () => ({ width: W, height: H }));
    const before = new PdfView(el, old.doc, { width: W, height: H }, { pageLabel: (n) => `Old ${n}` });
    views.push(before);
    await flush();
    const oldCanvas = el.querySelector('[aria-label="Old 1"] canvas');
    expect(oldCanvas).not.toBeNull();
    before.freeze();
    const next = controlledDocument(3);
    let revealed = 0;
    const view = new PdfView(
      el,
      next.doc,
      { width: W, height: H },
      {
        pageLabel: (n) => `New ${n}`,
        hidden: true,
        onReveal: () => {
          revealed += 1;
          before.destroy();
        },
      },
    );
    views.push(view);
    await flush();
    // Page 1 of the new document is still rendering: the old page is what shows.
    expect(revealed).toBe(0);
    expect(el.querySelector('[aria-label="Old 1"] canvas')).toBe(oldCanvas);
    expect(el.querySelector('[aria-label="New 1"]')?.parentElement?.className).toContain("invisible");
    next.tasks.find((t) => t.page === 1)?.finish();
    await flush();
    expect(revealed).toBe(1);
    expect(el.querySelector('[aria-label="Old 1"]')).toBeNull();
    expect(el.querySelector('[aria-label="New 1"]')?.parentElement?.className).not.toContain("invisible");
  });

  it("a width change repaints once it settles, not on every step of a drag", async () => {
    let width = W + 32;
    const el = document.createElement("div");
    Object.defineProperty(el, "clientWidth", { get: () => width });
    Object.defineProperty(el, "clientHeight", { value: 800 });
    document.body.append(el);
    const observers: (() => void)[] = [];
    const saved = globalThis.ResizeObserver;
    globalThis.ResizeObserver = class {
      constructor(cb: () => void) {
        observers.push(cb);
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
    try {
      const { doc, renders } = sized(3, () => ({ width: W, height: H }));
      views.push(new PdfView(el, doc, { width: W, height: H }, { pageLabel: (n) => `Page ${n}` }));
      await flush();
      const painted = renders.length;
      for (let step = 1; step <= 10; step++) {
        width = W + 32 - 20 * step;
        for (const o of observers) o();
        await new Promise((r) => setTimeout(r, 10));
      }
      expect(renders.length).toBe(painted);
      await new Promise((r) => setTimeout(r, RESIZE_DEBOUNCE_MS + 50));
      await new Promise((r) => requestAnimationFrame(r));
      await flush();
      // One repaint of the window at the final width.
      expect(renders.length).toBe(painted + 3);
      const box = el.querySelector<HTMLElement>('[data-page="1"]');
      expect(Number.parseFloat(box?.style.width ?? "0")).toBeCloseTo(W - 200, 5);
    } finally {
      globalThis.ResizeObserver = saved;
    }
  });

  it("a new device pixel ratio (another display) repaints the canvases at it", async () => {
    const el = scroller();
    const saved = window.devicePixelRatio;
    try {
      Object.defineProperty(window, "devicePixelRatio", { value: 1, configurable: true });
      const { doc } = sized(1, () => ({ width: W, height: H }));
      views.push(new PdfView(el, doc, { width: W, height: H }, { pageLabel: (n) => `Page ${n}` }));
      await flush();
      expect(el.querySelector("canvas")?.width).toBe(W);
      Object.defineProperty(window, "devicePixelRatio", { value: 2, configurable: true });
      // The resolution media query fires `change`; a scroll re-reads it too.
      await scrollTo(el, 0);
      expect(el.querySelector("canvas")?.width).toBe(2 * W);
    } finally {
      Object.defineProperty(window, "devicePixelRatio", { value: saved, configurable: true });
    }
  });
});
