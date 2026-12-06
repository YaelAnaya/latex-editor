// The Outline view of the sidebar (M3-05; brief §2: tree, active selection,
// version-based updates, empty state with explanation).
import { Box, ChevronRight, Hash, SquareFunction, Tag } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { revealPosition } from "@/features/diagnostics/reveal";
import { useT } from "@/shared/i18n/i18n";
import type { MessageKey } from "@/shared/i18n/messages";
import { cn } from "@/shared/lib/utils";
import { type FallbackReason, startOutline, useOutline } from "./outlineStore";
import { ancestorsOf, type OutlineNode, SymbolKind } from "./symbols";

const REASON: Record<FallbackReason, MessageKey> = {
  unavailable: "outline.reason.unavailable",
  unsupported: "outline.reason.unsupported",
  insufficient: "outline.reason.insufficient",
  error: "outline.reason.error",
};

function KindIcon({ kind }: { kind: number }) {
  const cls = "size-3.5 shrink-0 text-muted-foreground";
  if (kind === SymbolKind.Module) return <Hash className={cls} aria-hidden />;
  if (kind === SymbolKind.Function || kind === SymbolKind.Key) return <SquareFunction className={cls} aria-hidden />;
  if (kind === SymbolKind.Constant || kind === SymbolKind.EnumMember) return <Tag className={cls} aria-hidden />;
  return <Box className={cls} aria-hidden />;
}

interface Row {
  node: OutlineNode;
  level: number;
  parent: string | null;
}

const baseName = (p: string) => p.slice(p.lastIndexOf("/") + 1);

export function Outline() {
  const t = useT();
  const { path, supported, nodes, source, reason, loading, activeId } = useOutline();
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [focusId, setFocusId] = useState<string | null>(null);
  const tree = useRef<HTMLDivElement>(null);

  useEffect(() => startOutline(), []);
  // A new file starts expanded.
  // biome-ignore lint/correctness/useExhaustiveDependencies: reset only when the file changes.
  useEffect(() => {
    setCollapsed(new Set());
    setFocusId(null);
  }, [path]);
  // The active symbol is always visible.
  useEffect(() => {
    if (!activeId) return;
    const up = ancestorsOf(activeId);
    setCollapsed((c) => (up.some((id) => c.has(id)) ? new Set([...c].filter((id) => !up.includes(id))) : c));
    const el = tree.current?.querySelector<HTMLElement>(`[data-id="${activeId}"]`);
    if (el && !tree.current?.contains(document.activeElement)) el.scrollIntoView({ block: "nearest" });
  }, [activeId]);

  const rows = useMemo(() => {
    const out: Row[] = [];
    const walk = (list: OutlineNode[], level: number, parent: string | null) => {
      for (const node of list) {
        out.push({ node, level, parent });
        if (node.children.length > 0 && !collapsed.has(node.id)) walk(node.children, level + 1, node.id);
      }
    };
    walk(nodes, 1, null);
    return out;
  }, [nodes, collapsed]);

  const tabStop = rows.find((r) => r.node.id === focusId)?.node.id ?? activeId ?? rows[0]?.node.id ?? null;
  const focusRow = (id: string) => {
    setFocusId(id);
    tree.current?.querySelector<HTMLElement>(`[data-id="${id}"]`)?.focus();
  };
  const go = (node: OutlineNode) => {
    if (path) void revealPosition(path, node.range.start);
  };
  const toggle = (id: string, open?: boolean) =>
    setCollapsed((c) => {
      const next = new Set(c);
      if (open ?? next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  function onKeyDown(e: React.KeyboardEvent, row: Row, index: number) {
    const { node } = row;
    const hasChildren = node.children.length > 0;
    const open = hasChildren && !collapsed.has(node.id);
    const move = (i: number) => {
      const r = rows[Math.max(0, Math.min(rows.length - 1, i))];
      if (r) focusRow(r.node.id);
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
        move(rows.length - 1);
        break;
      case "ArrowRight":
        if (hasChildren && !open) toggle(node.id, true);
        else if (open) move(index + 1);
        break;
      case "ArrowLeft":
        if (open) toggle(node.id, false);
        else if (row.parent) focusRow(row.parent);
        break;
      case "Enter":
      case " ":
        go(node);
        break;
      default:
        return;
    }
    e.preventDefault();
  }

  let body: React.ReactNode;
  if (!path) body = <p className="p-4 text-muted-foreground">{t("outline.empty")}</p>;
  else if (!supported) body = <p className="p-4 text-muted-foreground">{t("outline.unsupportedFile")}</p>;
  else if (rows.length === 0)
    body = <p className="p-4 text-muted-foreground">{loading ? t("outline.loading") : t("outline.noSymbols")}</p>;
  else
    body = (
      <div
        ref={tree}
        role="tree"
        aria-label={t("outline.tree").replace("{file}", baseName(path))}
        aria-busy={loading}
        // Leaving the tree puts its tab stop back on the active symbol.
        onBlur={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocusId(null);
        }}
        className="min-h-0 flex-1 overflow-auto pb-4 text-sm"
      >
        {rows.map((row, index) => {
          const { node, level } = row;
          const hasChildren = node.children.length > 0;
          const open = hasChildren && !collapsed.has(node.id);
          const active = node.id === activeId;
          return (
            <div
              key={node.id}
              role="treeitem"
              data-id={node.id}
              aria-level={level}
              aria-expanded={hasChildren ? open : undefined}
              aria-selected={active}
              tabIndex={node.id === tabStop ? 0 : -1}
              title={node.detail ? `${node.name} — ${node.detail}` : node.name}
              onClick={() => go(node)}
              onFocus={() => setFocusId(node.id)}
              onKeyDown={(e) => onKeyDown(e, row, index)}
              className={cn(
                "flex h-7 cursor-default items-center gap-1.5 pr-2 outline-none select-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
                active && "bg-muted font-medium",
              )}
              style={{ paddingLeft: `${(level - 1) * 14 + 6}px` }}
            >
              <ChevronRight
                className={cn(
                  "size-3.5 shrink-0 transition-transform",
                  !hasChildren && "invisible",
                  open && "rotate-90",
                )}
                aria-hidden
                onClick={(e) => {
                  if (!hasChildren) return;
                  e.stopPropagation();
                  toggle(node.id);
                }}
              />
              <KindIcon kind={node.kind} />
              <span className="truncate">{node.name}</span>
            </div>
          );
        })}
      </div>
    );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <h2 className="flex h-9 items-center gap-2 px-3 text-xs font-semibold tracking-wide text-muted-foreground uppercase">
        {t("activity.outline")}
        {path && supported && (
          <span className="truncate font-normal tracking-normal normal-case" title={path}>
            {baseName(path)}
          </span>
        )}
      </h2>
      {source === "fallback" && path && supported && (
        <p role="note" className="mx-3 mb-2 rounded border border-dashed px-2 py-1 text-xs text-muted-foreground">
          <span className="font-medium text-foreground">{t("outline.fallback")}</span>{" "}
          {reason ? t(REASON[reason]) : null}
        </p>
      )}
      {body}
    </div>
  );
}
