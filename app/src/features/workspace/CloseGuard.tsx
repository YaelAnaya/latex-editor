import { useEffect } from "react";
import { useT } from "@/shared/i18n/i18n";
import { events, ipc } from "@/shared/ipc";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { prepareClose, useCloseFlow } from "./closeFlow";

const baseName = (p: string) => p.slice(p.lastIndexOf("/") + 1);
const SHOWN = 5;

/**
 * Answers the window's close / quit requests (the backend holds them until the
 * frontend resolves unsaved changes) and asks Save all / Discard / Cancel.
 */
export function CloseGuard() {
  const t = useT();
  const { dirty, answer } = useCloseFlow();

  useEffect(() => {
    let stop: (() => void) | undefined;
    let gone = false;
    void events
      .onCloseRequested(async () => {
        const proceed = await prepareClose();
        await ipc.appCloseResolve(proceed).catch(() => {});
      })
      .then((unlisten) => {
        if (gone) unlisten();
        else stop = unlisten;
      });
    return () => {
      gone = true;
      stop?.();
    };
  }, []);

  if (!answer) return null;
  const names = dirty.slice(0, SHOWN).map(baseName).join(", ");
  const more = dirty.length > SHOWN ? ` ${t("close.more").replace("{count}", String(dirty.length - SHOWN))}` : "";
  return (
    <Dialog open onOpenChange={(o) => !o && answer("cancel")}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("close.title")}</DialogTitle>
          <DialogDescription>
            {t("close.body")
              .replace("{count}", String(dirty.length))
              .replace("{files}", names + more)}
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="ghost" onClick={() => answer("cancel")}>
            {t("common.cancel")}
          </Button>
          <Button variant="destructive" onClick={() => answer("discard")}>
            {t("close.discard")}
          </Button>
          <Button onClick={() => answer("save")}>{t("close.saveAll")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
