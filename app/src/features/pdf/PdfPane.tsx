import { useLocale, useT } from "@/shared/i18n/i18n";
import { useArtifacts } from "./artifactStore";

/**
 * The PDF pane until the viewer lands (M5-01): it names the Last Good Artifact
 * of the active Main Document and says when a new candidate is being opened.
 * Rendering, zoom, search and the stale/failed banners are M5-01/02.
 */
export function PdfPane() {
  const t = useT();
  const locale = useLocale();
  const lastGood = useArtifacts((s) => s.status?.lastGood ?? null);
  const checking = useArtifacts((s) => s.checking);
  const notice = useArtifacts((s) => s.notice);
  const time = (iso: string) => {
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? iso : d.toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
  };
  return (
    <section aria-label={t("pdf.title")} className="flex h-full flex-col bg-muted">
      <div className="flex h-9 items-center border-b bg-surface px-2 text-xs text-muted-foreground">
        {t("pdf.title")}
      </div>
      <div aria-live="polite" className="space-y-1 p-4 text-muted-foreground">
        {lastGood ? (
          <p>{t("pdf.lastGood").replace("{time}", time(lastGood.builtAt))}</p>
        ) : (
          !checking && <p>{t("pdf.empty")}</p>
        )}
        {checking && <p>{t("pdf.checking")}</p>}
        {!checking && notice && <p>{t(notice === "tooLarge" ? "pdf.tooLarge" : "pdf.unreadable")}</p>}
      </div>
    </section>
  );
}
