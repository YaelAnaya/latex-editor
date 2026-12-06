import { ChevronDown, PanelBottom, PanelLeft, PanelRight, Play, Settings, Sigma } from "lucide-react";
import { useId } from "react";
import { useNavigate } from "react-router";
import { useEditor } from "@/features/editor/editorStore";
import { useT } from "@/shared/i18n/i18n";
import { useOpenSettings } from "@/shared/settings/navigation";
import { Button } from "@/shared/ui/button";
import { Choice } from "@/shared/ui/choice";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuTrigger,
} from "@/shared/ui/dropdown-menu";
import { IconButton } from "@/shared/ui/icon-button";
import { Label } from "@/shared/ui/label";
import { Separator } from "@/shared/ui/separator";
import { Switch } from "@/shared/ui/switch";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { closeProject } from "./closeFlow";
import { useWorkspaceUi } from "./workspaceStore";

const mac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);

function ProjectMenu() {
  const t = useT();
  const navigate = useNavigate();
  const current = useWorkspace((s) => s.current);
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="sm" className="max-w-56">
          <span className="truncate">{current?.project.displayName ?? t("workspace.project")}</span>
          <ChevronDown className="size-4" aria-hidden />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start">
        <DropdownMenuItem onSelect={() => void useEditor.getState().save()}>
          {t("workspace.save")}
          <DropdownMenuShortcut>{mac ? "⌘S" : "Ctrl+S"}</DropdownMenuShortcut>
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => void useEditor.getState().saveAll()}>
          {t("workspace.saveAll")}
          <DropdownMenuShortcut>{mac ? "⇧⌘S" : "Ctrl+Shift+S"}</DropdownMenuShortcut>
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem
          onSelect={async () => {
            if (await closeProject()) navigate("/");
          }}
        >
          {t("workspace.closeProject")}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function MainDocumentSelect() {
  const t = useT();
  const { current, setMainDocument } = useWorkspace();
  const options = [
    ...new Set([...(current?.mainDocument ? [current.mainDocument] : []), ...(current?.candidates ?? [])]),
  ];
  if (options.length === 0) {
    return (
      <Button variant="ghost" size="sm" disabled>
        {t("workspace.mainDocument")}
      </Button>
    );
  }
  return (
    <Choice
      label={t("workspace.mainDocument")}
      value={current?.mainDocument ?? null}
      placeholder={t("workspace.mainDocument")}
      options={options.map((o) => ({ value: o, label: o }))}
      onChange={(v) => void setMainDocument(v)}
      className="w-auto max-w-56 border-0 bg-transparent shadow-none"
    />
  );
}

export function Toolbar({ compact }: { compact: boolean }) {
  const t = useT();
  const openSettings = useOpenSettings();
  const ui = useWorkspaceUi();
  const autoId = useId();
  return (
    <header className="flex h-12 shrink-0 items-center gap-2 border-b bg-surface px-2">
      <div role="toolbar" aria-label={t("workspace.toolbar")} className="flex min-w-0 flex-1 items-center gap-1">
        <ProjectMenu />
        <MainDocumentSelect />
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
