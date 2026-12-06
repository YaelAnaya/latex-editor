import {
  BookMarked,
  ChevronRight,
  File,
  FilePlus2,
  FileText,
  Folder,
  FolderOpen,
  FolderPlus,
  Image,
  Link2,
  RefreshCw,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useEditor } from "@/features/editor/editorStore";
import { dirtyUnder, useBuffers } from "@/shared/buffers/buffersStore";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import { type AppError, type FileEntry, IpcError, ipc, toAppError } from "@/shared/ipc";
import { cn } from "@/shared/lib/utils";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/shared/ui/context-menu";
import { IconButton } from "@/shared/ui/icon-button";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { DeleteDialog, NameDialog } from "./ExplorerDialogs";
import { parentOf, useExplorer } from "./explorerStore";

const asAppError = (e: unknown): AppError => (e instanceof IpcError ? e.appError : toAppError(e));

interface Row {
  entry: FileEntry;
  level: number;
}

function icon(e: FileEntry, open: boolean) {
  const cls = "size-4 shrink-0";
  if (e.kind === "dir")
    return open ? <FolderOpen className={cls} aria-hidden /> : <Folder className={cls} aria-hidden />;
  if (e.kind === "symlink") return <Link2 className={cls} aria-hidden />;
  const ext = e.name.slice(e.name.lastIndexOf(".") + 1).toLowerCase();
  if (["tex", "sty", "cls", "ltx"].includes(ext)) return <FileText className={cls} aria-hidden />;
  if (ext === "bib") return <BookMarked className={cls} aria-hidden />;
  if (["png", "jpg", "jpeg", "pdf", "eps", "svg"].includes(ext)) return <Image className={cls} aria-hidden />;
  return <File className={cls} aria-hidden />;
}

type DialogState =
  | { kind: "new"; entryKind: "file" | "dir"; dir: string }
  | { kind: "rename"; entry: FileEntry }
  | { kind: "delete"; entry: FileEntry }
  | null;

/** Explorer tree (brief §2, APP_FLOW §3): lazy folders, keyboard tree pattern, context menu. */
export function Explorer() {
  const t = useT();
  const errorText = useErrorText();
  const project = useWorkspace((s) => s.current?.project);
  const ex = useExplorer();
  const dirty = useBuffers((s) => s.dirty);
  const [dialog, setDialog] = useState<DialogState>(null);
  const treeRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (project && ex.projectId !== project.id) void ex.reset(project.id);
  }, [project, ex]);

  // Visible rows in order (expanded folders contribute their loaded children).
  const rows = useMemo(() => {
    const out: Row[] = [];
    const walk = (dir: string, level: number) => {
      for (const entry of ex.children.get(dir) ?? []) {
        out.push({ entry, level });
        if (entry.kind === "dir" && ex.expanded.has(entry.path)) walk(entry.path, level + 1);
      }
    };
    walk("", 1);
    return out;
  }, [ex.children, ex.expanded]);

  const focusRow = useCallback(
    (path: string) => {
      ex.select(path);
      requestAnimationFrame(() =>
        treeRef.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`)?.focus(),
      );
    },
    [ex],
  );

  if (!project) return null;
  const selectedEntry = rows.find((r) => r.entry.path === ex.selected)?.entry ?? null;
  const targetDir = selectedEntry
    ? selectedEntry.kind === "dir"
      ? selectedEntry.path
      : parentOf(selectedEntry.path)
    : "";

  function onKeyDown(e: React.KeyboardEvent, row: Row, index: number) {
    const { entry } = row;
    const move = (i: number) => {
      const r = rows[Math.max(0, Math.min(rows.length - 1, i))];
      if (r) focusRow(r.entry.path);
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
        if (entry.kind === "dir") {
          if (!ex.expanded.has(entry.path)) void ex.toggle(entry.path);
          else move(index + 1);
        }
        break;
      case "ArrowLeft":
        if (entry.kind === "dir" && ex.expanded.has(entry.path)) void ex.toggle(entry.path);
        else if (parentOf(entry.path)) focusRow(parentOf(entry.path));
        break;
      case "Enter":
      case " ":
        if (entry.kind === "dir") void ex.toggle(entry.path);
        else if (entry.kind === "file") void useEditor.getState().open(entry.path);
        break;
      case "F2":
        if (entry.kind !== "symlink") setDialog({ kind: "rename", entry });
        break;
      case "Delete":
      case "Backspace":
        if (e.key === "Delete" || e.metaKey) if (entry.kind !== "symlink") setDialog({ kind: "delete", entry });
        break;
      default:
        return;
    }
    e.preventDefault();
  }

  const id = project.id;
  const run = async (f: () => Promise<unknown>, refresh: string, focus?: string): Promise<AppError | null> => {
    try {
      await f();
      await ex.refreshAround(refresh);
      if (focus) {
        // Make sure the new location is visible.
        let dir = parentOf(focus);
        const chain: string[] = [];
        while (dir) {
          chain.unshift(dir);
          dir = parentOf(dir);
        }
        for (const d of chain) if (!useExplorer.getState().expanded.has(d)) await useExplorer.getState().toggle(d);
        focusRow(focus);
      }
      return null;
    } catch (e) {
      return asAppError(e);
    }
  };

  const join = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

  return (
    <div className="flex h-full flex-col">
      <div className="flex h-9 items-center px-3">
        <h2 className="flex-1 truncate text-xs font-semibold tracking-wide text-muted-foreground uppercase">
          {project.displayName}
        </h2>
        <IconButton
          label={t("explorer.newFile")}
          onClick={() => setDialog({ kind: "new", entryKind: "file", dir: targetDir })}
        >
          <FilePlus2 className="size-4" aria-hidden />
        </IconButton>
        <IconButton
          label={t("explorer.newFolder")}
          onClick={() => setDialog({ kind: "new", entryKind: "dir", dir: targetDir })}
        >
          <FolderPlus className="size-4" aria-hidden />
        </IconButton>
        <IconButton label={t("explorer.refresh")} onClick={() => void ex.reset(id)}>
          <RefreshCw className="size-4" aria-hidden />
        </IconButton>
      </div>
      {ex.error && (
        <p role="alert" className="mx-3 mb-2 text-xs text-error">
          {errorText(ex.error.messageKey)}
        </p>
      )}
      <div
        ref={treeRef}
        role="tree"
        aria-label={t("explorer.tree")}
        className="min-h-0 flex-1 overflow-auto pb-4 text-sm"
      >
        {rows.map((row, index) => {
          const { entry, level } = row;
          const open = ex.expanded.has(entry.path);
          const selected = ex.selected === entry.path || (!ex.selected && index === 0);
          const isDirty = dirtyUnder(dirty, entry.path).length > 0 && entry.kind !== "dir";
          const item = (
            <div
              role="treeitem"
              data-path={entry.path}
              aria-level={level}
              aria-expanded={entry.kind === "dir" ? open : undefined}
              aria-selected={ex.selected === entry.path}
              tabIndex={selected ? 0 : -1}
              title={entry.kind === "symlink" ? t("explorer.symlink") : entry.path}
              onClick={() => {
                ex.select(entry.path);
                if (entry.kind === "dir") void ex.toggle(entry.path);
                else if (entry.kind === "file") void useEditor.getState().open(entry.path);
              }}
              onKeyDown={(e) => onKeyDown(e, row, index)}
              className={cn(
                "flex h-7 cursor-default items-center gap-1.5 pr-2 outline-none select-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
                ex.selected === entry.path && "bg-muted",
                entry.kind === "symlink" && "text-muted-foreground italic",
              )}
              style={{ paddingLeft: `${(level - 1) * 16 + 8}px` }}
            >
              <ChevronRight
                className={cn(
                  "size-3.5 shrink-0 transition-transform",
                  entry.kind !== "dir" && "invisible",
                  open && "rotate-90",
                )}
                aria-hidden
              />
              {icon(entry, open)}
              <span className="truncate">{entry.name}</span>
              {isDirty && (
                <span
                  className="ml-auto size-2 shrink-0 rounded-full bg-foreground"
                  role="img"
                  aria-label={t("explorer.dirty")}
                />
              )}
            </div>
          );
          return (
            <ContextMenu key={entry.path}>
              <ContextMenuTrigger asChild onContextMenu={() => ex.select(entry.path)}>
                {item}
              </ContextMenuTrigger>
              <ContextMenuContent>
                <ContextMenuItem
                  onSelect={() =>
                    setDialog({
                      kind: "new",
                      entryKind: "file",
                      dir: entry.kind === "dir" ? entry.path : parentOf(entry.path),
                    })
                  }
                >
                  {t("explorer.newFile")}
                </ContextMenuItem>
                <ContextMenuItem
                  onSelect={() =>
                    setDialog({
                      kind: "new",
                      entryKind: "dir",
                      dir: entry.kind === "dir" ? entry.path : parentOf(entry.path),
                    })
                  }
                >
                  {t("explorer.newFolder")}
                </ContextMenuItem>
                <ContextMenuSeparator />
                <ContextMenuItem
                  disabled={entry.kind === "symlink"}
                  onSelect={() => setDialog({ kind: "rename", entry })}
                >
                  {t("explorer.rename")}
                </ContextMenuItem>
                <ContextMenuItem
                  disabled={entry.kind === "symlink"}
                  variant="destructive"
                  onSelect={() => setDialog({ kind: "delete", entry })}
                >
                  {t("explorer.delete")}
                </ContextMenuItem>
                <ContextMenuSeparator />
                <ContextMenuItem
                  disabled={entry.kind === "symlink"}
                  onSelect={() => void ipc.fsReveal(id, entry.path).catch(ex.setError)}
                >
                  {t("explorer.reveal")}
                </ContextMenuItem>
              </ContextMenuContent>
            </ContextMenu>
          );
        })}
        {rows.length === 0 && ex.children.has("") && (
          <p className="px-3 py-2 text-xs text-muted-foreground">{t("explorer.emptyFolder")}</p>
        )}
      </div>

      {dialog?.kind === "new" && (
        <NameDialog
          title={dialog.entryKind === "file" ? t("explorer.newFileTitle") : t("explorer.newFolderTitle")}
          initial={dialog.entryKind === "file" ? "untitled.tex" : "folder"}
          location={dialog.dir}
          submitLabel={t("explorer.create")}
          onClose={() => setDialog(null)}
          onSubmit={(name) => {
            const path = join(dialog.dir, name);
            return run(() => ipc.fsCreate(id, path, dialog.entryKind), path, path);
          }}
        />
      )}
      {dialog?.kind === "rename" && (
        <NameDialog
          title={t("explorer.renameTitle")}
          initial={dialog.entry.name}
          location={parentOf(dialog.entry.path)}
          warning={t("explorer.renameWarning")}
          submitLabel={t("explorer.rename")}
          onClose={() => setDialog(null)}
          onSubmit={async (name) => {
            const blocked = dirtyUnder(dirty, dialog.entry.path);
            if (blocked.length) return { code: "CONFLICT", messageKey: "explorer.dirtyBlock", retryable: false };
            const to = join(parentOf(dialog.entry.path), name);
            const err = await run(() => ipc.fsRename(id, dialog.entry.path, to), dialog.entry.path);
            if (!err) {
              await useEditor.getState().retarget(dialog.entry.path, to);
              await ex.refreshAround(to).then(() => focusRow(to));
            }
            return err;
          }}
        />
      )}
      {dialog?.kind === "delete" && (
        <DeleteDialog
          path={dialog.entry.path}
          dirty={dirtyUnder(dirty, dialog.entry.path)}
          loadPreview={() => ipc.fsDeletePreview(id, dialog.entry.path).catch(asAppError)}
          onClose={() => setDialog(null)}
          onConfirm={async (expected) => {
            const err = await run(() => ipc.fsDelete(id, dialog.entry.path, expected), dialog.entry.path);
            if (!err) {
              useEditor.getState().closeUnder(dialog.entry.path);
              ex.select(null);
            }
            return err;
          }}
        />
      )}
    </div>
  );
}
