// The Build log tab (M4-04, brief §2): the latexmk transcript of the last
// Build, virtualized (only the rows in view are in the DOM, NFR-01), with a
// filter per stream, optional follow-tail, copy, and the truncation notice.
// The text is selectable; the list never announces its lines (aria-live off):
// the Build state is announced once per change by the status bar.
import { Copy } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useT } from "@/shared/i18n/i18n";
import type { MessageKey } from "@/shared/i18n/messages";
import { cn } from "@/shared/lib/utils";
import { Button } from "@/shared/ui/button";
import { Switch } from "@/shared/ui/switch";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { ENGINE_LABELS } from "./BuildControls";
import { followBuildLog, type LogLine, logLines, type Stream, useBuildLog } from "./buildLog";
import { isBusy, useBuild } from "./buildStore";

/** Row height of the virtual list (px; one line of `text-xs` monospace). */
export const LOG_ROW = 18;
/** Rows rendered above and below the viewport. */
const OVERSCAN = 20;
/** How long "Copied" shows. */
const COPIED_MS = 2000;

const fill = (s: string, vars: Record<string, string | number>) =>
  Object.entries(vars).reduce((acc, [k, v]) => acc.replaceAll(`{${k}}`, String(v)), s);

/** Seconds since the shown Build started, ticking while it runs. */
function useElapsed(): number | null {
  const startedAt = useBuildLog((s) => s.startedAt);
  const endedAt = useBuildLog((s) => s.endedAt);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!startedAt || endedAt) return;
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [startedAt, endedAt]);
  if (!startedAt) return null;
  return Math.max(0, Math.round(((endedAt ?? now) - startedAt) / 1000));
}

function VirtualLog({
  rows,
  follow,
  onStopFollow,
  label,
}: {
  rows: LogLine[];
  follow: boolean;
  onStopFollow: () => void;
  label: string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [height, setHeight] = useState(240);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () => setHeight(el.clientHeight || 240);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  /** Where following the tail last scrolled to: scrolling above it is the user's. */
  const tail = useRef(0);
  // Follow tail: new lines keep the end in view.
  useLayoutEffect(() => {
    const el = ref.current;
    if (follow && el && rows.length > 0) {
      el.scrollTop = rows.length * LOG_ROW;
      tail.current = el.scrollTop;
      setScrollTop(el.scrollTop);
    }
  }, [follow, rows.length]);
  const onScroll = (el: HTMLDivElement) => {
    setScrollTop(el.scrollTop);
    // Scrolling up while following stops following (it would snap back otherwise).
    if (follow && el.scrollTop < tail.current - LOG_ROW) onStopFollow();
  };
  const first = Math.max(0, Math.floor(scrollTop / LOG_ROW) - OVERSCAN);
  const last = Math.min(rows.length, Math.ceil((scrollTop + height) / LOG_ROW) + OVERSCAN);
  // Rows are identified by their line number (lines are only ever appended).
  const shown = Array.from({ length: Math.max(0, last - first) }, (_, k) => first + k);
  return (
    <div
      ref={ref}
      role="log"
      aria-live="off"
      aria-label={label}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the log scrolls with the keyboard.
      tabIndex={0}
      onScroll={(e) => onScroll(e.currentTarget)}
      className="relative min-h-0 flex-1 overflow-auto font-mono text-xs outline-none select-text focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
    >
      <div style={{ height: rows.length * LOG_ROW, minWidth: "100%" }} className="relative">
        {shown.map((line) => (
          <div
            key={line}
            data-row={line}
            style={{ top: line * LOG_ROW, height: LOG_ROW, lineHeight: `${LOG_ROW}px` }}
            className={cn("absolute left-0 whitespace-pre px-3", rows[line]?.stream === "stderr" && "text-warning")}
          >
            {rows[line]?.text || " "}
          </div>
        ))}
      </div>
    </div>
  );
}

export function BuildLogPanel() {
  const t = useT();
  const log = useBuildLog();
  const status = useBuild((s) => s.status);
  const projectEngine = useWorkspace((s) => s.current?.settings.engine);
  const elapsed = useElapsed();
  const [copied, setCopied] = useState(false);
  const projectId = useWorkspace((s) => s.current?.project.id);
  // Showing the tab reconnects: the stream resumes from the bytes already here.
  // biome-ignore lint/correctness/useExhaustiveDependencies: once per mount, for the Build shown then.
  useEffect(() => {
    const { buildId, missing } = useBuildLog.getState();
    if (projectId && buildId && !missing) void followBuildLog(projectId, buildId);
  }, []);
  // biome-ignore lint/correctness/useExhaustiveDependencies: `version` counts appends to the (mutable) line array.
  const rows = useMemo(() => {
    const all = logLines();
    return log.show.stdout && log.show.stderr ? all : all.filter((r) => log.show[r.stream]);
  }, [log.version, log.show]);
  if (!log.buildId) return <p className="p-4 text-muted-foreground">{t("bottom.buildLogEmpty")}</p>;

  const active = status?.active?.buildId === log.buildId ? status.active : null;
  const last = status?.last?.buildId === log.buildId ? status.last : null;
  const engine = active?.engine ?? last?.engine ?? projectEngine;
  const state =
    active && status
      ? t(`build.state.${status.state}` as MessageKey)
      : last
        ? t(`build.state.${last.status}` as MessageKey)
        : "";
  const header = [
    `latexmk${engine ? ` · ${ENGINE_LABELS[engine]}` : ""}`,
    state,
    elapsed === null ? "" : fill(t("log.elapsed"), { seconds: elapsed }),
  ]
    .filter(Boolean)
    .join(" · ");
  const truncated = log.truncated.stdout || log.truncated.stderr;
  const streams: { key: Stream; label: "log.stdout" | "log.stderr" }[] = [
    { key: "stdout", label: "log.stdout" },
    { key: "stderr", label: "log.stderr" },
  ];
  const copy = () => {
    const text = rows.map((r) => r.text).join("\n");
    void navigator.clipboard?.writeText(text).then(
      () => {
        setCopied(true);
        setTimeout(() => setCopied(false), COPIED_MS);
      },
      () => setCopied(false),
    );
  };

  return (
    <div className="flex h-full min-h-0 flex-col text-sm">
      <div className="flex min-w-0 flex-wrap items-center gap-2 px-2 py-1 text-xs">
        <span className="text-muted-foreground tabular-nums">{header}</span>
        <fieldset className="ml-auto flex items-center gap-1">
          <legend className="sr-only">{t("log.filters")}</legend>
          {streams.map((s) => (
            <button
              key={s.key}
              type="button"
              aria-pressed={log.show[s.key]}
              onClick={() => log.setShow(s.key, !log.show[s.key])}
              className={cn(
                "inline-flex h-7 items-center rounded-md border px-2 outline-none focus-visible:ring-2 focus-visible:ring-ring",
                log.show[s.key] ? "bg-muted" : "text-muted-foreground line-through",
              )}
            >
              {t(s.label)}
            </button>
          ))}
        </fieldset>
        <span className="flex items-center gap-1.5 text-muted-foreground">
          <Switch
            checked={log.follow}
            onCheckedChange={(v) => log.setFollow(v)}
            aria-label={t("log.follow")}
            id="build-log-follow"
          />
          <label htmlFor="build-log-follow">{t("log.follow")}</label>
        </span>
        <Button size="sm" variant="ghost" className="h-7 px-2 text-xs" onClick={copy} disabled={rows.length === 0}>
          <Copy className="size-3.5" aria-hidden />
          {copied ? t("log.copied") : t("log.copy")}
        </Button>
      </div>
      {truncated && (
        <p role="status" className="px-3 pb-1 text-xs text-warning">
          {t("log.truncated")}
        </p>
      )}
      {log.missing ? (
        <p className="p-4 text-muted-foreground">{t("log.noOutput")}</p>
      ) : rows.length === 0 ? (
        <p className="p-4 text-muted-foreground">{isBusy(status) && active ? t("log.waiting") : t("log.noLines")}</p>
      ) : (
        <VirtualLog
          rows={rows}
          follow={log.follow}
          onStopFollow={() => log.setFollow(false)}
          label={t("bottom.buildLog")}
        />
      )}
    </div>
  );
}
