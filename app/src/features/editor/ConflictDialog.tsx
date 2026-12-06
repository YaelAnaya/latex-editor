import { MergeView } from "@codemirror/merge";
import type { Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { useEffect, useRef, useState } from "react";
import { useT } from "@/shared/i18n/i18n";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { extensions, kindOf } from "./cm/setup";
import { useEditor } from "./editorStore";
import { getBuffer, isDark } from "./registry";

const baseName = (p: string) => p.slice(p.lastIndexOf("/") + 1);

/** Read-only side by side: my copy (left) against the disk version (right). */
export function Compare({
  path,
  mine,
  disk,
  mineLabel,
  diskLabel,
}: {
  path: string;
  mine: Text | string;
  disk: string;
  mineLabel: string;
  diskLabel: string;
}) {
  const host = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!host.current) return;
    const side = (label: string) => [
      extensions({ kind: kindOf(path), eol: "LF", dark: isDark(), readOnly: true, onUpdate: [] }),
      EditorView.contentAttributes.of({ "aria-label": label }),
    ];
    const merge = new MergeView({
      a: { doc: mine, extensions: side(mineLabel) },
      b: { doc: disk, extensions: side(diskLabel) },
      parent: host.current,
      collapseUnchanged: { margin: 3, minSize: 6 },
      highlightChanges: true,
      gutter: true,
    });
    return () => merge.destroy();
  }, [path, mine, disk, mineLabel, diskLabel]);
  return (
    <div className="grid gap-1">
      <div className="grid grid-cols-2 text-xs text-muted-foreground">
        <span>{mineLabel}</span>
        <span className="pl-2">{diskLabel}</span>
      </div>
      <div ref={host} className="max-h-[55vh] overflow-auto rounded border [&_.cm-mergeView]:max-h-[55vh]" />
    </div>
  );
}

/** One conflict at a time (FR-12): Compare / Reload from disk / Keep my copy. No silent overwrite. */
export function ConflictDialog() {
  const t = useT();
  const { conflicts, reload, keepMine, dismissConflict, close } = useEditor();
  const conflict = conflicts[0];
  const [comparing, setComparing] = useState(false);
  // biome-ignore lint/correctness/useExhaustiveDependencies: a new conflict starts without the comparison.
  useEffect(() => setComparing(false), [conflict?.path]);
  if (!conflict) return null;
  const file = baseName(conflict.path);
  const deleted = conflict.disk === null;
  return (
    <Dialog open onOpenChange={(o) => !o && dismissConflict(conflict.path)}>
      <DialogContent className={comparing ? "sm:max-w-5xl" : undefined}>
        <DialogHeader>
          <DialogTitle>{t(deleted ? "editor.conflictDeletedTitle" : "editor.conflictTitle")}</DialogTitle>
          <DialogDescription>
            {t(deleted ? "editor.conflictDeletedBody" : "editor.conflictBody").replace("{file}", file)}
          </DialogDescription>
        </DialogHeader>
        {comparing && !deleted && (
          <Compare
            path={conflict.path}
            mine={getBuffer(conflict.path)?.state.doc ?? ""}
            disk={conflict.disk?.text ?? ""}
            mineLabel={t("editor.conflictMine")}
            diskLabel={t("editor.conflictDisk")}
          />
        )}
        <DialogFooter>
          <Button variant="ghost" onClick={() => dismissConflict(conflict.path)}>
            {t("common.cancel")}
          </Button>
          {!deleted && (
            <Button variant="outline" aria-pressed={comparing} onClick={() => setComparing((c) => !c)}>
              {t("editor.conflictCompare")}
            </Button>
          )}
          {!deleted && (
            <Button variant="outline" onClick={() => reload(conflict.path)}>
              {t("editor.conflictReload")}
            </Button>
          )}
          {deleted && (
            <Button variant="outline" onClick={() => close(conflict.path, true)}>
              {t("editor.conflictClose")}
            </Button>
          )}
          <Button onClick={() => keepMine(conflict.path)}>{t("editor.conflictKeep")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
