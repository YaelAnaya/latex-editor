import {
  ChevronDown,
  ChevronUp,
  Download,
  FileCode,
  LocateFixed,
  MoveHorizontal,
  RectangleVertical,
  Search,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { type ComponentProps, type KeyboardEvent, useEffect, useRef, useState } from "react";
import { useT } from "@/shared/i18n/i18n";
import { IconButton } from "@/shared/ui/icon-button";
import { parsePageField, type Zoom, zoomPercent } from "./zoom";

export interface PdfToolbarProps {
  /** The page in view (one-based) and the page count; 0 pages: no document. */
  page: number;
  count: number;
  scale: number;
  zoom: Zoom;
  onPage(page: number): void;
  onZoomIn(): void;
  onZoomOut(): void;
  onFit(mode: "fitWidth" | "fitPage"): void;
  searchOpen: boolean;
  onSearch(): void;
  canExport: boolean;
  onExport(): void;
  failed: boolean;
  outOfDate: boolean;
  /**
   * SyncTeX (M5-04): forward from the editor's cursor and inverse from the
   * start of the PDF's text selection. `syncOff` names the element that says
   * why they are unavailable (`aria-describedby`), when they are.
   */
  onShowInPdf(from: HTMLElement): void;
  onGoToSource(from: HTMLElement): void;
  syncOff: string | null;
  /** `aria-keyshortcuts` of the forward action. */
  forwardKeys: string;
  /** The same, as shown in its tooltip. */
  forwardShortcut: string;
}

/**
 * A toolbar button that can be unavailable without losing the focus: it is
 * `aria-disabled` (announced, dimmed, its activation ignored) rather than
 * `disabled`, so pressing Next page on the last page or Zoom in at 400 %
 * keeps the focus where it is and the roving order stays the same.
 */
function Tool({
  off,
  onClick,
  className,
  ...props
}: { off: boolean; onClick(): void } & Omit<ComponentProps<typeof IconButton>, "onClick" | "disabled">) {
  return (
    <IconButton
      {...props}
      aria-disabled={off || undefined}
      className={`size-8 aria-disabled:cursor-default aria-disabled:opacity-50 ${className ?? ""}`}
      onClick={() => {
        if (!off) onClick();
      }}
    />
  );
}

/** The toolbar's focusable items, in order (the roving tabindex moves among them). */
const items = (bar: HTMLElement) =>
  [...bar.querySelectorAll<HTMLElement>("[data-roving]")].filter((el) => !(el as HTMLButtonElement).disabled);

/**
 * The PDF toolbar (UX brief §2, M5-02): page field "n / N" (Enter jumps,
 * clamped to 1..N), previous/next page, zoom out/in with the current value,
 * fit width, fit page, search, export, and the "Build failed" / "Out of date"
 * badges. A WAI-ARIA toolbar: one Tab stop, the arrow keys (and Home/End)
 * move between its controls; inside the page field the arrows move the caret
 * until it reaches an edge.
 */
export function PdfToolbar(p: PdfToolbarProps) {
  const t = useT();
  const bar = useRef<HTMLDivElement>(null);
  const [active, setActive] = useState(0);
  const [field, setField] = useState(String(p.page || ""));
  const editing = useRef(false);
  const none = p.count === 0;

  // The field follows the view unless the user is typing in it.
  useEffect(() => {
    if (!editing.current) setField(p.count ? String(p.page) : "");
  }, [p.page, p.count]);

  // Exactly one item is tabbable: the last one used (the first one if it went away).
  useEffect(() => {
    const el = bar.current;
    if (!el) return;
    const list = items(el);
    const tabbable = list[Math.min(active, list.length - 1)];
    // Disabled controls too: none of them is a Tab stop of its own.
    for (const item of el.querySelectorAll<HTMLElement>("[data-roving]")) item.tabIndex = item === tabbable ? 0 : -1;
  });

  const move = (e: KeyboardEvent<HTMLDivElement>) => {
    const el = bar.current;
    if (!el) return;
    const list = items(el);
    const at = list.indexOf(document.activeElement as HTMLElement);
    if (at < 0) return;
    const target = e.target as HTMLElement;
    if (target instanceof HTMLInputElement) {
      // The caret moves inside the field; past its edge, the focus moves on.
      const { selectionStart: s, selectionEnd: end, value } = target;
      if (e.key === "ArrowLeft" && !(s === 0 && end === 0)) return;
      if (e.key === "ArrowRight" && !(s === value.length && end === value.length)) return;
      if (e.key === "Home" || e.key === "End") return;
    }
    let next = at;
    if (e.key === "ArrowRight") next = (at + 1) % list.length;
    else if (e.key === "ArrowLeft") next = (at - 1 + list.length) % list.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = list.length - 1;
    else return;
    e.preventDefault();
    setActive(next);
    list[next]?.focus();
  };

  const remember = (e: React.FocusEvent<HTMLDivElement>) => {
    const el = bar.current;
    if (!el) return;
    const i = items(el).indexOf(e.target as HTMLElement);
    if (i >= 0) setActive(i);
  };

  // The input's own value: an Enter right after typing comes before React re-renders with it.
  const jump = (text: string) => {
    const n = parsePageField(text, p.count);
    editing.current = false;
    if (n === null) setField(p.count ? String(p.page) : "");
    else {
      setField(String(n));
      p.onPage(n);
    }
  };

  const percent = zoomPercent(p.scale);
  return (
    <div
      ref={bar}
      role="toolbar"
      aria-label={t("pdf.toolbar")}
      onKeyDown={move}
      onFocus={remember}
      className="flex min-h-9 shrink-0 flex-wrap items-center gap-x-1 border-b bg-surface px-1 text-xs text-muted-foreground"
    >
      <Tool data-roving="" label={t("pdf.prevPage")} off={none || p.page <= 1} onClick={() => p.onPage(p.page - 1)}>
        <ChevronUp aria-hidden />
      </Tool>
      <span className="flex items-center gap-1 tabular-nums">
        <input
          data-roving=""
          type="text"
          inputMode="numeric"
          aria-label={t("pdf.pageField").replace("{count}", () => String(p.count))}
          aria-disabled={none || undefined}
          readOnly={none}
          value={field}
          size={Math.max(2, String(p.count).length)}
          // `input` too: React skips `onChange` when the typed text equals the shown one,
          // and the field must stop following the view as soon as the user types.
          onInput={() => {
            editing.current = true;
          }}
          onChange={(e) => {
            editing.current = true;
            setField(e.target.value);
          }}
          // While it has the focus the field is the user's: a late report of the view
          // (a scroll still settling) never replaces what they are about to type.
          onFocus={(e) => {
            editing.current = true;
            e.target.select();
          }}
          onBlur={() => {
            editing.current = false;
            setField(p.count ? String(p.page) : "");
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              jump(e.currentTarget.value);
            } else if (e.key === "Escape" && editing.current) {
              e.preventDefault();
              e.stopPropagation();
              editing.current = false;
              setField(String(p.page));
            }
          }}
          className="h-7 rounded border bg-background px-1 text-center text-foreground outline-none focus-visible:outline-2 focus-visible:outline-ring"
        />
        <span aria-hidden>/ {p.count || "–"}</span>
      </span>
      <Tool
        data-roving=""
        label={t("pdf.nextPage")}
        off={none || p.page >= p.count}
        onClick={() => p.onPage(p.page + 1)}
      >
        <ChevronDown aria-hidden />
      </Tool>
      <span className="mx-1 h-5 w-px bg-border" aria-hidden />
      <Tool data-roving="" label={t("pdf.zoomOut")} off={none || p.scale <= 0.25} onClick={p.onZoomOut}>
        <ZoomOut aria-hidden />
      </Tool>
      <span className="min-w-11 text-center tabular-nums">{none ? "" : percent}</span>
      <Tool data-roving="" label={t("pdf.zoomIn")} off={none || p.scale >= 4} onClick={p.onZoomIn}>
        <ZoomIn aria-hidden />
      </Tool>
      <Tool
        data-roving=""
        label={t("pdf.fitWidth")}
        aria-pressed={p.zoom === "fitWidth"}
        off={none}
        onClick={() => p.onFit("fitWidth")}
      >
        <MoveHorizontal aria-hidden />
      </Tool>
      <Tool
        data-roving=""
        label={t("pdf.fitPage")}
        aria-pressed={p.zoom === "fitPage"}
        off={none}
        onClick={() => p.onFit("fitPage")}
      >
        <RectangleVertical aria-hidden />
      </Tool>
      <span className="mx-1 h-5 w-px bg-border" aria-hidden />
      <Tool data-roving="" label={t("pdf.search")} aria-pressed={p.searchOpen} off={none} onClick={p.onSearch}>
        <Search aria-hidden />
      </Tool>
      <Tool data-roving="" label={t("pdf.export")} off={!p.canExport} onClick={p.onExport}>
        <Download aria-hidden />
      </Tool>
      <span className="mx-1 h-5 w-px bg-border" aria-hidden />
      <Tool
        data-roving=""
        label={t("sync.showInPdf")}
        aria-keyshortcuts={p.forwardKeys}
        shortcut={p.forwardShortcut}
        aria-describedby={p.syncOff ?? undefined}
        off={none || p.syncOff !== null}
        onClick={() => p.onShowInPdf(document.activeElement as HTMLElement)}
      >
        <LocateFixed aria-hidden />
      </Tool>
      <Tool
        data-roving=""
        label={t("sync.goToSource")}
        aria-describedby={p.syncOff ?? undefined}
        off={none || p.syncOff !== null}
        onClick={() => p.onGoToSource(document.activeElement as HTMLElement)}
      >
        <FileCode aria-hidden />
      </Tool>
      {(p.failed || p.outOfDate) && (
        <span className="ml-auto flex items-center gap-1 pr-1">
          {p.failed && (
            <span className="rounded bg-error/10 px-1.5 py-0.5 font-medium text-error">{t("pdf.buildFailed")}</span>
          )}
          {p.outOfDate && (
            <span className="rounded bg-warning/10 px-1.5 py-0.5 font-medium text-warning">{t("pdf.outOfDate")}</span>
          )}
        </span>
      )}
    </div>
  );
}
