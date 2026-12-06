import { FilePlus2, FolderOpen, Settings } from "lucide-react";
import { useEffect, useState } from "react";
import { useNavigate } from "react-router";
import { useErrorText, useLocale, useT } from "@/shared/i18n/i18n";
import type { ProjectSummary } from "@/shared/ipc";
import { useOpenSettings } from "@/shared/settings/navigation";
import { canBuild, useToolchain } from "@/shared/toolchain/toolchainStore";
import { Button } from "@/shared/ui/button";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { CreateProjectDialog } from "./CreateProjectDialog";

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

function Recent({ p, onOpen, onLocate }: { p: ProjectSummary; onOpen: () => void; onLocate: () => void }) {
  const t = useT();
  const locale = useLocale();
  const date = new Date(p.lastOpenedAt).toLocaleDateString(locale, { dateStyle: "medium" });
  return (
    <li className="flex items-center gap-3 px-3 py-2">
      <div className="min-w-0 flex-1">
        <p className="flex items-center gap-2 font-medium">
          <span className="truncate">{p.displayName}</span>
          {p.recoveryDrafts > 0 && (
            <span className="shrink-0 rounded bg-warning/15 px-1.5 py-0.5 text-xs font-normal text-warning">
              {t("welcome.recoveryBadge")}
            </span>
          )}
        </p>
        <p className="truncate text-xs text-muted-foreground" title={p.rootPath}>
          {p.rootPath} · {date}
        </p>
      </div>
      {p.missing ? (
        <>
          <span className="text-xs text-warning">{t("welcome.notFound")}</span>
          <Button size="sm" variant="outline" onClick={onLocate} aria-label={`${t("welcome.locate")} ${p.displayName}`}>
            {t("welcome.locate")}
          </Button>
        </>
      ) : (
        <Button size="sm" variant="outline" onClick={onOpen} aria-label={`${t("welcome.openRecent")} ${p.displayName}`}>
          {t("welcome.openRecent")}
        </Button>
      )}
    </li>
  );
}

export function WelcomeView() {
  const t = useT();
  const errorText = useErrorText();
  const navigate = useNavigate();
  const openSettings = useOpenSettings();
  const ws = useWorkspace();
  const [creating, setCreating] = useState(false);
  const [recoveryLater, setRecoveryLater] = useState(false);
  const { loadRecents } = ws;
  // APP_FLOW §1: unsaved changes left by a crash are offered before anything else.
  const recoverable = recoveryLater ? undefined : ws.recents.find((p) => p.recoveryDrafts > 0 && !p.missing);

  useEffect(() => {
    void loadRecents();
  }, [loadRecents]);

  const go = (s: { project: { id: string } } | null) => {
    if (s) navigate(`/workspace/${s.project.id}`);
    else void loadRecents();
  };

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
          <Button onClick={() => setCreating(true)} disabled={ws.busy}>
            <FilePlus2 className="size-4" aria-hidden />
            {t("welcome.create")}
          </Button>
          <Button
            variant="outline"
            disabled={ws.busy}
            onClick={async () => go(await ws.openDialog(t("dialog.openTitle")))}
          >
            <FolderOpen className="size-4" aria-hidden />
            {t("welcome.open")}
          </Button>
        </div>
        {recoverable && (
          <div
            role="status"
            className="flex flex-wrap items-center gap-2 rounded-md border border-warning/40 px-3 py-2"
          >
            <p className="min-w-0 flex-1">
              {t("welcome.recoveryBanner").replace("{project}", recoverable.displayName)}
            </p>
            <Button variant="ghost" size="sm" onClick={() => setRecoveryLater(true)}>
              {t("welcome.recoveryLater")}
            </Button>
            <Button size="sm" disabled={ws.busy} onClick={async () => go(await ws.openRecent(recoverable.id))}>
              {t("welcome.recoveryRestore")}
            </Button>
          </div>
        )}
        {ws.error && (
          <p role="alert" className="rounded-md border border-error/40 px-3 py-2 text-error">
            {errorText(ws.error.messageKey)}
          </p>
        )}
        <section aria-labelledby="recents-title" className="space-y-2">
          <h2 id="recents-title" className="text-base font-medium">
            {t("welcome.recents")}
          </h2>
          {ws.recents.length === 0 ? (
            <p className="rounded-md border border-dashed p-4 text-muted-foreground">{t("welcome.recentsEmpty")}</p>
          ) : (
            <ul className="divide-y rounded-md border">
              {ws.recents.map((p) => (
                <Recent
                  key={p.id}
                  p={p}
                  onOpen={async () => go(await ws.openRecent(p.id))}
                  onLocate={async () => go(await ws.locate(p.id, t("dialog.locateTitle")))}
                />
              ))}
            </ul>
          )}
        </section>
        <div className="text-xs text-muted-foreground">
          <ToolchainStatus />
        </div>
      </main>
      <CreateProjectDialog open={creating} onOpenChange={setCreating} />
    </div>
  );
}
