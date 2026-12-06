// The Problems tab of the bottom panel (M3-05; brief §2: counters, filters,
// navigation, selectable text). LSP diagnostics only for now; Build
// diagnostics (M4-04) join this list with their own source.
import { CircleAlert, CircleX, Info, Lightbulb, TriangleAlert } from "lucide-react";
import { useMemo, useRef } from "react";
import { create } from "zustand";
import { useT } from "@/shared/i18n/i18n";
import type { MessageKey } from "@/shared/i18n/messages";
import { cn } from "@/shared/lib/utils";
import { Input } from "@/shared/ui/input";
import { currentOffset } from "./lspDiagnostics";
import { revealPosition } from "./reveal";
import { countBySeverity, type Diagnostic, type Severity, sortedDiagnostics, useDiagnostics } from "./store";

type Shown = "error" | "warning" | "info";
interface ProblemsUi {
  hidden: Set<Shown>;
  query: string;
  selected: string | null;
  toggle(s: Shown): void;
  setQuery(q: string): void;
  select(id: string | null): void;
}
/** Filters survive switching bottom panel tabs. */
export const useProblemsUi = create<ProblemsUi>((set) => ({
  hidden: new Set(),
  query: "",
  selected: null,
  toggle: (s) =>
    set((st) => {
      const hidden = new Set(st.hidden);
      if (!hidden.delete(s)) hidden.add(s);
      return { hidden };
    }),
  setQuery: (query) => set({ query }),
  select: (selected) => set({ selected }),
}));

const group = (s: Severity): Shown => (s === "hint" ? "info" : s);

const ICON: Record<Severity, typeof CircleX> = {
  error: CircleX,
  warning: TriangleAlert,
  info: Info,
  hint: Lightbulb,
};
const TONE: Record<Severity, string> = {
  error: "text-error",
  warning: "text-warning",
  info: "text-muted-foreground",
  hint: "text-muted-foreground",
};
const SEVERITY_KEY: Record<Severity, MessageKey> = {
  error: "problems.severity.error",
  warning: "problems.severity.warning",
  info: "problems.severity.info",
  hint: "problems.severity.hint",
};

const fill = (s: string, vars: Record<string, string | number>) =>
  Object.entries(vars).reduce((acc, [k, v]) => acc.replaceAll(`{${k}}`, String(v)), s);
const baseName = (p: string) => p.slice(p.lastIndexOf("/") + 1);
const dirName = (p: string) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");

/** Jumps to a diagnostic: opens its file (shown, hidden or closed) at the position, mapped across later edits. */
export function revealDiagnostic(d: Diagnostic): Promise<boolean> {
  const loc = d.location;
  if (!loc) return Promise.resolve(false);
  return revealPosition(loc.path, (doc) => currentOffset(loc.path, doc, loc.range.start));
}

/** Total next to the tab's title, with an accessible description. */
export function ProblemsCount() {
  const t = useT();
  const files = useDiagnostics((s) => s.files);
  const c = countBySeverity(Object.values(files).flatMap((f) => f.items));
  const total = c.error + c.warning + c.info;
  if (total === 0) return null;
  return (
    <span className="ml-1 rounded-full bg-muted px-1.5 text-xs tabular-nums">
      <span aria-hidden>{total}</span>
      <span className="sr-only">{fill(t("problems.countLabel"), { total, errors: c.error, warnings: c.warning })}</span>
    </span>
  );
}

export function ProblemsPanel() {
  const t = useT();
  const files = useDiagnostics((s) => s.files);
  const { hidden, query, selected, toggle, setQuery, select } = useProblemsUi();
  const list = useRef<HTMLDivElement>(null);
  const all = useMemo(() => sortedDiagnostics(files), [files]);
  const counts = countBySeverity(all);
  const q = query.trim().toLowerCase();
  const visible = all.filter(
    (d) =>
      !hidden.has(group(d.severity)) &&
      (!q || d.message.toLowerCase().includes(q) || (d.location?.path.toLowerCase().includes(q) ?? false)),
  );
  const groups = new Map<string, Diagnostic[]>();
  for (const d of visible) {
    const key = d.location?.path ?? "";
    groups.set(key, [...(groups.get(key) ?? []), d]);
  }
  const focusedId = visible.some((d) => d.id === selected) ? selected : (visible[0]?.id ?? null);
  const anyStale = all.some((d) => d.stale);

  const focusRow = (id: string) => {
    select(id);
    list.current?.querySelector<HTMLElement>(`[data-id="${id}"]`)?.focus();
  };

  function onKeyDown(e: React.KeyboardEvent, d: Diagnostic, index: number) {
    const move = (i: number) => {
      const next = visible[Math.max(0, Math.min(visible.length - 1, i))];
      if (next) focusRow(next.id);
    };
    switch (e.key) {
      case "ArrowDown":
        move(index + 1);
        break;
      case "ArrowUp":
        move(index - 1);
        break;
      case "Home":
        move(0);
        break;
      case "End":
        move(visible.length - 1);
        break;
      case "Enter":
      case " ":
        select(d.id);
        void revealDiagnostic(d);
        break;
      default:
        return;
    }
    e.preventDefault();
  }

  const filters: { key: Shown; label: MessageKey; count: number }[] = [
    { key: "error", label: "problems.filter.errors", count: counts.error },
    { key: "warning", label: "problems.filter.warnings", count: counts.warning },
    { key: "info", label: "problems.filter.info", count: counts.info },
  ];

  let index = -1;
  return (
    <div className="flex h-full min-h-0 flex-col text-sm">
      <fieldset className="flex min-w-0 flex-wrap items-center gap-1 px-2 py-1">
        <legend className="sr-only">{t("problems.filters")}</legend>
        {filters.map((f) => {
          const Icon = ICON[f.key];
          return (
            <button
              key={f.key}
              type="button"
              aria-pressed={!hidden.has(f.key)}
              onClick={() => toggle(f.key)}
              className={cn(
                "inline-flex h-7 items-center gap-1 rounded-md border px-2 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring",
                hidden.has(f.key) ? "text-muted-foreground line-through" : "bg-muted",
              )}
            >
              <Icon className={cn("size-3.5", TONE[f.key])} aria-hidden />
              {fill(t(f.label), { count: f.count })}
            </button>
          );
        })}
        <Input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          aria-label={t("problems.search")}
          placeholder={t("problems.search")}
          className="ml-auto h-7 w-48 text-xs md:text-xs"
        />
      </fieldset>
      {anyStale && (
        <p role="status" className="flex items-center gap-1.5 px-3 pb-1 text-xs text-muted-foreground">
          <CircleAlert className="size-3.5" aria-hidden />
          {t("problems.staleNotice")}
        </p>
      )}
      {all.length === 0 ? (
        <p className="p-4 text-muted-foreground">{t("bottom.problemsEmpty")}</p>
      ) : visible.length === 0 ? (
        <p className="p-4 text-muted-foreground">{t("problems.noMatch")}</p>
      ) : (
        <div
          ref={list}
          role="listbox"
          aria-label={t("bottom.problems")}
          className="min-h-0 flex-1 overflow-auto pb-2 select-text"
        >
          {[...groups].map(([path, items], g) => {
            const stale = items.some((d) => d.stale);
            const headerId = `problems-group-${g}`;
            return (
              // biome-ignore lint/a11y/useSemanticElements: a group of options in a listbox (WAI-ARIA), not a form fieldset.
              <div key={path} role="group" aria-labelledby={headerId}>
                <div
                  id={headerId}
                  role="presentation"
                  className="flex h-7 items-center gap-1.5 px-3 text-xs font-semibold"
                  title={path}
                >
                  <span>{baseName(path)}</span>
                  {dirName(path) && <span className="font-normal text-muted-foreground">{dirName(path)}</span>}
                  <span className="font-normal text-muted-foreground tabular-nums">({items.length})</span>
                  {stale && (
                    <span className="rounded border border-dashed px-1 font-normal text-muted-foreground">
                      {t("problems.stale")}
                    </span>
                  )}
                </div>
                {items.map((d) => {
                  index += 1;
                  const i = index;
                  const Icon = ICON[d.severity];
                  const start = d.location?.range.start;
                  const where = start
                    ? fill(t("problems.location"), { line: start.line + 1, col: start.character + 1 })
                    : "";
                  const stale = d.stale ? ` (${t("problems.stale")})` : "";
                  const label = `${t(SEVERITY_KEY[d.severity])}: ${d.message}${stale}${where ? `, ${where}` : ""}`;
                  return (
                    <div
                      key={d.id}
                      data-id={d.id}
                      role="option"
                      aria-label={label}
                      aria-selected={selected === d.id}
                      tabIndex={focusedId === d.id ? 0 : -1}
                      onClick={() => {
                        select(d.id);
                        void revealDiagnostic(d);
                      }}
                      onKeyDown={(e) => onKeyDown(e, d, i)}
                      className={cn(
                        "flex min-h-7 cursor-default items-start gap-2 py-1 pr-3 pl-7 outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
                        selected === d.id && "bg-muted",
                        d.stale && "text-muted-foreground",
                      )}
                    >
                      <Icon className={cn("mt-0.5 size-3.5 shrink-0", TONE[d.severity])} aria-hidden />
                      <span className="min-w-0 flex-1 break-words">{d.message}</span>
                      {where && <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{where}</span>}
                    </div>
                  );
                })}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
