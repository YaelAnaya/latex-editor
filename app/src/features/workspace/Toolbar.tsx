import { ChevronDown, PanelBottom, PanelLeft, PanelRight, Play, Settings, Sigma } from "lucide-react";
import { useId } from "react";
import { useT } from "@/shared/i18n/i18n";
import { useOpenSettings } from "@/shared/settings/navigation";
import { Button } from "@/shared/ui/button";
import { IconButton } from "@/shared/ui/icon-button";
import { Label } from "@/shared/ui/label";
import { Separator } from "@/shared/ui/separator";
import { Switch } from "@/shared/ui/switch";
import { useWorkspaceUi } from "./workspaceStore";

export function Toolbar({ compact }: { compact: boolean }) {
  const t = useT();
  const openSettings = useOpenSettings();
  const ui = useWorkspaceUi();
  const autoId = useId();
  return (
    <header className="flex h-12 shrink-0 items-center gap-2 border-b bg-surface px-2">
      <div role="toolbar" aria-label={t("workspace.toolbar")} className="flex min-w-0 flex-1 items-center gap-1">
        <Button variant="ghost" size="sm" disabled title={t("common.comingSoon")}>
          {t("workspace.project")}
          <ChevronDown className="size-4" aria-hidden />
        </Button>
        <Button variant="ghost" size="sm" disabled title={t("common.comingSoon")}>
          {t("workspace.mainDocument")}
          <ChevronDown className="size-4" aria-hidden />
        </Button>
        <Separator orientation="vertical" className="mx-1 !h-5" />
        <Button size="sm" disabled title={t("common.comingSoon")}>
          <Play className="size-4" aria-hidden />
          {t("workspace.build")}
        </Button>
        <div className="ml-1 flex items-center gap-2 text-xs text-muted-foreground">
          <Switch id={autoId} disabled aria-label={t("workspace.auto")} />
          {!compact && <Label htmlFor={autoId}>{t("workspace.auto")}</Label>}
        </div>
        <span className="flex-1" />
        <IconButton label={t("workspace.insert")} disabled>
          <Sigma className="size-4" aria-hidden />
        </IconButton>
        <IconButton label={t("workspace.toggleSidebar")} aria-pressed={ui.sidebarVisible} onClick={ui.toggleSidebar}>
          <PanelLeft className="size-4" aria-hidden />
        </IconButton>
        {!compact && (
          <IconButton label={t("workspace.togglePdf")} aria-pressed={ui.pdfVisible} onClick={ui.togglePdf}>
            <PanelRight className="size-4" aria-hidden />
          </IconButton>
        )}
        <IconButton label={t("workspace.toggleBottom")} aria-pressed={ui.bottomVisible} onClick={ui.toggleBottom}>
          <PanelBottom className="size-4" aria-hidden />
        </IconButton>
        <IconButton label={t("common.settings")} onClick={openSettings}>
          <Settings className="size-4" aria-hidden />
        </IconButton>
      </div>
    </header>
  );
}
