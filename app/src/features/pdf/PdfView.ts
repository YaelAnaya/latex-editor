// The page surface of the PDF viewer (M5-01, zoom and position M5-02): one
// container per page in a continuous vertical scroll, a canvas only for the
// pages in the render window (the page in view ±2, `layout.ts`), each painted
// by a cancellable PDF.js `RenderTask`, with its text layer and links
// (`layers`) created once it is painted and dropped with it. Imperative on
// purpose: scrolling never re-renders React. A page whose size isn't known
// yet uses the first page's size; when its own arrives the page at the top of
// the view stays where it is.

import {
  anchoredScrollTop,
  canvasSize,
  clampPosition,
  layoutPages,
  MAX_CANVAS_PIXELS,
  PAGE_PADDING,
  positionAt,
  renderWindow,
  type Size,
  scrollTopFor,
  type ViewPosition,
  visiblePages,
} from "./layout";
import {
  countCancellation,
  isRenderingCancelled,
  type PdfDocument,
  type PdfPage,
  type PdfRenderTask,
  type PdfViewport,
} from "./pdfjs";
import { DEFAULT_ZOOM, scaleFor, type Zoom } from "./zoom";

/** What a page's extra layers (text, links) are built from, once its canvas is painted. */
export interface PageLayerContext {
  /** Zero-based page. */
  index: number;
  page: PdfPage;
  el: HTMLDivElement;
  /** PDF.js's own viewport object at the current scale (CSS pixels). */
  viewport: ReturnType<PdfPage["getViewport"]>;
  scale: number;
}

export interface PageLayers {
  /** The page left the render window, the scale changed or the view went away. */
  dispose(): void;
}

/** What the view reports after each scroll, zoom or resize. */
export interface ViewState {
  /** The page under the centre of the view (one-based): the page field. */
  page: number;
  /** What is stored per Main Document. */
  position: ViewPosition;
  scale: number;
  zoom: Zoom;
  count: number;
}

export interface PdfViewOptions {
  /** Accessible name of page `n` (1-based) of `count`. */
  pageLabel(n: number, count: number): string;
  /** The pages at the starting position were painted for the first time. */
  onFirstPaint?(): void;
  /** Reading or rendering failed for a reason other than cancellation. */
  onError?(error: unknown): void;
  /**
   * Built while another view still shows the previous document: the pages
   * stay invisible until the pages at the starting position are painted, or
   * one fails, then `onReveal` runs (the caller removes the old view) and
   * they appear at that position (no blank frame, no jump to the top).
   */
  hidden?: boolean;
  onReveal?(): void;
  /** Rejects when the document's bytes can't be read any more (`PdfLoad.failed`). */
  failed?: Promise<never>;
  maxCanvasPixels?: number;
  /** The zoom to start with (M5-02); fit width by default. */
  zoom?: Zoom;
  /**
   * Viewer rotation added to each page's own /Rotate (0, 90, 180, 270; M5-04).
   * There is no user control for it (owner decision D2): it exists for the
   * geometry and a test hook.
   */
  rotation?: number;
  /**
   * Where to start (page clamped to the document, M5-02). A hidden view asks
   * again when it is revealed, so it lands where the old view was then.
   */
  position?: () => ViewPosition | null;
  /** The view moved, zoomed or was resized (not while hidden or replaced). */
  onView?(state: ViewState): void;
  /** Builds a painted page's text layer and links. */
  layers?(ctx: PageLayerContext): PageLayers | null;
}

interface Slot {
  el: HTMLDivElement;
  /** Size at scale 1 (points), once the page itself was read. */
  size: Size | null;
  page: PdfPage | null;
  canvas: HTMLCanvasElement | null;
  task: PdfRenderTask | null;
  layers: PageLayers | null;
  /** The scale and device pixel ratio `canvas` was painted at. */
  scale: number;
  dpr: number;
  /** Bumped whenever the slot is released: older async work is dropped. */
  token: number;
}

const never = new Promise<never>(() => {});
const normalizeRotation = (r: number) => (((Math.round(r / 90) * 90) % 360) + 360) % 360;
/** PDF.js's viewport at `scale`, the page's /Rotate plus `rotation` (PDF.js's `rotation` is absolute). */
export const viewportAt = (page: PdfPage, scale: number, rotation: number): PdfViewport =>
  rotation === 0
    ? page.getViewport({ scale })
    : page.getViewport({ scale, rotation: ((page.rotate ?? 0) + rotation) % 360 });
/** Dragging the pane divider repaints once it settles, not for every frame of the drag. */
export const RESIZE_DEBOUNCE_MS = 150;
const devicePixelRatio = () => window.devicePixelRatio || 1;

export class PdfView {
  private readonly inner: HTMLDivElement;
  private readonly slots: Slot[];
  private scale = 1;
  private zoomValue: Zoom;
  private rotationValue: number;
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
  private viewHeight = 0;
  /** Where a hidden view will be shown (its `scrollTop` once revealed). */
  private target = 0;
  private reported = "";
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
    this.zoomValue = options.zoom ?? DEFAULT_ZOOM;
    this.rotationValue = normalizeRotation(options.rotation ?? 0);
    this.inner = document.createElement("div");
    this.inner.className = this.hidden ? "invisible absolute top-0 left-0" : "relative";
    this.slots = Array.from({ length: doc.numPages }, (_, i) => {
      const el = document.createElement("div");
      el.className = "pdf-page absolute overflow-hidden bg-white shadow-sm ring-1 ring-black/10";
      el.dataset.page = String(i + 1);
      el.dataset.state = "placeholder";
      // A group, not an image: the text layer and the links are inside.
      el.setAttribute("role", "group");
      el.setAttribute("aria-label", options.pageLabel(i + 1, doc.numPages));
      this.inner.append(el);
      return {
        el,
        size: null,
        page: null,
        canvas: null,
        task: null,
        layers: null,
        scale: 0,
        dpr: 0,
        token: 0,
      };
    });
    scroller.append(this.inner);
    this.viewWidth = scroller.clientWidth;
    this.viewHeight = scroller.clientHeight;
    this.scale = this.scaleNow();
    this.layout();
    this.target = this.startTop();
    if (!this.hidden) scroller.scrollTop = this.target;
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

  get count(): number {
    return this.slots.length;
  }

  /** Replaced by a newer view (its pages stay on screen until that one shows) or destroyed. */
  get retired(): boolean {
    return this.frozen || this.destroyed;
  }

  get zoom(): Zoom {
    return this.zoomValue;
  }

  get currentScale(): number {
    return this.scale;
  }

  /** The viewer rotation (added to each page's /Rotate). */
  get rotation(): number {
    return this.rotationValue;
  }

  /**
   * PDF.js's viewport of `page` as this view shows it (CSS pixels): the
   * current scale, the page's /Rotate plus the viewer rotation. Its
   * `transform` is what the SyncTeX geometry uses (`geometry.ts`).
   */
  viewportOf(page: PdfPage): PdfViewport {
    return viewportAt(page, this.scale, this.rotationValue);
  }

  /** The document's page `index` (zero-based): the one this view already read, if any. */
  pageOf(index: number): Promise<PdfPage> {
    const slot = this.slots[index];
    return slot?.page ? Promise.resolve(slot.page) : this.doc.getPage(index + 1);
  }

  /** The container of page `index` (zero-based). */
  pageElement(index: number): HTMLElement | null {
    return this.slots[index]?.el ?? null;
  }

  /**
   * Scrolls so that `rect` (CSS pixels inside page `index`) is centred in the
   * view, as far as the scroll range allows; smooth unless `instant`.
   */
  centre(index: number, rect: { left: number; top: number; width: number; height: number }, instant: boolean): void {
    if (this.destroyed || this.frozen || this.hidden) return;
    const slot = this.slots[index];
    if (!slot) return;
    const top = (this.tops[index] ?? 0) + rect.top + rect.height / 2 - this.scroller.clientHeight / 2;
    const left =
      Number.parseFloat(slot.el.style.left || "0") + rect.left + rect.width / 2 - this.scroller.clientWidth / 2;
    const to = { top: Math.max(0, top), left: Math.max(0, left) };
    if (instant || typeof this.scroller.scrollTo !== "function") {
      this.scroller.scrollTop = to.top;
      this.scroller.scrollLeft = to.left;
    } else {
      this.scroller.scrollTo({ ...to, behavior: "smooth" });
    }
    this.schedule();
  }

  /** A new viewer rotation (the test hook of owner decision D2): every page is laid out and painted again. */
  setRotation(rotation: number): void {
    if (this.destroyed || this.frozen) return;
    const next = normalizeRotation(rotation);
    if (next === this.rotationValue) return;
    const position = this.position();
    this.rotationValue = next;
    this.slots.forEach((_, i) => {
      this.release(i);
    });
    this.scale = this.scaleNow();
    this.layout();
    // The same page and fraction of it stay at the top of the view.
    const top = scrollTopFor(this.tops, this.heights, position);
    if (this.hidden) this.target = top;
    else this.scroller.scrollTop = top;
    this.update();
    this.report(true);
  }

  /** Where the view is now (what is stored per Main Document). */
  position(): ViewPosition {
    return positionAt(this.tops, this.heights, this.scrollTop());
  }

  /** Page `index`'s size at scale 1 (points; the first page's until it is read). */
  pageSize(index: number): Size {
    return this.slots[index]?.size ?? this.firstPage;
  }

  /** The page under the centre of the view (one-based). */
  currentPage(): number {
    const v = visiblePages(this.tops, this.heights, this.scrollTop(), this.scroller.clientHeight);
    return (v?.current ?? 0) + 1;
  }

  /** Shows `p` (page clamped to the document). */
  goTo(p: ViewPosition): void {
    if (this.destroyed || this.frozen) return;
    const top = scrollTopFor(this.tops, this.heights, p);
    if (this.hidden) this.target = top;
    else this.scroller.scrollTop = top;
    this.schedule();
  }

  /**
   * Scrolls so that `top..top+height` (CSS pixels inside page `index`) is in
   * view, a third of the way down, unless it already is.
   */
  reveal(index: number, top: number, height: number): void {
    if (this.destroyed || this.frozen || this.hidden) return;
    const y = (this.tops[index] ?? 0) + top;
    const view = this.scroller.clientHeight;
    const now = this.scroller.scrollTop;
    if (y >= now && y + height <= now + view) return;
    this.scroller.scrollTop = Math.max(0, y - view / 3);
    this.schedule();
  }

  /** A new zoom: the page at the top of the view keeps the same fraction in view. */
  setZoom(zoom: Zoom): void {
    if (this.destroyed || this.frozen) return;
    this.zoomValue = zoom;
    this.applyScale(this.scaleNow());
    this.report(true);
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

  /** The scale the zoom means in the current view (fit modes follow its size). */
  private scaleNow(): number {
    const view = { width: this.scroller.clientWidth, height: this.scroller.clientHeight };
    return scaleFor(this.zoomValue, view, this.oriented(this.firstPage));
  }

  /** The `scrollTop` of the starting position (the top without one). */
  private startTop(): number {
    const p = this.options.position?.();
    return p ? scrollTopFor(this.tops, this.heights, clampPosition(p, this.slots.length)) : 0;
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
    const height = this.scroller.clientHeight;
    // Fit page follows the height too; every other zoom only the width (centring).
    const matters = width !== this.viewWidth || (this.zoomValue === "fitPage" && height !== this.viewHeight);
    if (!matters) {
      this.viewHeight = height;
      this.schedule();
      return;
    }
    clearTimeout(this.resizeTimer);
    this.resizeTimer = setTimeout(() => this.applySize(), RESIZE_DEBOUNCE_MS);
  }

  private applySize() {
    if (this.destroyed || this.frozen) return;
    this.viewWidth = this.scroller.clientWidth;
    this.viewHeight = this.scroller.clientHeight;
    this.applyScale(this.scaleNow());
    this.report(true);
  }

  private applyScale(scale: number) {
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
    const next = anchoredScrollTop(before, { tops: this.tops, heights: this.heights }, scrollTop, true);
    if (this.hidden) this.target = next;
    else this.scroller.scrollTop = next;
    this.update();
  }

  /** Where the view is: a hidden view is where it will be shown. */
  private scrollTop() {
    return this.hidden ? this.target : this.scroller.scrollTop;
  }

  /** A page's size (its own /Rotate applied) turned by the viewer rotation. */
  private oriented(size: Size): Size {
    return this.rotationValue % 180 === 0 ? size : { width: size.height, height: size.width };
  }

  /** Sizes and positions every page container (CSS pixels) for the current scale. */
  private layout() {
    const sizes = this.slots.map((s) => {
      const base = this.oriented(s.size ?? this.firstPage);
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
      // The text layer's size and font scale (PDF.js's `pdf_viewer.css` variables).
      st.setProperty("--total-scale-factor", String(this.scale));
      st.setProperty("--scale-round-x", "1px");
      st.setProperty("--scale-round-y", "1px");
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
    if (this.hidden) this.target = next;
    else if (next !== scrollTop) this.scroller.scrollTop = next;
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
    this.report();
  }

  /** Tells the pane where the view is, when something changed (`force`: zoom or size). */
  private report(force = false) {
    if (this.hidden || this.destroyed || this.frozen || !this.options.onView) return;
    const position = this.position();
    const state: ViewState = {
      page: this.currentPage(),
      position,
      scale: this.scale,
      zoom: this.zoomValue,
      count: this.slots.length,
    };
    const key = `${state.page}:${position.page}:${position.offset.toFixed(4)}:${state.scale}:${state.zoom}`;
    if (!force && key === this.reported) return;
    this.reported = key;
    this.options.onView(state);
  }

  /** Every page in view at the starting position is painted (or failed): the view can be shown. */
  private startPainted(): boolean {
    const v = visiblePages(this.tops, this.heights, this.scrollTop(), this.scroller.clientHeight);
    if (!v) return true;
    for (let i = v.first; i <= v.last; i++) {
      const s = this.slots[i]?.el.dataset.state;
      if (s !== "rendered" && s !== "error") return false;
    }
    return true;
  }

  /** Shows a hidden view where it was meant to be: the caller removes the old one. */
  private show() {
    if (!this.hidden || this.destroyed) return;
    // Asked before the old view goes: where it is now is where this one appears.
    const p = this.options.position?.();
    const top = p ? scrollTopFor(this.tops, this.heights, clampPosition(p, this.slots.length)) : this.target;
    this.hidden = false;
    this.options.onReveal?.();
    this.inner.className = "relative";
    this.scroller.scrollTop = top;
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
    slot.layers?.dispose();
    slot.layers = null;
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

  private firstPaintDone() {
    if (this.firstPainted || !this.startPainted()) return;
    this.firstPainted = true;
    this.show();
    this.options.onFirstPaint?.();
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
        const scale = this.scale;
        const viewport = viewportAt(page, scale, this.rotationValue);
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
        slot.el.prepend(canvas);
        slot.canvas = canvas;
        slot.scale = scale;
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
        slot.layers = this.options.layers?.({ index: i, page, el: slot.el, viewport, scale }) ?? null;
        this.firstPaintDone();
      } catch (e) {
        if (isRenderingCancelled(e) || stale()) return;
        slot.el.dataset.state = "error";
        // Nothing to wait for: show what there is (and the error) rather than the old document.
        this.firstPainted = true;
        this.show();
        this.options.onError?.(e);
      }
    })();
  }
}
