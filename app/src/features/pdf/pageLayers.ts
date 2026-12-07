// What a painted page holds above its canvas (M5-02): PDF.js's `TextLayer`
// (selectable, copyable text, and where search matches are highlighted) and
// our own overlay of the page's `Link` annotations (owner decision D3): an
// internal destination navigates in the viewer, an external `http`, `https`
// or `mailto` URL asks for confirmation first. No annotation layer: no
// widgets, forms, attachments or PDF actions. Everything is built with the
// DOM and CSSOM (no markup, no style attributes: strict CSP) and is removed
// with the page (`dispose`), which also cancels a text layer still rendering.

import { type ExternalUrl, normalizeExternalUrl } from "@/shared/lib/externalUrl";
import { Lru, MAX_CACHED_PAGES } from "./lru";
import type { PageLayerContext, PageLayers } from "./PdfView";
import {
  createTextLayer,
  type PdfAnnotation,
  type PdfDocument,
  type PdfTextContent,
  type PdfTextLayer,
  type PdfViewport,
} from "./pdfjs";
import type { TextPoint } from "./search";

/** PDF.js `AnnotationType.LINK`. */
const LINK = 2;

/** A search match on one page, as the text layer highlights it. */
export interface PageMatch {
  begin: TextPoint;
  end: TextPoint;
  selected: boolean;
}

/** A highlight inside one text item: `start..end` (UTF-16 offsets of its string). */
export interface ItemRange {
  item: number;
  start: number;
  end: number;
  selected: boolean;
}

/** The ranges a match covers in each item it spans. */
export function itemRanges(
  begin: TextPoint,
  end: TextPoint,
  lengths: readonly number[],
  selected: boolean,
): ItemRange[] {
  const out: ItemRange[] = [];
  for (let item = begin.item; item <= end.item; item++) {
    const start = item === begin.item ? begin.offset : 0;
    const stop = item === end.item ? end.offset : (lengths[item] ?? 0);
    if (stop > start) out.push({ item, start, end: stop, selected });
  }
  return out;
}

/**
 * Rewrites the text items of `ranges` with highlight spans (the classes of
 * `pdf_viewer.css`); items highlighted before and not now get their plain
 * text back. Returns the items now highlighted.
 */
export function paintHighlights(
  divs: readonly HTMLElement[],
  texts: readonly string[],
  ranges: readonly ItemRange[],
  before: ReadonlySet<number>,
): Set<number> {
  const byItem = new Map<number, ItemRange[]>();
  for (const r of ranges) byItem.set(r.item, [...(byItem.get(r.item) ?? []), r]);
  for (const item of before) {
    if (!byItem.has(item)) {
      const div = divs[item];
      if (div) div.textContent = texts[item] ?? "";
    }
  }
  for (const [item, list] of byItem) {
    const div = divs[item];
    const text = texts[item] ?? "";
    if (!div) continue;
    list.sort((a, b) => a.start - b.start);
    div.textContent = "";
    let at = 0;
    for (const r of list) {
      if (r.start < at) continue;
      if (r.start > at) div.append(text.slice(at, r.start));
      const span = document.createElement("span");
      span.className = r.selected ? "highlight appended selected" : "highlight appended";
      span.textContent = text.slice(r.start, r.end);
      div.append(span);
      at = r.end;
    }
    if (at < text.length) div.append(text.slice(at));
  }
  return new Set(byItem.keys());
}

/** Text contents per document and page, shared by the text layers and the search (bounded per document). */
const texts = new WeakMap<PdfDocument, Lru<number, Promise<PdfTextContent>>>();

/** Page `index`'s text content (kept for the most recently used pages of each document). */
export function textContentOf(doc: PdfDocument, index: number): Promise<PdfTextContent> {
  let perDoc = texts.get(doc);
  if (!perDoc) {
    perDoc = new Lru(MAX_CACHED_PAGES);
    texts.set(doc, perDoc);
  }
  let p = perDoc.get(index);
  if (!p) {
    p = doc.getPage(index + 1).then((page) => {
      if (!page.getTextContent) return { items: [] };
      return page.getTextContent();
    });
    // A failed read is tried again next time.
    p.catch(() => perDoc?.delete(index));
    perDoc.set(index, p);
  }
  return p;
}

/** Where an internal link goes: a zero-based page and, when the destination says, the top in points from the page's top. */
export interface LinkTarget {
  index: number;
  /** PDF user space y of the destination's top (y up), when given. */
  y: number | null;
}

/** Resolves a `Link` annotation's destination (a name or an explicit array) to a page. */
export async function resolveDestination(doc: PdfDocument, dest: unknown): Promise<LinkTarget | null> {
  const explicit = typeof dest === "string" ? await doc.getDestination?.(dest) : dest;
  if (!Array.isArray(explicit) || explicit.length === 0) return null;
  const [ref, kind, ...args] = explicit as [unknown, unknown, ...unknown[]];
  let index: number | null = null;
  if (ref && typeof ref === "object" && "num" in ref && "gen" in ref && doc.getPageIndex) {
    index = await doc.getPageIndex(ref as { num: number; gen: number });
  } else if (typeof ref === "number" && Number.isInteger(ref)) {
    index = ref;
  }
  if (index === null || index < 0 || index >= doc.numPages) return null;
  const name = (kind as { name?: unknown } | null)?.name;
  const top = name === "XYZ" ? args[1] : name === "FitH" || name === "FitBH" ? args[0] : null;
  return { index, y: typeof top === "number" && Number.isFinite(top) ? top : null };
}

export interface LayerDeps {
  doc: PdfDocument;
  /** "Link to page {page}" / "Link: {url}" (localized). */
  linkLabel(kind: "internal" | "external", target: string): string;
  onInternalLink(target: LinkTarget): void;
  /** An allowed external link was activated: the pane asks before opening it (showing `url.href`). */
  onExternalLink(url: ExternalUrl, from: HTMLElement): void;
  /** The text layer of a page is ready (search highlights go on it now). */
  onText?(layers: PageLayerHandle): void;
}

export interface PageLayerHandle extends PageLayers {
  readonly index: number;
  /** Highlights the search matches on this page (replacing the previous ones). */
  highlight(matches: readonly PageMatch[]): void;
  /** The selected highlight, relative to the page (CSS pixels), if it is on this page. */
  selectedBox(): { top: number; height: number } | null;
  /** Whether the text layer is drawn. */
  readonly ready: boolean;
}

function linkBox(
  viewport: PdfViewport,
  rect: number[],
): { left: number; top: number; width: number; height: number } | null {
  const [ax = Number.NaN, ay = Number.NaN, bx = Number.NaN, by = Number.NaN] = rect;
  if (!viewport.convertToViewportPoint) return null;
  const [x1 = Number.NaN, y1 = Number.NaN] = viewport.convertToViewportPoint(ax, ay);
  const [x2 = Number.NaN, y2 = Number.NaN] = viewport.convertToViewportPoint(bx, by);
  if (![x1, y1, x2, y2].every(Number.isFinite)) return null;
  const left = Math.min(x1, x2);
  const top = Math.min(y1, y2);
  const width = Math.abs(x2 - x1);
  const height = Math.abs(y2 - y1);
  return width > 0 && height > 0 ? { left, top, width, height } : null;
}

/** Builds a painted page's text layer and link overlay. */
export function createPageLayers(ctx: PageLayerContext, deps: LayerDeps): PageLayerHandle {
  let disposed = false;
  let textLayer: PdfTextLayer | null = null;
  let highlighted = new Set<number>();
  let pending: readonly PageMatch[] = [];
  const text = document.createElement("div");
  text.className = "textLayer";
  ctx.el.append(text);
  const links = document.createElement("div");
  links.className = "pdf-links";
  ctx.el.append(links);

  const handle: PageLayerHandle = {
    index: ctx.index,
    get ready() {
      return textLayer !== null && !disposed;
    },
    highlight(matches) {
      pending = matches;
      if (!textLayer || disposed) return;
      const texts = textLayer.textContentItemsStr;
      const lengths = texts.map((s) => s.length);
      const ranges = matches.flatMap((m) => itemRanges(m.begin, m.end, lengths, m.selected));
      highlighted = paintHighlights(textLayer.textDivs, texts, ranges, highlighted);
    },
    selectedBox() {
      const sel = text.querySelector<HTMLElement>(".highlight.selected");
      if (!sel) return null;
      const page = ctx.el.getBoundingClientRect();
      const box = sel.getBoundingClientRect();
      return { top: box.top - page.top, height: box.height };
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      textLayer?.cancel();
      text.remove();
      links.remove();
    },
  };

  void (async () => {
    try {
      const content = await textContentOf(deps.doc, ctx.index);
      if (disposed) return;
      const layer = await createTextLayer({ textContentSource: content, container: text, viewport: ctx.viewport });
      if (disposed) return;
      await layer.render();
      if (disposed) return;
      textLayer = layer;
      if (pending.length > 0) handle.highlight(pending);
      deps.onText?.(handle);
    } catch {
      // Canceled with the page, or a page without readable text: the canvas still shows it.
    }
  })();

  void (async () => {
    let annotations: PdfAnnotation[] = [];
    try {
      annotations = (await ctx.page.getAnnotations?.({ intent: "display" })) ?? [];
    } catch {
      return;
    }
    if (disposed) return;
    for (const a of annotations) {
      if (a.annotationType !== LINK || !Array.isArray(a.rect)) continue;
      // What is shown and opened is the normalized URL; a link that doesn't survive that gets no overlay.
      const external = a.dest === undefined || a.dest === null ? normalizeExternalUrl(a.url ?? a.unsafeUrl) : null;
      const internal = a.dest !== undefined && a.dest !== null;
      if (!internal && !external) continue;
      const box = linkBox(ctx.viewport, a.rect);
      if (!box) continue;
      const el = document.createElement("span");
      el.className = "pdf-link";
      el.setAttribute("role", "link");
      el.tabIndex = 0;
      el.style.left = `${box.left}px`;
      el.style.top = `${box.top}px`;
      el.style.width = `${box.width}px`;
      el.style.height = `${box.height}px`;
      if (external) {
        el.setAttribute("aria-label", deps.linkLabel("external", external.href));
        el.title = external.href;
      } else {
        el.setAttribute("aria-label", deps.linkLabel("internal", ""));
      }
      const activate = () => {
        if (external) {
          deps.onExternalLink(external, el);
          return;
        }
        void resolveDestination(deps.doc, a.dest).then(
          (target) => {
            if (target && !disposed) deps.onInternalLink(target);
          },
          () => {},
        );
      };
      el.addEventListener("click", (e) => {
        e.preventDefault();
        activate();
      });
      el.addEventListener("keydown", (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          activate();
        }
      });
      links.append(el);
      // Internal links name their page once it is known (screen readers).
      if (internal) {
        void resolveDestination(deps.doc, a.dest).then(
          (target) => {
            if (target && !disposed)
              el.setAttribute("aria-label", deps.linkLabel("internal", String(target.index + 1)));
          },
          () => {},
        );
      }
    }
  })();

  return handle;
}
