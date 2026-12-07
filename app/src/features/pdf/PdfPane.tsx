import { type KeyboardEvent, useCallback, useEffect, useRef, useState } from "react";
import { canBuild, isBusy, requestBuild, useBuild } from "@/features/build/buildStore";
import { failureTab, showBuildFailure } from "@/features/diagnostics/buildDiagnostics";
import { useErrorText, useLocale, useT } from "@/shared/i18n/i18n";
import { IpcError, ipc } from "@/shared/ipc";
import { inTauri } from "@/shared/ipc/bridge";
import type { ExternalUrl } from "@/shared/lib/externalUrl";
import { Button } from "@/shared/ui/button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuShortcut,
  ContextMenuTrigger,
} from "@/shared/ui/context-menu";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { candidateMark, useArtifacts } from "./artifactStore";
import { type Banner, paneMessages } from "./banner";
import { attachPane, isReleased, painted, readFailed, useDocuments } from "./documents";
import { cssToSyncTex, type Matrix, type Point, syncBoxToCss, unitSupported } from "./geometry";
import type { ViewPosition } from "./layout";
import { useBuildOutcomes } from "./outcomes";
import { PdfSearchBar } from "./PdfSearchBar";
import { PdfToolbar } from "./PdfToolbar";
import { PdfView, type ViewState, viewportAt } from "./PdfView";
import { createPageLayers, type LinkTarget, type PageLayerHandle } from "./pageLayers";
import type { PdfDocument } from "./pdfjs";
import { FORWARD_KEYS, FORWARD_SHORTCUT, SYNC_UNAVAILABLE_ID, SyncBar, useSyncUnavailable } from "./SyncBar";
import { closeSearch, documentChanged, openSearch, search, useSearch } from "./searchStore";
import {
  markUnitBlocked,
  pageBoxes,
  type SyncHighlight,
  type SyncMessage,
  syncForward,
  syncInverse,
  takePdfFocus,
  useSync,
} from "./sync";
import { createSyncLayer, type OverlayHit, type SyncLayer } from "./syncOverlay";
import { rememberViewer, useViewerState } from "./viewerState";
import { DEFAULT_ZOOM, isFitMode, type Zoom, zoomIn, zoomOut } from "./zoom";

/** NFR-03: from a candidate's arrival to its first page painted on screen (read in the WebView console). */
export const FIRST_PAINT_MEASURE = "pdf-first-paint";
/** How long the "exported to" message stays. */
const EXPORT_MESSAGE_MS = 10_000;
/** Arrow keys scroll this much (CSS pixels); Page Up/Down a view less this overlap. */
const LINE_STEP = 40;

function measureFirstPaint(id: string) {
  try {
    if (performance.getEntriesByName(candidateMark(id)).length === 0) return;
    performance.measure(FIRST_PAINT_MEASURE, { start: candidateMark(id), detail: { artifactId: id } });
    performance.clearMarks(candidateMark(id));
  } catch {
    // No User Timing (tests): nothing to measure.
  }
}

const isMod = (e: KeyboardEvent) => (e.metaKey || e.ctrlKey) && !e.altKey;

/** A view and the text/link layers of its painted pages. */
interface Shown {
  /** The Artifact it shows. */
  id: string;
  view: PdfView;
  doc: PdfDocument;
  mainDocument: string;
  layers: Map<number, PageLayerHandle>;
  /** The SyncTeX overlay of each painted page (M5-04). */
  syncLayers: Map<number, SyncLayer>;
}

/**
 * Installed by e2e tests outside Tauri (never in the app): the pane fills it
 * with hooks to rotate the view (no user control, owner decision D2) and to
 * set an exact zoom.
 */
interface PdfTestHook {
  rotate?(degrees: number): void;
  zoom?(zoom: Zoom): void;
}
const testHook = () =>
  inTauri() ? undefined : (globalThis as { __LATEX_EDITOR_PDF_HOOK__?: PdfTestHook }).__LATEX_EDITOR_PDF_HOOK__;
/** How far (CSS pixels) the pointer may move between an Alt press and release for it to be a click. */
const ALT_CLICK_SLOP = 4;

const reducedMotion = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

/** Whether `node` is inside a page's text layer. */
const inTextLayer = (node: Node | null) =>
  !!(node instanceof Element ? node : node?.parentElement)?.closest(".textLayer");

/** The client point at the start of `r`: the centre of its first character (owner decision D7). */
function startPoint(r: Range): Point | null {
  const node = r.startContainer;
  const probe = document.createRange();
  let rect: DOMRect | undefined;
  if (node.nodeType === Node.TEXT_NODE) {
    const len = (node as Text).length;
    const at = Math.max(0, Math.min(r.startOffset, len - 1));
    probe.setStart(node, at);
    probe.setEnd(node, Math.min(len, at + 1));
    rect = probe.getClientRects()[0];
  }
  rect ??= r.getClientRects()[0];
  if (!rect || (rect.width === 0 && rect.height === 0)) return null;
  return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
}

/**
 * The PDF pane (M5-01, completed in M5-02): the active Main Document's Last
 * Good Artifact rendered by `PdfView` from the document the manager holds
 * (`documents.ts`), with its toolbar (page, zoom and fit, search, export),
 * text layer and links, and one banner at a time (`banner.ts`). Mounted only
 * while the pane is visible; unmounting releases the document, and the page,
 * offset and zoom come back from the viewer state (`viewerState.ts`). A new
 * Last Good Artifact of the same Main Document keeps them (the page clamped
 * when the PDF got shorter), drawn before the old pages go. The ready
 * message, the banners and the search count reach polite live regions;
 * "opening" doesn't, so an automatic Build after each save isn't announced
 * twice. SyncTeX (M5-04, `sync.ts`): the forward result is drawn on each
 * painted page's overlay and scrolled to; Alt+Click on a page and "Go to
 * source from selected point" convert a page point with `geometry.ts`.
 */
export function PdfPane() {
  const t = useT();
  const errorText = useErrorText();
  const locale = useLocale();
  const projectId = useWorkspace((s) => s.current?.project.id ?? null);
  const status = useArtifacts((s) => s.status);
  const lastGood = status?.lastGood ?? null;
  const checking = useArtifacts((s) => s.checking);
  const notice = useArtifacts((s) => s.notice);
  const shown = useDocuments((s) => s.shown);
  const opening = useDocuments((s) => s.opening);
  const error = useDocuments((s) => s.error);
  const isPainted = useDocuments((s) => s.shown !== null && s.painted === s.shown.id);
  const loadedFor = useViewerState((s) => s.loadedFor);
  const outcome = useBuildOutcomes((s) => (status?.mainDocument ? s.outcomes[status.mainDocument] : undefined));
  const buildStatus = useBuild((s) => s.status);
  const searchOpen = useSearch((s) => s.open);
  const pane = useRef<HTMLElement>(null);
  const scroller = useRef<HTMLDivElement | null>(null);
  /** The pages had the focus when they went away (Main Document switch): it moves to the pane. */
  const lostFocus = useRef(false);
  /** The view on screen, and the one replacing it while the pages at its position aren't painted yet. */
  const views = useRef<{ onScreen: Shown | null; pending: Shown | null }>({ onScreen: null, pending: null });
  /** Where the focus goes back to when the search bar closes. */
  const searchReturn = useRef<HTMLElement | null>(null);
  /** The current match isn't drawn yet: scroll to it once its page's text layer is. */
  const revealMatch = useRef(false);
  const [view, setView] = useState<ViewState | null>(null);
  const [exported, setExported] = useState<{ text: string; tone: "ok" | "error" } | null>(null);
  const [link, setLink] = useState<{ url: ExternalUrl; from: HTMLElement } | null>(null);
  /** The PDF's context menu: whether Copy has something to copy. */
  const [hasSelection, setHasSelection] = useState(false);
  /** What the PDF's context menu runs once it has closed. */
  const menuAction = useRef<(() => void) | null>(null);
  /** The link whose confirmation is open: the focus goes back to it. */
  const linkFrom = useRef<HTMLElement | null>(null);
  // Read when the pages are created; a language switch applies to the next document.
  const texts = {
    page: t("pdf.page"),
    internal: t("pdf.linkInternal"),
    pending: t("pdf.linkInternalPending"),
    external: t("pdf.linkExternal"),
  };
  const labels = useRef(texts);
  labels.current = texts;
  const project = useRef(projectId);
  project.current = projectId;
  const syncOff = useSyncUnavailable();
  /** The last text selection made in the pages (D7): a toolbar click or a menu may take the live one away. */
  const remembered = useRef<Range | null>(null);
  /** The viewer rotation set through the test hook (D2): new views keep it. */
  const rotation = useRef(0);
  /** The forward result the view was last scrolled to (`artifactId:reveal`). */
  const revealed = useRef<string | null>(null);

  /** Page CSS point `css` of page `index` of `s`, in SyncTeX space (`geometry.ts`), or why not. */
  const locate = async (
    s: Shown,
    index: number,
    css: Point,
    shownAs: { scale: number; rotation: number },
  ): Promise<{ page: number; point: Point } | SyncMessage> => {
    const pid = project.current;
    const page = await s.view.pageOf(index);
    if (!unitSupported(page.userUnit)) return { kind: "unavailable", reason: "userUnit" };
    const boxes = pid ? (await pageBoxes(pid, s.id))[index] : undefined;
    // The page as it was shown when the point was taken (a zoom meanwhile doesn't move it).
    const m = viewportAt(page, shownAs.scale, shownAs.rotation).transform;
    if (!boxes || !m || m.length !== 6) return { kind: "noMatch", direction: "source" };
    return { page: index + 1, point: cssToSyncTex(m as unknown as Matrix, boxes, css) };
  };

  /** The page of the view on screen that holds `target`, if any. */
  const pageAt = (s: Shown, target: Node | null) => {
    const el = (target instanceof Element ? target : target?.parentElement)?.closest<HTMLElement>("[data-page]");
    const index = el ? Number(el.dataset.page) - 1 : -1;
    return el && s.view.pageElement(index) === el ? { el, index } : null;
  };

  /** Inverse search at a client point of a page (Alt+Click, or the start of the selection). */
  const inverseAt = (client: Point, target: Node | null, from?: HTMLElement | null) => {
    const s = views.current.onScreen;
    const at = s && !s.view.retired ? pageAt(s, target) : null;
    if (!s || !at) return;
    // Relative to the page container's own rectangle (CSS pixels), never canvas pixels.
    const r = at.el.getBoundingClientRect();
    const css = { x: client.x - r.left, y: client.y - r.top };
    const shownAs = { scale: s.view.currentScale, rotation: s.view.rotation };
    void syncInverse(() => locate(s, at.index, css, shownAs), s.id, from);
  };

  /** Some text of the pages' text layer is selected (what the context menu's Copy copies). */
  const selectionInPages = () => {
    const el = scroller.current;
    const sel = document.getSelection();
    if (!el || !sel || sel.rangeCount === 0 || sel.isCollapsed) return false;
    const r = sel.getRangeAt(0);
    return el.contains(r.startContainer) && inTextLayer(r.startContainer) && sel.toString().length > 0;
  };

  /** "Go to source from selected point": the start of the text selection in the pages (owner decision D7). */
  const goToSource = (from?: HTMLElement | null) => {
    const s = views.current.onScreen;
    const el = scroller.current;
    const sel = document.getSelection();
    let range: Range | null = null;
    if (el && sel && sel.rangeCount > 0 && !sel.isCollapsed) {
      const r = sel.getRangeAt(0);
      if (el.contains(r.startContainer) && inTextLayer(r.startContainer)) range = r;
    }
    const kept = remembered.current;
    if (!range && kept && !kept.collapsed && kept.startContainer.isConnected) range = kept;
    const point = range ? startPoint(range) : null;
    if (!s || !range || !point) {
      void syncInverse(async () => ({ kind: "noSelection" }), s?.id ?? null, from);
      return;
    }
    inverseAt(point, range.startContainer, from);
  };

  // Alt/Option+Click on a page: no text selection starts and no link is followed (capture phase,
  // before the links' own handlers); the click goes to the source instead.
  // An Alt+drag (the pointer moved past ALT_CLICK_SLOP between press and release) is not a click.
  const altDown = useRef<Point | null>(null);
  const pointer = useRef({ down: (_e: MouseEvent) => {}, click: (_e: MouseEvent) => {} });
  pointer.current = {
    down: (e) => {
      altDown.current = e.altKey && e.button === 0 ? { x: e.clientX, y: e.clientY } : null;
      if (altDown.current) e.preventDefault();
    },
    click: (e) => {
      const down = altDown.current;
      altDown.current = null;
      if (!e.altKey || e.button !== 0) return;
      // An Alt click never follows a link or selects, even when it is not taken as a sync.
      e.preventDefault();
      e.stopPropagation();
      if (!down || Math.hypot(e.clientX - down.x, e.clientY - down.y) > ALT_CLICK_SLOP) return;
      inverseAt({ x: e.clientX, y: e.clientY }, e.target as Node | null);
    },
  };
  const listeners = useRef({
    down: (e: MouseEvent) => pointer.current.down(e),
    click: (e: MouseEvent) => pointer.current.click(e),
  }).current;

  // A ref callback runs before React removes the element, while it still holds the focus.
  const setScroller = useCallback(
    (el: HTMLDivElement | null) => {
      const old = scroller.current;
      if (!el && old?.contains(document.activeElement)) lostFocus.current = true;
      if (old && old !== el) {
        old.removeEventListener("mousedown", listeners.down, true);
        old.removeEventListener("click", listeners.click, true);
      }
      if (el && old !== el) {
        el.addEventListener("mousedown", listeners.down, true);
        el.addEventListener("click", listeners.click, true);
      }
      scroller.current = el;
    },
    [listeners],
  );

  // The selection made in the pages is remembered until another one replaces it or a click in the pages clears it.
  useEffect(() => {
    const onSelection = () => {
      const el = scroller.current;
      const sel = document.getSelection();
      if (!el || !sel || sel.rangeCount === 0) return;
      const r = sel.getRangeAt(0);
      if (!sel.isCollapsed) {
        remembered.current = el.contains(r.startContainer) && inTextLayer(r.startContainer) ? r.cloneRange() : null;
      } else if (el.contains(sel.anchorNode)) remembered.current = null;
    };
    document.addEventListener("selectionchange", onSelection);
    return () => document.removeEventListener("selectionchange", onSelection);
  }, []);

  /** Draws the forward result on the painted pages of `s` (nothing when it belongs to another Artifact). */
  const paintSync = useCallback((s: Shown | null) => {
    if (!s || s.view.retired) return;
    const h = useSync.getState().highlight;
    const pid = project.current;
    if (!h || h.artifactId !== s.id || !pid) {
      for (const layer of s.syncLayers.values()) layer.draw([]);
      return;
    }
    void pageBoxes(pid, s.id).then(
      async (pages) => {
        for (const [index, layer] of [...s.syncLayers]) {
          const page = await s.view.pageOf(index);
          if (useSync.getState().highlight !== h || s.view.retired) return;
          const m = s.view.viewportOf(page).transform;
          const g = pages[index];
          const hits: OverlayHit[] =
            m && g
              ? h.boxes.flatMap((b, i) =>
                  b.page === index + 1 && !h.outside[i]
                    ? [
                        {
                          rect: syncBoxToCss(m as unknown as Matrix, g, b),
                          current: i === h.current,
                          n: i + 1,
                          total: h.boxes.length,
                        },
                      ]
                    : [],
                )
              : [];
          if (s.syncLayers.get(index) === layer) layer.draw(hits);
        }
      },
      () => {},
    );
  }, []);

  /** Scrolls the current box of a forward result to the centre of the pane (instant under reduced motion). */
  const revealSync = useCallback((s: Shown, h: SyncHighlight) => {
    const box = h.boxes[h.current];
    const pid = project.current;
    if (!box || h.outside[h.current] || !pid || s.view.retired) return;
    revealed.current = `${h.artifactId}:${h.reveal}`;
    void (async () => {
      const [pages, page] = await Promise.all([pageBoxes(pid, s.id), s.view.pageOf(box.page - 1)]);
      if (useSync.getState().highlight?.reveal !== h.reveal || s.view.retired) return;
      if (!unitSupported(page.userUnit)) {
        markUnitBlocked(s.id, true);
        return;
      }
      const m = s.view.viewportOf(page).transform;
      const g = pages[box.page - 1];
      if (m && g) s.view.centre(box.page - 1, syncBoxToCss(m as unknown as Matrix, g, box), reducedMotion());
    })().catch(() => {});
  }, []);

  // The forward result follows the store: drawn on the painted pages, scrolled to when it is new or cycled.
  useEffect(
    () =>
      useSync.subscribe((s, prev) => {
        if (s.highlight === prev.highlight) return;
        const on = views.current.onScreen;
        paintSync(on);
        const h = s.highlight;
        if (on && h && h.artifactId === on.id && h.reveal !== prev.highlight?.reveal) revealSync(on, h);
      }),
    [paintSync, revealSync],
  );

  useEffect(() => {
    const detach = attachPane();
    const v = views.current;
    // Compact width: a sync action swapped the editor (which had the focus) for this pane.
    if (takePdfFocus()) pane.current?.focus();
    return () => {
      v.pending?.view.destroy();
      v.onScreen?.view.destroy();
      v.pending = null;
      v.onScreen = null;
      closeSearch();
      detach();
    };
  }, []);

  /**
   * Highlights the matches on the drawn pages of the views of the document they
   * were found in (never a replaced view: their offsets are another PDF's);
   * scrolls to the current one when the user asked to see it.
   */
  const paintMatches = useCallback((scroll: boolean) => {
    const { matches, current, doc } = useSearch.getState();
    const all = [views.current.onScreen, views.current.pending];
    for (const s of all) {
      // No document (the search closed or restarted): the highlights go (`matches` is empty then).
      if (!s || s.view.retired || (doc !== null && s.doc !== doc)) continue;
      for (const handle of s.layers.values()) {
        handle.highlight(
          matches.flatMap((m, i) =>
            m.page === handle.index ? [{ begin: m.begin, end: m.end, selected: i === current }] : [],
          ),
        );
      }
    }
    const on = views.current.onScreen;
    const m = matches[current];
    if (!scroll || !on || !m || on.doc !== doc || on.view.retired) return;
    const handle = on.layers.get(m.page);
    const box = handle?.ready ? handle.selectedBox() : null;
    if (box) {
      revealMatch.current = false;
      on.view.reveal(m.page, box.top, box.height);
    } else {
      // Its page isn't drawn: go there; the text layer scrolls to the match once it is (`onText`).
      revealMatch.current = true;
      on.view.goTo({ page: m.page + 1, offset: 0 });
    }
  }, []);

  // The search's highlights follow its matches; the view goes to the current
  // match only when the user asked (`reveal`), never on a silent re-run after an update.
  useEffect(
    () =>
      useSearch.subscribe((s, prev) => {
        if (s.matches === prev.matches && s.current === prev.current && s.doc === prev.doc && s.reveal === prev.reveal)
          return;
        paintMatches(s.reveal !== prev.reveal);
      }),
    [paintMatches],
  );

  // A new document: the previous pages stay on screen until the new pages at the
  // same position (and zoom) are painted. A Main Document starts where it was left.
  useEffect(() => {
    const v = views.current;
    const el = scroller.current;
    v.pending?.view.destroy();
    v.pending = null;
    if (!el || !shown || isReleased(shown) || loadedFor !== projectId) {
      v.onScreen?.view.destroy();
      v.onScreen = null;
      setView(null);
      documentChanged(null, 0);
      if (!shown && lostFocus.current) pane.current?.focus();
      lostFocus.current = false;
      return;
    }
    const previous = v.onScreen?.mainDocument === shown.mainDocument ? v.onScreen : null;
    if (!previous) {
      v.onScreen?.view.destroy();
      v.onScreen = null;
    }
    previous?.view.freeze();
    const stored = useViewerState.getState().viewers[shown.mainDocument];
    const zoom: Zoom = previous?.view.zoom ?? stored?.zoom ?? DEFAULT_ZOOM;
    const position = (): ViewPosition | null =>
      previous ? previous.view.position() : stored ? { page: stored.page, offset: stored.offset } : null;
    const layers = new Map<number, PageLayerHandle>();
    const syncLayers = new Map<number, SyncLayer>();
    const entry: { current: Shown | null } = { current: null };
    remembered.current = null;
    const onInternal = (target: LinkTarget) => {
      const s = entry.current;
      if (!s) return;
      const h = s.view.pageSize(target.index).height;
      const offset = target.y !== null && h > 0 ? Math.min(1, Math.max(0, (h - target.y) / h)) : 0;
      s.view.goTo({ page: target.index + 1, offset });
    };
    const view = new PdfView(el, shown.doc, shown.firstPage, {
      pageLabel: (n, count) =>
        labels.current.page.replace("{page}", () => String(n)).replace("{count}", () => String(count)),
      failed: shown.load.failed,
      hidden: previous !== null,
      zoom,
      rotation: previous?.view.rotation ?? rotation.current,
      position,
      onReveal: () => {
        if (!entry.current || v.pending !== entry.current) return;
        v.onScreen?.view.destroy();
        v.onScreen = v.pending;
        v.pending = null;
        // A forward result for this PDF that arrived while it was being drawn hidden: shown now.
        const h = useSync.getState().highlight;
        if (h && h.artifactId === shown.id && revealed.current !== `${h.artifactId}:${h.reveal}`) {
          paintSync(entry.current);
          revealSync(entry.current, h);
        }
      },
      onFirstPaint: () => {
        painted(shown);
        measureFirstPaint(shown.id);
      },
      onError: () => {
        if (!isReleased(shown)) readFailed(shown);
      },
      // Also called while the view is being built (before `view` is assigned).
      onView: (state) => {
        if (!entry.current || v.onScreen !== entry.current) return;
        setView(state);
        rememberViewer(shown.mainDocument, { ...state.position, zoom: state.zoom });
      },
      layers: (ctx) => {
        const handle = createPageLayers(ctx, {
          doc: shown.doc,
          linkLabel: (kind, target) =>
            kind === "external"
              ? labels.current.external.replace("{url}", () => target)
              : target
                ? labels.current.internal.replace("{page}", () => target)
                : labels.current.pending,
          onInternalLink: onInternal,
          onExternalLink: (url, from) => {
            linkFrom.current = from;
            setLink({ url, from });
          },
          onText: (h) => {
            const { matches, current } = useSearch.getState();
            const selected = matches[current];
            if (!revealMatch.current || !selected || selected.page !== h.index || v.onScreen?.view !== view) return;
            const box = h.selectedBox();
            if (box) {
              revealMatch.current = false;
              view.reveal(h.index, box.top, box.height);
            }
          },
        });
        layers.set(ctx.index, handle);
        // The page's matches, if a search of this document is open.
        const { matches, current, doc } = useSearch.getState();
        if (doc === shown.doc)
          handle.highlight(
            matches.flatMap((m, i) =>
              m.page === ctx.index ? [{ begin: m.begin, end: m.end, selected: i === current }] : [],
            ),
          );
        // The SyncTeX overlay, with the forward result if it has a box on this page.
        const sync = createSyncLayer(ctx.el);
        syncLayers.set(ctx.index, sync);
        if (!unitSupported(ctx.page.userUnit)) markUnitBlocked(shown.id);
        if (entry.current) paintSync(entry.current);
        return {
          dispose: () => {
            if (layers.get(ctx.index) === handle) layers.delete(ctx.index);
            if (syncLayers.get(ctx.index) === sync) syncLayers.delete(ctx.index);
            handle.dispose();
            sync.dispose();
          },
        };
      },
    });
    entry.current = { id: shown.id, view, doc: shown.doc, mainDocument: shown.mainDocument, layers, syncLayers };
    if (previous) v.pending = entry.current;
    else {
      v.onScreen = entry.current;
      setView({
        page: view.currentPage(),
        position: view.position(),
        scale: view.currentScale,
        zoom: view.zoom,
        count: view.count,
      });
      // A forward result that arrived while the pane was hidden is shown now.
      const h = useSync.getState().highlight;
      if (h && h.artifactId === shown.id && revealed.current !== `${h.artifactId}:${h.reveal}`)
        revealSync(entry.current, h);
    }
    // An update of the same Main Document runs an open search again silently (no scroll).
    documentChanged(shown.doc, view.currentPage() - 1, previous !== null);
  }, [shown, loadedFor, projectId, paintSync, revealSync]);

  const onScreen = () => views.current.onScreen?.view ?? null;

  // E2E only: a test installs `__LATEX_EDITOR_PDF_HOOK__` and gets the viewer rotation (no user
  // control, owner decision D2) and an exact zoom.
  useEffect(() => {
    const hook = testHook();
    if (!hook) return;
    hook.rotate = (degrees) => {
      rotation.current = degrees;
      views.current.onScreen?.view.setRotation(degrees);
    };
    hook.zoom = (zoom) => views.current.onScreen?.view.setZoom(zoom);
    return () => {
      delete hook.rotate;
      delete hook.zoom;
    };
  }, []);

  const setZoom = (zoom: Zoom) => onScreen()?.setZoom(zoom);
  const zoomBy = (dir: 1 | -1) => {
    const v = onScreen();
    if (v) v.setZoom(dir > 0 ? zoomIn(v.currentScale) : zoomOut(v.currentScale));
  };

  const openSearchBar = () => {
    if (!shown) return;
    if (!useSearch.getState().open) {
      const active = document.activeElement;
      searchReturn.current = active instanceof HTMLElement && pane.current?.contains(active) ? active : null;
      openSearch();
    } else {
      // Already open: the field takes the focus again.
      pane.current?.querySelector<HTMLInputElement>("search input")?.focus();
    }
  };
  const closeSearchBar = () => {
    closeSearch();
    const back = searchReturn.current;
    searchReturn.current = null;
    // Back where the search was opened from (the pages if that is gone).
    requestAnimationFrame(() => {
      if (back?.isConnected) back.focus();
      else scroller.current?.focus();
    });
  };

  const onPaneKey = (e: KeyboardEvent<HTMLElement>) => {
    // Escape closes the search from anywhere in the pane (the pages, the toolbar), not only its field.
    // (React events bubble out of the link dialog's portal: its own Escape is left to it.)
    const inDialog = e.target instanceof Element && e.target.closest('[role="dialog"]') !== null;
    // A toolbar tooltip's own Escape handler marks the event handled: the search still closes.
    if (e.key === "Escape" && useSearch.getState().open && !inDialog) {
      e.preventDefault();
      closeSearchBar();
      return;
    }
    if (!isMod(e) || (e.shiftKey && e.key.toLowerCase() === "f")) return;
    const key = e.key.toLowerCase();
    if (key === "f") {
      e.preventDefault();
      openSearchBar();
    } else if (key === "=" || key === "+") {
      e.preventDefault();
      zoomBy(1);
    } else if (key === "-" || key === "_") {
      e.preventDefault();
      zoomBy(-1);
    } else if (key === "0") {
      e.preventDefault();
      setZoom(1);
    }
  };

  /** Arrows, Page Up/Down, Home/End and Space scroll the pages (no trap: Tab still leaves). */
  const onPagesKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const el = scroller.current;
    if (!el || e.altKey || e.metaKey || e.ctrlKey) return;
    if (e.target !== el && (e.target as HTMLElement).getAttribute("role") === "link" && e.key === " ") return;
    const page = Math.max(LINE_STEP, el.clientHeight - LINE_STEP);
    let top: number | null = null;
    let left: number | null = null;
    switch (e.key) {
      case "ArrowDown":
        top = el.scrollTop + LINE_STEP;
        break;
      case "ArrowUp":
        top = el.scrollTop - LINE_STEP;
        break;
      case "ArrowRight":
        left = el.scrollLeft + LINE_STEP;
        break;
      case "ArrowLeft":
        left = el.scrollLeft - LINE_STEP;
        break;
      case "PageDown":
        top = el.scrollTop + page;
        break;
      case "PageUp":
        top = el.scrollTop - page;
        break;
      case " ":
        top = el.scrollTop + (e.shiftKey ? -page : page);
        break;
      case "Home":
        top = 0;
        break;
      case "End":
        top = el.scrollHeight;
        break;
      default:
        return;
    }
    e.preventDefault();
    if (top !== null) el.scrollTop = Math.max(0, top);
    if (left !== null) el.scrollLeft = Math.max(0, left);
  };

  const exportPdf = async () => {
    const pid = projectId;
    const id = lastGood?.id;
    if (!pid || !id) return;
    try {
      const out = await ipc.artifactExport(pid, id);
      if (out) setExported({ text: t("pdf.exported").replace("{path}", () => out.path), tone: "ok" });
    } catch (e) {
      const key = e instanceof IpcError ? e.appError.messageKey : "";
      setExported({ text: key ? errorText(key) : t("pdf.exportFailed"), tone: "error" });
    }
  };
  useEffect(() => {
    if (!exported) return;
    const timer = setTimeout(() => setExported(null), EXPORT_MESSAGE_MS);
    return () => clearTimeout(timer);
  }, [exported]);

  const openLink = async (url: ExternalUrl) => {
    setLink(null);
    try {
      // Exactly what the confirmation showed (the backend refuses anything not already normalized).
      await ipc.systemOpenUrl(url.href);
    } catch {
      setExported({ text: t("pdf.linkFailed"), tone: "error" });
    }
  };

  const time = (iso: string) => {
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? iso : d.toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
  };

  const messages = paneMessages({ lastGood, outcome, notice: checking ? null : notice, error });
  const pages = shown?.doc.numPages ?? 0;
  const buildable = canBuild() && !isBusy(buildStatus);
  const statusLines: { key: string; text: string }[] = [];
  if (opening) statusLines.push({ key: "opening", text: t("pdf.loading") });
  if (checking) statusLines.push({ key: "checking", text: t("pdf.checking") });

  const bannerOf = (b: Banner) => {
    switch (b.kind) {
      case "error":
        return {
          text: t(
            b.error === "tooLarge" ? "pdf.openTooLarge" : b.error === "invalid" ? "pdf.openInvalid" : "pdf.readFailed",
          ),
        };
      case "notice":
        return { text: t(b.notice === "tooLarge" ? "pdf.tooLarge" : "pdf.unreadable") };
      case "failed": {
        const build = b.buildId;
        return {
          text: t("pdf.failedBanner").replace("{time}", () => time(b.builtAt)),
          // Says where it goes: Problems, or the Build log when that is where the failure is explained.
          action: {
            label: t(failureTab(build) === "log" ? "pdf.viewLog" : "pdf.viewProblems"),
            run: () => showBuildFailure(build),
          },
        };
      }
      case "stale":
        return {
          text: t("pdf.staleBanner"),
          action: { label: t("pdf.build"), run: () => void requestBuild("manual"), disabled: !buildable },
        };
    }
  };
  const banner = messages.banner ? bannerOf(messages.banner) : null;
  const empty =
    !shown && !checking && !opening && messages.empty
      ? messages.empty === "noPdfYet"
        ? {
            text: t("pdf.noPdfYet"),
            action: { label: t("pdf.goToProblems"), run: () => showBuildFailure(null) },
          }
        : { text: t("pdf.empty") }
      : null;

  return (
    <section
      ref={pane}
      tabIndex={-1}
      aria-label={t("pdf.title")}
      onKeyDown={onPaneKey}
      className="flex h-full min-h-0 flex-col bg-muted outline-none"
    >
      <PdfToolbar
        page={shown && view ? view.page : 0}
        count={shown && view ? view.count : 0}
        scale={view?.scale ?? 1}
        zoom={view?.zoom ?? DEFAULT_ZOOM}
        onPage={(n) => onScreen()?.goTo({ page: n, offset: 0 })}
        onZoomIn={() => zoomBy(1)}
        onZoomOut={() => zoomBy(-1)}
        onFit={(mode) => setZoom(isFitMode(mode) ? mode : DEFAULT_ZOOM)}
        searchOpen={searchOpen}
        onSearch={() => (searchOpen ? closeSearchBar() : openSearchBar())}
        canExport={!!shown && !!lastGood && shown.id === lastGood.id}
        onExport={() => void exportPdf()}
        failed={messages.failedBadge}
        outOfDate={messages.outOfDate}
        onShowInPdf={(from) => void syncForward(from)}
        onGoToSource={goToSource}
        syncOff={syncOff ? SYNC_UNAVAILABLE_ID : null}
        forwardKeys={FORWARD_KEYS}
        forwardShortcut={FORWARD_SHORTCUT}
      />
      {searchOpen && shown && (
        <PdfSearchBar
          onQuery={(q) => {
            const v = onScreen();
            if (shown) void search(shown.doc, q, (v?.currentPage() ?? 1) - 1);
          }}
          onClose={closeSearchBar}
        />
      )}
      <SyncBar />
      {statusLines.length > 0 && (
        <div className="shrink-0 space-y-1 px-4 text-sm text-muted-foreground">
          {statusLines.map((m) => (
            <p key={m.key} className="py-2">
              {m.text}
            </p>
          ))}
        </div>
      )}
      <div aria-live="polite" className="shrink-0 text-sm">
        {banner && (
          <div
            data-banner={messages.banner?.kind}
            className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b bg-surface px-3 py-2 text-foreground"
          >
            <p className="min-w-0 flex-1">{banner.text}</p>
            {"action" in banner && banner.action && (
              <Button size="sm" variant="outline" disabled={banner.action.disabled} onClick={banner.action.run}>
                {banner.action.label}
              </Button>
            )}
          </div>
        )}
        {empty && (
          <div className="space-y-2 px-4 py-2 text-muted-foreground">
            <p>{empty.text}</p>
            {empty.action && (
              <Button size="sm" variant="outline" onClick={empty.action.run}>
                {empty.action.label}
              </Button>
            )}
          </div>
        )}
        {exported && (
          <p className={exported.tone === "error" ? "px-4 py-2 text-error" : "px-4 py-2 text-muted-foreground"}>
            {exported.text}
          </p>
        )}
        {isPainted && !error && (
          <p className="sr-only">
            {(pages === 1 ? t("pdf.readyOne") : t("pdf.ready")).replace("{count}", () => String(pages))}
          </p>
        )}
      </div>
      {shown && (
        <ContextMenu onOpenChange={(open) => open && setHasSelection(selectionInPages())}>
          <ContextMenuTrigger asChild>
            <div
              ref={setScroller}
              // biome-ignore lint/a11y/noNoninteractiveTabindex: a scrollable region must be reachable by keyboard (axe scrollable-region-focusable).
              tabIndex={0}
              role="document"
              aria-label={t("pdf.pages")}
              onKeyDown={onPagesKey}
              className="relative min-h-0 flex-1 overflow-auto [overflow-anchor:none] focus-visible:outline-2 focus-visible:outline-ring"
            />
          </ContextMenuTrigger>
          <ContextMenuContent
            aria-label={t("sync.pdfMenu")}
            onCloseAutoFocus={(e) => {
              // Back to the pages; an action chosen in the menu runs only now, once the menu (which keeps
              // the focus while it is open) is gone, so an inverse jump can move the focus to the editor.
              e.preventDefault();
              scroller.current?.focus();
              const run = menuAction.current;
              menuAction.current = null;
              run?.();
            }}
          >
            <ContextMenuItem disabled={!hasSelection} onSelect={() => document.execCommand("copy")}>
              {t("sync.copy")}
            </ContextMenuItem>
            <ContextMenuSeparator />
            <ContextMenuItem
              disabled={syncOff !== null}
              aria-describedby={syncOff ? SYNC_UNAVAILABLE_ID : undefined}
              onSelect={() => {
                menuAction.current = () => goToSource(scroller.current);
              }}
            >
              {t("sync.goToSource")}
            </ContextMenuItem>
            <ContextMenuItem
              disabled={syncOff !== null}
              aria-describedby={syncOff ? SYNC_UNAVAILABLE_ID : undefined}
              onSelect={() => void syncForward(scroller.current)}
            >
              {t("sync.showInPdf")}
              <ContextMenuShortcut>{FORWARD_SHORTCUT}</ContextMenuShortcut>
            </ContextMenuItem>
          </ContextMenuContent>
        </ContextMenu>
      )}
      <Dialog open={link !== null} onOpenChange={(o) => !o && setLink(null)}>
        <DialogContent
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            const from = linkFrom.current;
            if (from?.isConnected) from.focus();
            else scroller.current?.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("pdf.linkTitle")}</DialogTitle>
            <DialogDescription>{t("pdf.linkBody")}</DialogDescription>
          </DialogHeader>
          <p className="font-mono text-sm break-all text-foreground">{link?.url.href}</p>
          {link?.url.unicodeHost && <p className="text-sm text-muted-foreground">({link.url.unicodeHost})</p>}
          <DialogFooter>
            <Button variant="ghost" onClick={() => setLink(null)}>
              {t("common.cancel")}
            </Button>
            <Button onClick={() => link && void openLink(link.url)}>{t("pdf.linkOpen")}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </section>
  );
}
