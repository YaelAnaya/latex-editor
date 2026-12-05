import { useT } from "@/shared/i18n/i18n";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { useWorkspace } from "@/shared/workspace/workspaceStore";

/** First open of a folder (APP_FLOW §2.5): trust it, or keep editing only (ADR-0011). */
export function TrustDialog() {
  const t = useT();
  const { current, decideTrust, busy } = useWorkspace();
  if (!current?.trustPrompt) return null;
  return (
    <Dialog open onOpenChange={(o) => !o && void decideTrust(false)}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("trust.title")}</DialogTitle>
          <DialogDescription>{t("trust.body")}</DialogDescription>
        </DialogHeader>
        <code className="block break-all rounded-md bg-muted px-2 py-1 font-mono text-xs">
          {current.project.rootPath}
        </code>
        <DialogFooter>
          <Button variant="outline" onClick={() => void decideTrust(false)} disabled={busy}>
            {t("trust.editOnly")}
          </Button>
          <Button onClick={() => void decideTrust(true)} disabled={busy}>
            {t("trust.trust")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
