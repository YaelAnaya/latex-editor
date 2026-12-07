import { ChevronDown, ChevronUp, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { useT } from "@/shared/i18n/i18n";
import { IconButton } from "@/shared/ui/icon-button";
import { step, useSearch } from "./searchStore";

/** Searching more pages than this shows the progress. */
const PROGRESS_FROM = 20;

/**
 * The PDF search bar (M5-02): the query (searched as it is typed, after a
 * short pause), "k of n" in a polite live region ("1000+" past the cap),
 * Enter / Shift+Enter for the next / previous match, Escape closes it.
 */
export function PdfSearchBar({ onQuery, onClose }: { onQuery(query: string): void; onClose(): void }) {
  const t = useT();
  const input = useRef<HTMLInputElement>(null);
  const { query, matches, current, capped, running, done, total } = useSearch();
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useEffect(() => {
    input.current?.focus();
    input.current?.select();
    return () => clearTimeout(timer.current);
  }, []);

  const n = `${matches.length}${capped ? "+" : ""}`;
  let count = "";
  if (query.trim()) {
    if (matches.length > 0 && current >= 0)
      count = t("pdf.searchCount")
        .replace("{current}", () => String(current + 1))
        .replace("{total}", () => n);
    else if (matches.length > 0) count = t("pdf.searchFound").replace("{total}", () => n);
    else if (!running) count = t("pdf.searchNone");
  }
  // Announced once the search is done (and on each move after it), not at every page searched.
  const announced = running ? "" : count;
  const progress =
    running && total > PROGRESS_FROM
      ? t("pdf.searchProgress")
          .replace("{done}", () => String(done))
          .replace("{total}", () => String(total))
      : "";

  return (
    <search
      aria-label={t("pdf.searchLabel")}
      className="flex shrink-0 flex-wrap items-center gap-1 border-b bg-surface px-2 py-1 text-xs"
    >
      <input
        ref={input}
        type="search"
        aria-label={t("pdf.searchLabel")}
        placeholder={t("pdf.searchPlaceholder")}
        defaultValue={query}
        onChange={(e) => {
          const q = e.target.value;
          clearTimeout(timer.current);
          timer.current = setTimeout(() => onQuery(q), 200);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            const q = e.currentTarget.value;
            // A query not searched yet is searched first; then Enter moves on.
            if (q !== useSearch.getState().query) {
              clearTimeout(timer.current);
              onQuery(q);
            } else step(e.shiftKey ? -1 : 1);
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onClose();
          }
        }}
        className="h-7 min-w-0 flex-1 rounded border bg-background px-2 text-foreground outline-none focus-visible:outline-2 focus-visible:outline-ring"
      />
      <span data-search-count="" className="min-w-16 text-muted-foreground tabular-nums">
        {count}
      </span>
      <span aria-live="polite" className="sr-only">
        {announced}
      </span>
      <IconButton label={t("pdf.searchPrev")} disabled={matches.length === 0} onClick={() => step(-1)}>
        <ChevronUp aria-hidden />
      </IconButton>
      <IconButton label={t("pdf.searchNext")} disabled={matches.length === 0} onClick={() => step(1)}>
        <ChevronDown aria-hidden />
      </IconButton>
      <IconButton label={t("pdf.searchClose")} onClick={onClose}>
        <X aria-hidden />
      </IconButton>
      {progress && <span className="w-full text-muted-foreground">{progress}</span>}
    </search>
  );
}
