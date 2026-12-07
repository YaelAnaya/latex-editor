// The SyncTeX overlay of a painted page (M5-04): the forward result's line
// boxes, above the canvas, the text layer and the links, with
// `pointer-events: none` so selecting text, search highlights and links keep
// working under it. The current box is drawn strong, the alternatives dimmer
// and numbered; never by colour alone (a 2 px outline, solid or dashed, plus a
// fill and the number). Built with classes and the CSSOM (no markup, no style
// attributes: strict CSP); removed with the page. Hidden from assistive
// technology: the result is announced by the pane's live region.

import type { CssRect } from "./geometry";

export interface OverlayHit {
  rect: CssRect;
  /** The current box ("1 of 3"); the others are alternatives. */
  current: boolean;
  /** One-based rank among the results (shown when there are several). */
  n: number;
  total: number;
}

export interface SyncLayer {
  draw(hits: readonly OverlayHit[]): void;
  dispose(): void;
}

/** Outlines are drawn around the box: it is grown by this much (CSS pixels) so they don't cover the glyphs' edges. */
const PAD = 2;

export function createSyncLayer(page: HTMLElement): SyncLayer {
  const layer = document.createElement("div");
  layer.className = "pdf-sync-layer";
  layer.setAttribute("aria-hidden", "true");
  page.append(layer);
  return {
    draw(hits) {
      layer.replaceChildren(
        ...hits.map((h) => {
          const el = document.createElement("div");
          el.className = h.current ? "pdf-sync-hit pdf-sync-current" : "pdf-sync-hit pdf-sync-alternative";
          el.dataset.syncHit = h.current ? "current" : "alternative";
          el.dataset.n = String(h.n);
          el.style.left = `${h.rect.left - PAD}px`;
          el.style.top = `${h.rect.top - PAD}px`;
          el.style.width = `${h.rect.width + 2 * PAD}px`;
          el.style.height = `${Math.max(h.rect.height, 1) + 2 * PAD}px`;
          if (h.total > 1) {
            const n = document.createElement("span");
            n.className = "pdf-sync-n";
            n.textContent = String(h.n);
            el.append(n);
          }
          return el;
        }),
      );
    },
    dispose() {
      layer.remove();
    },
  };
}
