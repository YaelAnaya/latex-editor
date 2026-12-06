// The References tab of the bottom panel (M3-04): results grouped by file in a
// listbox with a roving active option. ↑/↓/Home/End move, Enter jumps (and
// records the jump in the history), Escape returns to the editor. Locations
// outside the Project are listed as plain paths and can't be opened.
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useT } from "@/shared/i18n/i18n";
import { cn } from "@/shared/lib/utils";
import { navigateTo, notify, paneView } from "./navigation";
import { type Reference, useReferences } from "./references";

interface Group {
  key: string;
  label: string;
  external: boolean;
  items: { ref: Reference; index: number }[];
}

function groupsOf(items: Reference[]): Group[] {
  const groups: Group[] = [];
  items.forEach((ref, index) => {
    const key = ref.path ?? `external:${ref.uri}`;
    let g = groups.at(-1);
    if (!g || g.key !== key) {
      g = { key, label: ref.display, external: ref.path === null, items: [] };
      groups.push(g);
    }
    g.items.push({ ref, index });
  });
  return groups;
}

function open(ref: Reference) {
  if (ref.path === null) notify({ key: "nav.externalReference", path: ref.display });
  else void navigateTo(ref.path, { line: ref.line, character: ref.character });
}

/** The line with the reference highlighted, leading indentation dropped. */
function LineText({ item: ref }: { item: Reference }) {
  const t = useT();
  if (ref.text === null) return <span className="text-muted-foreground italic">{t("refs.noText")}</span>;
  const indent = ref.text.length - ref.text.trimStart().length;
  const from = Math.max(ref.from, indent);
  const to = Math.max(ref.to, from);
  return (
    <span className="truncate whitespace-pre">
      {ref.text.slice(indent, from)}
      <mark className="rounded-sm bg-[var(--code-selection)] text-foreground">{ref.text.slice(from, to)}</mark>
      {ref.text.slice(to)}
    </span>
  );
}

export function ReferencesPanel() {
  const t = useT();
  const { status, symbol, items, focusPending } = useReferences();
  const [active, setActive] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const id = useId();
  const groups = useMemo(() => groupsOf(items), [items]);
  const optionId = (i: number) => `${id}-ref-${i}`;

  // biome-ignore lint/correctness/useExhaustiveDependencies: a new result set starts at its first entry.
  useEffect(() => setActive(0), [items]);

  // A search moves the focus to its results (keyboard flow); none keeps it in the editor.
  useEffect(() => {
    if (!focusPending || status === "loading") return;
    useReferences.setState({ focusPending: false });
    if (status === "done" && items.length > 0) list.current?.focus();
  }, [focusPending, status, items]);

  useEffect(() => {
    document.getElementById(optionId(active))?.scrollIntoView({ block: "nearest" });
  });

  const files = new Set(items.map((r) => r.path ?? r.uri)).size;
  const summary =
    status === "loading"
      ? t("refs.loading")
      : status === "error"
        ? t("refs.failed")
        : status === "unsupported"
          ? t("nav.unsupported")
          : status === "done" && items.length === 0
            ? t("refs.none")
            : status === "done"
              ? (symbol ? t("refs.summarySymbol").replace("{symbol}", symbol) : t("refs.summary"))
                  .replace("{count}", String(items.length))
                  .replace("{files}", String(files))
              : t("bottom.referencesEmpty");

  const onKeyDown = (e: React.KeyboardEvent) => {
    const last = items.length - 1;
    const move = (i: number) => {
      e.preventDefault();
      setActive(Math.max(0, Math.min(last, i)));
    };
    switch (e.key) {
      case "ArrowDown":
        return move(active + 1);
      case "ArrowUp":
        return move(active - 1);
      case "PageDown":
        return move(active + 10);
      case "PageUp":
        return move(active - 10);
      case "Home":
        return move(0);
      case "End":
        return move(last);
      case "Enter": {
        const ref = items[active];
        if (!ref) return;
        e.preventDefault();
        open(ref);
        return;
      }
      case "Escape":
        e.preventDefault();
        paneView()?.focus();
        return;
    }
  };

  return (
    <div className="flex h-full min-h-0 flex-col text-xs">
      <p
        role="status"
        aria-busy={status === "loading"}
        className={cn("shrink-0 px-3 py-1.5 text-muted-foreground", status === "idle" && "p-4 text-sm")}
      >
        {summary}
      </p>
      {status === "done" && items.length > 0 && (
        <div
          ref={list}
          role="listbox"
          tabIndex={0}
          aria-label={t("refs.list")}
          aria-activedescendant={optionId(active)}
          onKeyDown={onKeyDown}
          // The list keeps the focus (options are active descendants): a click picks the option under it.
          onMouseDown={(e) => e.preventDefault()}
          onClick={(e) => {
            const el = e.target instanceof Element ? e.target.closest<HTMLElement>("[data-index]") : null;
            const index = Number(el?.dataset.index);
            const ref = items[index];
            if (!el || !ref) return;
            setActive(index);
            open(ref);
          }}
          className="min-h-0 flex-1 overflow-auto pb-1 outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
        >
          {groups.map((g, gi) => (
            // biome-ignore lint/a11y/useSemanticElements: an option group inside a listbox (a fieldset isn't allowed there).
            <div key={g.key} role="group" aria-labelledby={`${id}-group-${gi}`}>
              <div
                id={`${id}-group-${gi}`}
                className="sticky top-0 flex items-center gap-2 bg-surface px-3 py-1 font-medium text-foreground"
              >
                <span className="truncate">{g.label}</span>
                <span className="text-muted-foreground tabular-nums">{g.items.length}</span>
                {g.external && <span className="text-muted-foreground">{t("refs.external")}</span>}
              </div>
              {g.items.map(({ ref, index }) => (
                <div
                  key={`${ref.line}:${ref.character}`}
                  id={optionId(index)}
                  role="option"
                  aria-selected={index === active}
                  aria-disabled={ref.path === null || undefined}
                  tabIndex={-1}
                  data-index={index}
                  className={cn(
                    "flex cursor-default items-baseline gap-3 py-0.5 pr-3 pl-6 font-code",
                    index === active ? "bg-accent text-accent-foreground" : "hover:bg-muted",
                    ref.path === null && "text-muted-foreground",
                  )}
                >
                  <span className="sr-only">{t("refs.line").replace("{line}", String(ref.line + 1))}</span>
                  <span aria-hidden className="w-12 shrink-0 text-right text-muted-foreground tabular-nums">
                    {ref.line + 1}
                  </span>
                  <LineText item={ref} />
                </div>
              ))}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
