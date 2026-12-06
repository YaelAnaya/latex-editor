import { useEffect, useState } from "react";
import { useT } from "@/shared/i18n/i18n";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { Compare } from "./ConflictDialog";
import { discardDraft } from "./drafts";
import { useEditor } from "./editorStore";
import { useRecovery } from "./recoveryStore";

const baseName = (p: string) => p.slice(p.lastIndexOf("/") + 1);

/**
 * Unsaved changes from a previous session whose file changed or disappeared
 * (APP_FLOW §7), one at a time: recover (as unsaved changes, never written to
 * disk here), use the disk version / discard (confirmed), or decide later.
 */
export function RecoveryDialog() {
  const t = useT();
  const { queue, resolve, postpone } = useRecovery();
  const item = queue[0];
  const [comparing, setComparing] = useState(false);
  const [confirming, setConfirming] = useState(false);
  // biome-ignore lint/correctness/useExhaustiveDependencies: each item starts without comparison or confirmation.
  useEffect(() => {
    setComparing(false);
    setConfirming(false);
  }, [item?.draft.path]);
  if (!item) return null;
  const { draft, disk } = item;
  const file = baseName(draft.path);
  const deleted = disk === null;
  const later = () => postpone(draft.path);

  if (confirming) {
    return (
      <Dialog open onOpenChange={(o) => !o && setConfirming(false)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("recovery.discardTitle")}</DialogTitle>
            <DialogDescription>{t("recovery.discardBody").replace("{file}", file)}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setConfirming(false)}>
              {t("common.back")}
            </Button>
            <Button
              variant="destructive"
              onClick={async () => {
                resolve(draft.path);
                await discardDraft(draft.path);
                if (disk) await useEditor.getState().open(draft.path);
              }}
            >
              {t("recovery.discard")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    );
  }

  return (
    <Dialog open onOpenChange={(o) => !o && later()}>
      <DialogContent className={comparing ? "sm:max-w-5xl" : undefined}>
        <DialogHeader>
          <DialogTitle>{t(deleted ? "recovery.deletedTitle" : "recovery.changedTitle")}</DialogTitle>
          <DialogDescription>
            {t(deleted ? "recovery.deletedBody" : "recovery.changedBody").replace("{file}", draft.path)}
          </DialogDescription>
        </DialogHeader>
        {comparing && disk && (
          <Compare
            path={draft.path}
            mine={draft.text}
            disk={disk.text}
            mineLabel={t("recovery.mine")}
            diskLabel={t("editor.conflictDisk")}
          />
        )}
        <DialogFooter>
          <Button variant="ghost" onClick={later}>
            {t("recovery.later")}
          </Button>
          {disk && (
            <Button variant="outline" aria-pressed={comparing} onClick={() => setComparing((c) => !c)}>
              {t("editor.conflictCompare")}
            </Button>
          )}
          <Button variant="outline" onClick={() => setConfirming(true)}>
            {t(deleted ? "recovery.discard" : "recovery.useDisk")}
          </Button>
          <Button
            onClick={() => {
              resolve(draft.path);
              useEditor.getState().recover(draft, disk);
              useEditor.getState().activate(draft.path);
            }}
          >
            {t(deleted ? "recovery.restoreNew" : "recovery.recover")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
