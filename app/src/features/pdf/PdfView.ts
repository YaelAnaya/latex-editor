// The page surface of the PDF viewer (M5-01): one container per page in a
// continuous vertical scroll, a canvas only for the pages in the render
// window (the page in view ±2, `layout.ts`), each painted by a cancellable
// PDF.js `RenderTask`. Imperative on purpose: scrolling never re-renders
// React. A page whose size isn't known yet uses the first page's size; when
// its own arrives the page at the top of the view stays where it is.

import {
  anchoredScrollTop,
  canvasSize,
  fitWidthScale,
  layoutPages,
  MAX_CANVAS_PIXELS,
  PAGE_PADDING,
  renderWindow,
  type Size,
  visiblePages,
} from "./layout";
import { countCancellation, isRenderingCancelled, type PdfDocument, type PdfPage, type PdfRenderTask } from "./pdfjs";

export interface PdfViewOptions {
  /** Accessible name of page `n` (1-based) of `count`. */
  pageLabel(n: number, count: number): string;
  /** Page 1 was painted for the first time. */
  onFirstPaint?(): void;
  /** Reading or rendering failed for a reason other than cancellation. */
  onError?(error: unknown): void;
  /**
   * Built while another view still shows the previous document: the pages
   * stay invisible (laid out from the top) until page 1 is painted, or fails,
   * then `onReveal` runs (the caller removes the old view) and they appear.
   */
  hidden?: boolean;
  onReveal?(): void;
  /** Rejects when the document's bytes can't be read any more (`PdfLoad.failed`). */
  failed?: Promise<never>;
  maxCanvasPixels?: number;
}

interface Slot {
  el: HTMLDivElement;
  /** Size at scale 1 (points), once the page itself was read. */
  size: Size | null;
  page: PdfPage | null;
  canvas: HTMLCanvasElement | null;
  task: PdfRenderTask | null;
  /** The scale and device pixel ratio `canvas` was painted at. */
  scale: number;
  dpr: number;
  /** Bumped whenever the slot is released: older async work is dropped. */
  token: number;
}

const never = new Promise<never>(() => {});
/** Dragging the pane divider repaints once it settles, not for every frame of the drag. */
export const RESIZE_DEBOUNCE_MS = 150;
const devicePixelRatio = () => window.devicePixelRatio || 1;

export class PdfView {
  private readonly inner: HTMLDivElement;
  private readonly slots: Slot[];
  private scale = 1;
  private dpr = devicePixelRatio();
  private tops: number[] = [];
  private heights: number[] = [];
  private frame = 0;
  private resizeTimer: ReturnType<typeof setTimeout> | undefined;
  private destroyed = false;
  /** A replaced view keeps what it painted until its successor shows, and does nothing else. */
  private frozen = false;
  private hidden: boolean;
  private firstPainted = false;
  private viewWidth = 0;
  private readonly resize: ResizeObserver | null;
  private dprQuery: MediaQueryList | null = null;
  private readonly failed: Promise<never>;

  constructor(
    private readonly scroller: HTMLElement,
    private readonly doc: PdfDocument,
    private readonly firstPage: Size,
    private readonly options: PdfViewOptions,
  ) {
    this.failed = options.failed ?? never;
    this.hidden = options.hidden === true;
    this.inner = document.createElement("div");
    this.inner.className = this.hidden ? "invisible absolute top-0 left-0" : "relative";
    this.slots = Array.from({ length: doc.numPages }, (_, i) => {
      const el = document.createElement("div");
      el.className = "absolute overflow-hidden bg-white shadow-sm ring-1 ring-black/10";
      el.dataset.page = String(i + 1);
      el.dataset.state = "placeholder";
      // A group, not an image: the text layer and links of M5-02 go inside.
      el.setAttribute("role", "group");
      el.setAttribute("aria-label", options.pageLabel(i + 1, doc.numPages));
      this.inner.append(el);
      return { el, size: null, page: null, canvas: null, task: null, scale: 0, dpr: 0, token: 0 };
    });
    scroller.append(this.inner);
    if (!this.hidden) scroller.scrollTop = 0;
    this.viewWidth = scroller.clientWidth;
    this.scale = fitWidthScale(this.viewWidth, firstPage.width);
    this.layout();
    scroller.addEventListener("scroll", this.schedule, { passive: true });
    this.resize =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(() => {
            if (!this.destroyed && !this.frozen) this.onResize();
          });
    this.resize?.observe(scroller);
    this.watchDpr();
    this.update();
  }

  /** Cancels every render, frees every canvas and removes the pages. */
  destroy(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    this.stopListening();
    this.slots.forEach((_, i) => {
      this.release(i);
    });
    this.inner.remove();
  }

  /**
   * Replaced by a new view whose pages aren't painted yet: stop rendering
   * (the document is being released) but keep the painted pages on screen.
   */
  freeze(): void {
    if (this.destroyed || this.frozen) return;
    this.frozen = true;
    this.stopListening();
    this.slots.forEach((s, i) => {
      if (s.el.dataset.state !== "rendered") this.release(i);
    });
  }

  private stopListening() {
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    clearTimeout(this.resizeTimer);
    this.scroller.removeEventListener("scroll", this.schedule);
    this.resize?.disconnect();
    this.dprQuery?.removeEventListener("change", this.onDprChange);
    this.dprQuery = null;
  }

  /** One update per frame, whatever asked for it (scroll, a page's size, the DPR). */
  private readonly schedule = () => {
    if (this.frame || this.destroyed || this.frozen) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.update();
    });
  };

  /** Canvases follow the display's pixel ratio (a window moved to another screen). */
  private watchDpr() {
    if (typeof matchMedia !== "function") return;
    this.dprQuery?.removeEventListener("change", this.onDprChange);
    this.dprQuery = matchMedia(`(resolution: ${devicePixelRatio()}dppx)`);
    this.dprQuery.addEventListener("change", this.onDprChange);
  }

  private readonly onDprChange = () => {
    if (this.destroyed || this.frozen) return;
    this.watchDpr();
    this.schedule();
  };

  private onResize() {
    const width = this.scroller.clientWidth;
    if (width === this.viewWidth) {
      this.schedule();
      return;
    }
    clearTimeout(this.resizeTimer);
    this.resizeTimer = setTimeout(() => this.applyWidth(), RESIZE_DEBOUNCE_MS);
  }

  private applyWidth() {
    if (this.destroyed || this.frozen) return;
    const width = this.scroller.clientWidth;
    this.viewWidth = width;
    const scale = fitWidthScale(width, this.firstPage.width);
    if (Math.abs(scale - this.scale) < 0.001) {
      this.layout();
      this.schedule();
      return;
    }
    // A new scale: every canvas is stale (repainted for the window below).
    const before = { tops: this.tops, heights: this.heights };
    const scrollTop = this.scrollTop();
    this.scale = scale;
    this.slots.forEach((_, i) => {
      this.release(i);
    });
    this.layout();
    if (!this.hidden) {
      this.scroller.scrollTop = anchoredScrollTop(before, { tops: this.tops, heights: this.heights }, scrollTop, true);
    }
    this.update();
  }

  /** Where the view is: a hidden view starts at the top, whatever the old one shows. */
  private scrollTop() {
    return this.hidden ? 0 : this.scroller.scrollTop;
  }

  /** Sizes and positions every page container (CSS pixels) for the current scale. */
  private layout() {
    const sizes = this.slots.map((s) => {
      const base = s.size ?? this.firstPage;
      return { width: base.width * this.scale, height: base.height * this.scale };
    });
    const { tops, height, width } = layoutPages(sizes);
    this.tops = tops;
    this.heights = sizes.map((s) => s.height);
    const contentWidth = Math.max(width, this.viewWidth);
    this.inner.style.height = `${height}px`;
    this.inner.style.width = `${contentWidth}px`;
    this.slots.forEach((slot, i) => {
      const s = sizes[i] ?? { width: 0, height: 0 };
      const st = slot.el.style;
      st.top = `${tops[i] ?? 0}px`;
      st.left = `${Math.max(PAGE_PADDING, (contentWidth - s.width) / 2)}px`;
      st.width = `${s.width}px`;
      st.height = `${s.height}px`;
    });
  }

  /**
   * A page's own size replaces the placeholder: what is at the top of the
   * view doesn't move, and the window is computed again (pages that moved
   * into view get painted, pages that moved out are released).
   */
  private measured(i: number, size: Size) {
    const slot = this.slots[i];
    if (!slot) return;
    const same = slot.size
      ? slot.size.width === size.width && slot.size.height === size.height
      : size.width === this.firstPage.width && size.height === this.firstPage.height;
    slot.size = size;
    if (same) return;
    const before = { tops: this.tops, heights: this.heights };
    const scrollTop = this.scrollTop();
    this.layout();
    const next = anchoredScrollTop(before, { tops: this.tops, heights: this.heights }, scrollTop);
    if (!this.hidden && next !== scrollTop) this.scroller.scrollTop = next;
    this.schedule();
  }

  /** Releases canvases that left the render window and paints the pages in it. */
  private update() {
    if (this.destroyed || this.frozen) return;
    this.dpr = devicePixelRatio();
    const view = visiblePages(this.tops, this.heights, this.scrollTop(), this.scroller.clientHeight);
    if (!view) return;
    const win = renderWindow(view, this.slots.length);
    // Release first: at no time do more pages than the window hold a canvas.
    this.slots.forEach((s, i) => {
      if ((i < win.first || i > win.last) && (s.canvas || s.task || s.el.dataset.state === "loading")) this.release(i);
    });
    const order: number[] = [];
    for (let i = win.first; i <= win.last; i++) order.push(i);
    // The page in view first, then outwards.
    order.sort((a, b) => Math.abs(a - view.current) - Math.abs(b - view.current));
    for (const i of order) this.paint(i);
  }

  /** Shows a hidden view: the caller removes the old one, the pages appear from the top. */
  private reveal() {
    if (!this.hidden || this.destroyed) return;
    this.hidden = false;
    this.options.onReveal?.();
    this.inner.className = "relative";
    this.scroller.scrollTop = 0;
    this.schedule();
  }

  private release(i: number) {
    const slot = this.slots[i];
    if (!slot) return;
    slot.token += 1;
    if (slot.task) {
      // Rejects with RenderingCancelledException, which `paint` ignores.
      slot.task.cancel();
      countCancellation();
      slot.task = null;
    }
    if (slot.canvas) {
      // A zero-sized canvas gives its backing store back to WebKit at once.
      slot.canvas.width = 0;
      slot.canvas.height = 0;
      slot.canvas.remove();
      slot.canvas = null;
    }
    slot.scale = 0;
    slot.page?.cleanup();
    slot.el.dataset.state = "placeholder";
  }

  private paint(i: number) {
    const slot = this.slots[i];
    if (!slot || slot.task || slot.el.dataset.state === "loading") return;
    if (slot.canvas && slot.scale === this.scale && slot.dpr === this.dpr) return;
    if (slot.canvas) this.release(i);
    const token = ++slot.token;
    slot.el.dataset.state = "loading";
    const stale = () => this.destroyed || this.frozen || slot.token !== token;
    void (async () => {
      try {
        const page = slot.page ?? (await Promise.race([this.doc.getPage(i + 1), this.failed]));
        if (stale()) return;
        slot.page = page;
        const own = page.getViewport({ scale: 1 });
        this.measured(i, { width: own.width, height: own.height });
        const viewport = page.getViewport({ scale: this.scale });
        const dims = canvasSize(
          viewport.width,
          viewport.height,
          this.dpr,
          this.options.maxCanvasPixels ?? MAX_CANVAS_PIXELS,
        );
        const canvas = document.createElement("canvas");
        canvas.className = "absolute inset-0 block h-full w-full";
        canvas.width = dims.width;
        canvas.height = dims.height;
        slot.el.append(canvas);
        slot.canvas = canvas;
        slot.scale = this.scale;
        slot.dpr = this.dpr;
        // DPR only sizes the canvas: the viewport (CSS pixels) is the geometry.
        const transform = dims.scaleX !== 1 || dims.scaleY !== 1 ? [dims.scaleX, 0, 0, dims.scaleY, 0, 0] : undefined;
        const task = page.render(transform ? { canvas, viewport, transform } : { canvas, viewport });
        slot.task = task;
        try {
          await Promise.race([task.promise, this.failed]);
        } finally {
          if (slot.task === task) slot.task = null;
        }
        if (stale()) return;
        slot.el.dataset.state = "rendered";
        if (i === 0 && !this.firstPainted) {
          this.firstPainted = true;
          this.reveal();
          this.options.onFirstPaint?.();
        }
      } catch (e) {
        if (isRenderingCancelled(e) || stale()) return;
        slot.el.dataset.state = "error";
        // Nothing to wait for: show what there is (and the error) rather than the old document.
        this.reveal();
        this.options.onError?.(e);
      }
    })();
  }
}
