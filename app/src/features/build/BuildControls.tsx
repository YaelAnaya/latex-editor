import { ChevronDown, Play, Square } from "lucide-react";
import { useId, useState } from "react";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import type { MessageKey } from "@/shared/i18n/messages";
import type { BuildStatus, Engine } from "@/shared/ipc";
import { useOpenSettings } from "@/shared/settings/navigation";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/shared/ui/dropdown-menu";
import { Label } from "@/shared/ui/label";
import { Switch } from "@/shared/ui/switch";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { cancelBuild, isBusy, requestBuild, useBuild } from "./buildStore";
import { useLatexmkrc } from "./latexmkrc";

const mac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);
export const BUILD_SHORTCUT = mac ? "⌘↩" : "Ctrl+Enter";

export const ENGINE_LABELS: Record<Engine, string> = {
  pdflatex: "pdfLaTeX",
  xelatex: "XeLaTeX",
  lualatex: "LuaLaTeX",
};

/** Build button, Cancel while busy, queued indicator and the Auto build switch (brief §2). */
export function BuildControls({ compact }: { compact: boolean }) {
  const t = useT();
  const autoId = useId();
  const current = useWorkspace((s) => s.current);
  const updateSettings = useWorkspace((s) => s.updateSettings);
  const status = useBuild((s) => s.status);
  const trusted = !!current?.capabilities.build;
  const available = status?.available !== false;
  const busy = isBusy(status);
  const reason = !trusted ? t("build.needsTrust") : !available ? t("build.unavailable") : undefined;
  return (
    <>
      <Button
        size="sm"
        disabled={!current || !!reason}
        title={reason ?? `${t("workspace.build")} (${BUILD_SHORTCUT})`}
        aria-keyshortcuts={mac ? "Meta+Enter" : "Control+Enter"}
        onClick={() => void requestBuild("manual")}
      >
        <Play className="size-4" aria-hidden />
        {t("workspace.build")}
      </Button>
      <CleanAndRebuild disabled={!current || !!reason} title={reason} />
      {(busy || !!status?.pending) && (
        <Button
          size="sm"
          variant="outline"
          disabled={status?.state === "canceling" && !status.pending}
          onClick={() => void cancelBuild()}
        >
          <Square className="size-3.5" aria-hidden />
          {t("build.cancel")}
        </Button>
      )}
      {status?.pending && (
        <span className="rounded-sm border px-1.5 py-0.5 text-xs text-muted-foreground">
          {t(status.pending === "manual" ? "build.queuedManual" : "build.queuedAuto")}
        </span>
      )}
      <div className="ml-1 flex items-center gap-2 text-xs text-muted-foreground">
        <Switch
          id={autoId}
          checked={!!current?.settings.autoBuild && trusted}
          disabled={!current || !trusted}
          title={trusted ? undefined : t("build.autoNeedsTrust")}
          aria-label={t("workspace.auto")}
          onCheckedChange={(v) => void updateSettings({ autoBuild: v })}
        />
        {!compact && <Label htmlFor={autoId}>{t("workspace.auto")}</Label>}
      </div>
    </>
  );
}

/**
 * "Clean and rebuild" (M4-02): a menu next to Build, enabled exactly when Build
 * is, with a confirmation stating what is cleaned (only the output directory).
 */
function CleanAndRebuild({ disabled, title }: { disabled: boolean; title: string | undefined }) {
  const t = useT();
  const [confirming, setConfirming] = useState(false);
  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            size="sm"
            variant="ghost"
            className="-ml-1 px-1.5"
            disabled={disabled}
            aria-label={t("build.moreActions")}
            title={title ?? t("build.moreActions")}
          >
            <ChevronDown className="size-4" aria-hidden />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          <DropdownMenuItem onSelect={() => setConfirming(true)}>{t("build.cleanRebuild")}</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <Dialog open={confirming} onOpenChange={setConfirming}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("build.cleanTitle")}</DialogTitle>
            <DialogDescription>{t("build.cleanBody")}</DialogDescription>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">{t("build.cleanKeeps")}</p>
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirming(false)}>
              {t("common.cancel")}
            </Button>
            <Button
              onClick={() => {
                setConfirming(false);
                void requestBuild("manual", { clean: true });
              }}
            >
              {t("build.cleanConfirm")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

const STATE_KEYS: Record<BuildStatus["state"], MessageKey> = {
  idle: "build.state.idle",
  queued: "build.state.queued",
  preparing: "build.state.preparing",
  running: "build.state.running",
  validating: "build.state.validating",
  canceling: "build.state.canceling",
};

/** Status bar `Build:` (aria-live: one announcement per state change, not per log line). */
export function BuildStatusItem() {
  const t = useT();
  const status = useBuild((s) => s.status);
  let text = t("status.build");
  if (status) {
    const key =
      status.state === "idle" && status.last
        ? (`build.state.${status.last.status}` as MessageKey)
        : STATE_KEYS[status.state];
    text = t("build.statusLabel").replace("{state}", t(key));
  }
  // Opens the Build log (M4-04); the state is announced, the log lines never are.
  return (
    <button
      type="button"
      className="rounded-sm outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
      title={t("build.showLog")}
      onClick={() => useWorkspaceUi.setState({ bottomVisible: true, bottomTab: "log" })}
    >
      <span aria-live="polite">{text}</span>
    </button>
  );
}

/**
 * Persistent while the Project allows restricted shell-escape (ADR-0015,
 * brief §6): Builds may then run TeX Live's restricted list.
 */
export function ShellEscapeItem() {
  const t = useT();
  const restricted = useWorkspace((s) => s.current?.capabilities.shellEscape === "restricted");
  if (!restricted) return null;
  return (
    <span className="font-medium text-warning" title={t("status.shellEscapeHint")}>
      {t("status.shellEscape")}
    </span>
  );
}

/** The engine of the running Build, otherwise the Project's. */
export function EngineItem() {
  const t = useT();
  const engine = useWorkspace((s) => s.current?.settings.engine);
  const active = useBuild((s) => s.status?.active?.engine);
  const shown = active ?? engine;
  return <span>{shown ? ENGINE_LABELS[shown] : t("status.engine")}</span>;
}

/**
 * Build failures with a message of their own: snapshot limits, files changing
 * mid-copy (M4-02); errors in the document, timeout, no PDF (M4-03).
 */
const FAILURES: Record<string, MessageKey> = {
  LIMIT_EXCEEDED: "build.failed.LIMIT_EXCEEDED",
  CONFLICT: "build.failed.CONFLICT",
  NOT_FOUND: "build.failed.NOT_FOUND",
  PATH_DENIED: "build.failed.PATH_DENIED",
  IO_ERROR: "build.failed.IO_ERROR",
  TOOL_FAILED: "build.failed.TOOL_FAILED",
  TIMEOUT: "build.failed.TIMEOUT",
  ARTIFACT_INVALID: "build.failed.ARTIFACT_INVALID",
  INVALID_ARGUMENT: "build.failed.INVALID_ARGUMENT",
};

/** The text of a failed Build, and whether its fix is in the TeX tools. */
function failureText(
  t: ReturnType<typeof useT>,
  last: Pick<NonNullable<BuildStatus["last"]>, "errorCode" | "failedTool">,
): { text: string; tools: boolean } {
  const tool = last.failedTool;
  // A named tool (missing, or failing to run: Biber on macOS 27…) says which one.
  if (tool && last.errorCode === "TOOL_MISSING")
    return { text: t("build.failed.toolMissing").replace("{tool}", tool), tools: true };
  if (tool && last.errorCode === "TOOL_FAILED")
    return { text: t("build.failed.toolFailed").replace("{tool}", tool), tools: true };
  // Any other code gets the generic notice, naming the code.
  const text =
    last.errorCode && last.errorCode in FAILURES
      ? t(FAILURES[last.errorCode] as MessageKey)
      : t("build.failed.generic").replace("{code}", last.errorCode ?? "—");
  return { text, tools: false };
}

/** The text of a failed Build; also the Problems row of a failure the log doesn't explain (M4-04). */
export function outcomeText(
  t: ReturnType<typeof useT>,
  outcome: { errorCode: string | null; failedTool: string | null },
): string {
  return failureText(t, outcome).text;
}

/** Notices under the toolbar: blocked by unsaved files, refused request, rejected engine, failed snapshot. */
export function useBuildNotices(): {
  key: string;
  text: string;
  tone: "info" | "error";
  action?: { label: string; run(): void };
}[] {
  const t = useT();
  const errorText = useErrorText();
  const openSettings = useOpenSettings();
  const { blocked, error, rejectedProgram, dismiss, status, dismissedFailure } = useBuild();
  const rc = useLatexmkrc();
  const notes: ReturnType<typeof useBuildNotices> = [];
  const last = status?.state === "idle" ? status.last : null;
  if (last?.status === "failed" && last.buildId !== dismissedFailure) {
    const { text, tools } = failureText(t, last);
    notes.push({
      key: "build-failed",
      tone: "error",
      text,
      action: tools
        ? { label: t("build.setupTools"), run: openSettings }
        : { label: t("editor.dismiss"), run: () => useBuild.setState({ dismissedFailure: last.buildId }) },
    });
  }
  if (rc.files.length > 0 && !rc.dismissed)
    notes.push({
      key: "build-latexmkrc",
      tone: "info",
      text: t("build.latexmkrc"),
      action: { label: t("build.moreInfo"), run: () => useLatexmkrc.setState({ info: true }) },
    });
  if (blocked)
    notes.push({
      key: "build-blocked",
      tone: "error",
      text: t("build.blocked").replace("{files}", blocked.join(", ") || "—"),
      action: { label: t("editor.dismiss"), run: dismiss },
    });
  if (error) {
    const tool = typeof error.details?.tool === "string" ? error.details.tool : "";
    const root = typeof error.details?.root === "string" ? error.details.root : "";
    const path = typeof error.details?.path === "string" ? error.details.path : "";
    const text = errorText(error.messageKey).replace("{tool}", tool).replace("{root}", root).replace("{path}", path);
    const action =
      error.messageKey === "build.noMainDocument"
        ? { label: t("build.chooseMain"), run: () => document.getElementById("main-document-select")?.focus() }
        : error.code === "TOOL_MISSING" && error.messageKey === "build.toolMissing"
          ? { label: t("build.setupTools"), run: openSettings }
          : { label: t("editor.dismiss"), run: dismiss };
    notes.push({ key: "build-error", tone: "error", text, action });
  }
  if (rejectedProgram)
    notes.push({
      key: "build-program",
      tone: "info",
      text: t("build.rejectedProgram").replace("{program}", rejectedProgram),
      action: { label: t("editor.dismiss"), run: dismiss },
    });
  return notes;
}

/** "More info" on the `.latexmkrc` notice: why it is ignored, and where it is. */
export function LatexmkrcDialog() {
  const t = useT();
  const { files, info } = useLatexmkrc();
  return (
    <Dialog open={info} onOpenChange={(open) => useLatexmkrc.setState({ info: open })}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("build.latexmkrcTitle")}</DialogTitle>
          <DialogDescription>{t("build.latexmkrcBody")}</DialogDescription>
        </DialogHeader>
        <p className="text-sm text-muted-foreground">
          {t("build.latexmkrcFiles").replace("{files}", files.join(", "))}
        </p>
        <DialogFooter>
          <Button onClick={() => useLatexmkrc.setState({ info: false, dismissed: true })}>
            {t("build.latexmkrcOk")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
