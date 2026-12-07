import { type KeyboardEvent, useCallback, useEffect, useRef, useState } from "react";
import { canBuild, isBusy, requestBuild, useBuild } from "@/features/build/buildStore";
import { failureTab, showBuildFailure } from "@/features/diagnostics/buildDiagnostics";
import { useErrorText, useLocale, useT } from "@/shared/i18n/i18n";
import { IpcError, ipc } from "@/shared/ipc";
import type { ExternalUrl } from "@/shared/lib/externalUrl";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { candidateMark, useArtifacts } from "./artifactStore";
import { type Banner, paneMessages } from "./banner";
import { attachPane, isReleased, painted, readFailed, useDocuments } from "./documents";
import type { ViewPosition } from "./layout";
import { useBuildOutcomes } from "./outcomes";
import { PdfSearchBar } from "./PdfSearchBar";
import { PdfToolbar } from "./PdfToolbar";
import { PdfView, type ViewState } from "./PdfView";
import { createPageLayers, type LinkTarget, type PageLayerHandle } from "./pageLayers";
import type { PdfDocument } from "./pdfjs";
import { closeSearch, documentChanged, openSearch, search, useSearch } from "./searchStore";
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
  view: PdfView;
  doc: PdfDocument;
  mainDocument: string;
  layers: Map<number, PageLayerHandle>;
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
 * twice.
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

  // A ref callback runs before React removes the element, while it still holds the focus.
  const setScroller = useCallback((el: HTMLDivElement | null) => {
    const old = scroller.current;
    if (!el && old?.contains(document.activeElement)) lostFocus.current = true;
    scroller.current = el;
  }, []);

  useEffect(() => {
    const detach = attachPane();
    const v = views.current;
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
    const entry: { current: Shown | null } = { current: null };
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
      position,
      onReveal: () => {
        if (!entry.current || v.pending !== entry.current) return;
        v.onScreen?.view.destroy();
        v.onScreen = v.pending;
        v.pending = null;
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
        return {
          dispose: () => {
            if (layers.get(ctx.index) === handle) layers.delete(ctx.index);
            handle.dispose();
          },
        };
      },
    });
    entry.current = { view, doc: shown.doc, mainDocument: shown.mainDocument, layers };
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
    }
    // An update of the same Main Document runs an open search again silently (no scroll).
    documentChanged(shown.doc, view.currentPage() - 1, previous !== null);
  }, [shown, loadedFor, projectId]);

  const onScreen = () => views.current.onScreen?.view ?? null;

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
      {statusLines.length > 0 && (
        <div className="shrink-0 space-y-1 px-4 text-sm text-muted-foreground">
          {statusLines.map((m) => (
            <p key={m.key} className="py-2">
              {m.text}
            </p>
          ))}
        </div>
      )}
      <div aria-live="polite" className="shrink-0 text-sm empty:hidden">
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
        <div
          ref={setScroller}
          // biome-ignore lint/a11y/noNoninteractiveTabindex: a scrollable region must be reachable by keyboard (axe scrollable-region-focusable).
          tabIndex={0}
          role="document"
          aria-label={t("pdf.pages")}
          onKeyDown={onPagesKey}
          className="relative min-h-0 flex-1 overflow-auto [overflow-anchor:none] focus-visible:outline-2 focus-visible:outline-ring"
        />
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
