import { AlertTriangle, CheckCircle2, CircleSlash, RefreshCw } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import type { ToolStatus } from "@/shared/ipc";
import { useToolchain } from "@/shared/toolchain/toolchainStore";
import { Button } from "@/shared/ui/button";
import { Label } from "@/shared/ui/label";

function StateIcon({ state }: { state: ToolStatus["state"] }) {
  if (state === "ready") return <CheckCircle2 className="size-4 text-success" aria-hidden />;
  if (state === "missing") return <CircleSlash className="size-4 text-muted-foreground" aria-hidden />;
  return <AlertTriangle className="size-4 text-warning" aria-hidden />;
}

/** Settings › Tools: detected TeX directory, per-tool state, custom path (APP_FLOW §2.2). */
export function ToolchainPanel() {
  const t = useT();
  const errorText = useErrorText();
  const { report, loading, error, detect, setPath } = useToolchain();
  const [custom, setCustom] = useState("");
  const inputId = useId();

  useEffect(() => {
    if (!report && !loading) void detect();
  }, [report, loading, detect]);

  const stateLabel = (s: ToolStatus["state"]) =>
    s === "ready"
      ? t("toolchain.state.ready")
      : s === "missing"
        ? t("toolchain.state.missing")
        : t("toolchain.state.invalid");

  return (
    <div className="space-y-3" aria-busy={loading}>
      <div className="flex items-center justify-between gap-4">
        <p className="min-w-0 text-sm">
          {report?.texbinDir ? (
            <>
              <span className="text-muted-foreground">{t("toolchain.dir")}: </span>
              <code className="break-all font-mono text-xs">{report.texbinDir}</code>{" "}
              <span className="text-xs text-muted-foreground">
                ({report.source === "configured" ? t("toolchain.source.configured") : t("toolchain.source.default")})
              </span>
            </>
          ) : report ? (
            t("toolchain.none")
          ) : (
            t("toolchain.checking")
          )}
        </p>
        <Button variant="outline" size="sm" onClick={() => void detect()} disabled={loading}>
          <RefreshCw className={loading ? "size-4 animate-spin" : "size-4"} aria-hidden />
          {t("toolchain.revalidate")}
        </Button>
      </div>
      {error && (
        <p role="alert" className="rounded-md border border-error/40 px-3 py-2 text-error">
          {errorText(error.messageKey)}
        </p>
      )}
      {report && (
        <ul aria-label={t("settings.toolchain")} className="divide-y rounded-md border">
          {report.tools.map((tool) => (
            <li key={tool.name} className="flex items-start gap-3 px-3 py-2">
              <StateIcon state={tool.state} />
              <span className="w-24 shrink-0 font-mono text-xs leading-5">{tool.name}</span>
              <span className="w-24 shrink-0 text-xs leading-5">{stateLabel(tool.state)}</span>
              <span className="min-w-0 break-words text-xs leading-5 text-muted-foreground">
                {tool.version ?? tool.reason ?? ""}
              </span>
            </li>
          ))}
        </ul>
      )}
      {report && !report.tools.some((x) => x.name === "latexmk" && x.state === "ready") && (
        <p className="text-xs text-muted-foreground">{t("toolchain.installHint")}</p>
      )}
      <form
        className="flex flex-wrap items-end gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (custom.trim()) void setPath(custom.trim());
        }}
      >
        <div className="flex min-w-64 flex-1 flex-col gap-1">
          <Label htmlFor={inputId}>{t("toolchain.customPath")}</Label>
          <input
            id={inputId}
            value={custom}
            onChange={(e) => setCustom(e.target.value)}
            placeholder="/usr/local/texlive/2026/bin/universal-darwin"
            spellCheck={false}
            autoComplete="off"
            className="h-8 rounded-md border bg-background px-2 font-mono text-xs"
          />
        </div>
        <Button type="submit" size="sm" disabled={loading || !custom.trim()}>
          {t("toolchain.apply")}
        </Button>
        {report?.source === "configured" && (
          <Button type="button" variant="ghost" size="sm" disabled={loading} onClick={() => void setPath(null)}>
            {t("toolchain.useDefault")}
          </Button>
        )}
      </form>
    </div>
  );
}
