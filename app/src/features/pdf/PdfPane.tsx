import { useCallback, useEffect, useRef } from "react";
import { useLocale, useT } from "@/shared/i18n/i18n";
import { candidateMark, useArtifacts } from "./artifactStore";
import { attachPane, isReleased, painted, readFailed, useDocuments } from "./documents";
import { PdfView } from "./PdfView";

/** NFR-03: from a candidate's arrival to its first page painted on screen (read in the WebView console). */
export const FIRST_PAINT_MEASURE = "pdf-first-paint";

function measureFirstPaint(id: string) {
  try {
    if (performance.getEntriesByName(candidateMark(id)).length === 0) return;
    performance.measure(FIRST_PAINT_MEASURE, { start: candidateMark(id), detail: { artifactId: id } });
    performance.clearMarks(candidateMark(id));
  } catch {
    // No User Timing (tests): nothing to measure.
  }
}

/**
 * The PDF pane (M5-01): the active Main Document's Last Good Artifact,
 * rendered by `PdfView` from the document the manager holds (`documents.ts`).
 * Mounted only while the pane is visible; unmounting releases the document.
 * Its states (APP_FLOW §8): empty, loading, ready, could not open. The ready
 * message and the problems reach a polite live region; "opening" doesn't,
 * so an automatic Build after each save isn't announced twice. Toolbar,
 * zoom, search and the stale/failed banners are M5-02.
 */
export function PdfPane() {
  const t = useT();
  const locale = useLocale();
  const lastGood = useArtifacts((s) => s.status?.lastGood ?? null);
  const checking = useArtifacts((s) => s.checking);
  const notice = useArtifacts((s) => s.notice);
  const shown = useDocuments((s) => s.shown);
  const opening = useDocuments((s) => s.opening);
  const error = useDocuments((s) => s.error);
  const isPainted = useDocuments((s) => s.shown !== null && s.painted === s.shown.id);
  const pane = useRef<HTMLElement>(null);
  const scroller = useRef<HTMLDivElement | null>(null);
  /** The pages had the focus when they went away (Main Document switch): it moves to the pane. */
  const lostFocus = useRef(false);
  /** The view on screen, and the one replacing it while its first page isn't painted yet. */
  const views = useRef<{ onScreen: PdfView | null; pending: PdfView | null }>({ onScreen: null, pending: null });
  // Read when the pages are created; a language switch applies to the next document.
  const pageText = useRef(t("pdf.page"));
  pageText.current = t("pdf.page");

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
      v.pending?.destroy();
      v.onScreen?.destroy();
      v.pending = null;
      v.onScreen = null;
      detach();
    };
  }, []);

  // A new document starts at the top (keeping the position across updates is M5-02). The
  // previous pages stay on screen until the new first page is painted: no blank flash.
  useEffect(() => {
    const v = views.current;
    const el = scroller.current;
    v.pending?.destroy();
    v.pending = null;
    if (!el || !shown || isReleased(shown)) {
      v.onScreen?.destroy();
      v.onScreen = null;
      if (!shown && lostFocus.current) pane.current?.focus();
      lostFocus.current = false;
      return;
    }
    const previous = v.onScreen;
    previous?.freeze();
    const view = new PdfView(el, shown.doc, shown.firstPage, {
      pageLabel: (n, count) => pageText.current.replace("{page}", String(n)).replace("{count}", String(count)),
      failed: shown.load.failed,
      hidden: previous !== null,
      onReveal: () => {
        if (v.pending !== view) return;
        v.onScreen?.destroy();
        v.onScreen = view;
        v.pending = null;
      },
      onFirstPaint: () => {
        painted(shown);
        measureFirstPaint(shown.id);
      },
      onError: () => {
        if (!isReleased(shown)) readFailed(shown);
      },
    });
    if (previous) v.pending = view;
    else v.onScreen = view;
  }, [shown]);

  const time = (iso: string) => {
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? iso : d.toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
  };
  const pages = shown?.doc.numPages ?? 0;
  const status: { key: string; text: string }[] = [];
  if (!lastGood && !shown && !checking && !opening) status.push({ key: "empty", text: t("pdf.empty") });
  if (opening) status.push({ key: "opening", text: t("pdf.loading") });
  if (checking) status.push({ key: "checking", text: t("pdf.checking") });
  const announced: { key: string; text: string; visible: boolean }[] = [];
  if (!checking && notice) {
    announced.push({ key: notice, text: t(notice === "tooLarge" ? "pdf.tooLarge" : "pdf.unreadable"), visible: true });
  }
  if (error) {
    const key = error === "tooLarge" ? "pdf.openTooLarge" : error === "invalid" ? "pdf.openInvalid" : "pdf.readFailed";
    announced.push({ key: "error", text: t(key), visible: true });
  }
  if (isPainted && !error) {
    announced.push({
      key: "ready",
      text: (pages === 1 ? t("pdf.readyOne") : t("pdf.ready")).replace("{count}", String(pages)),
      visible: false,
    });
  }

  return (
    <section
      ref={pane}
      tabIndex={-1}
      aria-label={t("pdf.title")}
      className="flex h-full min-h-0 flex-col bg-muted outline-none"
    >
      <div className="flex h-9 shrink-0 items-center gap-2 border-b bg-surface px-2 text-xs text-muted-foreground">
        <span>{t("pdf.title")}</span>
        {lastGood && <span className="truncate">{t("pdf.lastGood").replace("{time}", time(lastGood.builtAt))}</span>}
      </div>
      {status.length > 0 && (
        <div className="shrink-0 space-y-1 px-4 text-sm text-muted-foreground">
          {status.map((m) => (
            <p key={m.key} className="py-2">
              {m.text}
            </p>
          ))}
        </div>
      )}
      <div aria-live="polite" className="shrink-0 space-y-1 px-4 text-sm text-muted-foreground empty:hidden">
        {announced.map((m) => (
          <p key={m.key} className={m.visible ? "py-2" : "sr-only"}>
            {m.text}
          </p>
        ))}
      </div>
      {shown && (
        <div
          ref={setScroller}
          // biome-ignore lint/a11y/noNoninteractiveTabindex: a scrollable region must be reachable by keyboard (axe scrollable-region-focusable).
          tabIndex={0}
          role="document"
          aria-label={t("pdf.pages")}
          className="relative min-h-0 flex-1 overflow-auto [overflow-anchor:none] focus-visible:outline-2 focus-visible:outline-ring"
        />
      )}
    </section>
  );
}
