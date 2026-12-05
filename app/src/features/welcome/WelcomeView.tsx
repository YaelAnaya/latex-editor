import { FilePlus2, FolderOpen, Settings } from "lucide-react";
import { useEffect } from "react";
import { useNavigate } from "react-router";
import { useT } from "@/shared/i18n/i18n";
import { useOpenSettings } from "@/shared/settings/navigation";
import { canBuild, useToolchain } from "@/shared/toolchain/toolchainStore";
import { Button } from "@/shared/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/shared/ui/tooltip";

// Features never import @tauri-apps/api directly; backend access goes through shared/ipc.

/** Discreet toolchain status (brief §2); detection runs in the background and never blocks writing. */
function ToolchainStatus() {
  const t = useT();
  const openSettings = useOpenSettings();
  const { report, loading, detect } = useToolchain();
  useEffect(() => {
    if (!report && !loading) void detect();
  }, [report, loading, detect]);
  if (!report) return <span aria-live="polite">{t("toolchain.checking")}</span>;
  if (canBuild(report)) return <span aria-live="polite">{t("toolchain.summaryReady")}</span>;
  return (
    <span aria-live="polite" className="flex flex-wrap items-center gap-2">
      {t("toolchain.summaryMissing")}
      <Button variant="link" size="sm" className="h-auto p-0 text-xs" onClick={openSettings}>
        {t("toolchain.setUp")}
      </Button>
    </span>
  );
}
export function WelcomeView() {
  const t = useT();
  const navigate = useNavigate();
  const openSettings = useOpenSettings();
  // Not yet implemented: focusable aria-disabled buttons keep the tooltip reachable by keyboard.
  const soon = (label: string, icon: React.ReactNode) => (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button aria-disabled="true" className="cursor-not-allowed opacity-50" onClick={(e) => e.preventDefault()}>
          {icon}
          {label}
        </Button>
      </TooltipTrigger>
      <TooltipContent>{t("common.comingSoon")}</TooltipContent>
    </Tooltip>
  );
  return (
    <div className="flex h-full flex-col">
      <header className="flex h-12 items-center justify-end px-3">
        <Button variant="ghost" onClick={openSettings}>
          <Settings className="size-4" aria-hidden />
          {t("common.settings")}
        </Button>
      </header>
      <main className="mx-auto flex w-full max-w-xl flex-1 flex-col justify-center gap-6 px-4 pb-16">
        <div className="space-y-1">
          <h1 className="text-2xl font-semibold">{t("app.name")}</h1>
          <p className="text-muted-foreground">{t("welcome.tagline")}</p>
        </div>
        <div className="flex flex-wrap gap-2">
          {soon(t("welcome.create"), <FilePlus2 className="size-4" aria-hidden />)}
          {soon(t("welcome.open"), <FolderOpen className="size-4" aria-hidden />)}
        </div>
        <section aria-labelledby="recents-title" className="space-y-2">
          <h2 id="recents-title" className="text-base font-medium">
            {t("welcome.recents")}
          </h2>
          <p className="rounded-md border border-dashed p-4 text-muted-foreground">{t("welcome.recentsEmpty")}</p>
        </section>
        <div className="flex items-center justify-between text-xs text-muted-foreground">
          <ToolchainStatus />
          {(import.meta.env.DEV || import.meta.env.VITE_E2E === "1") && (
            <Button variant="link" size="sm" onClick={() => navigate("/workspace/preview")}>
              {t("welcome.preview")}
            </Button>
          )}
        </div>
      </main>
    </div>
  );
}
