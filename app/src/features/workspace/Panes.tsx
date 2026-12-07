import { BuildStatusItem, EngineItem, ShellEscapeItem } from "@/features/build/BuildControls";
import { ProblemsCount, ProblemsPanel } from "@/features/diagnostics/ProblemsPanel";
import { useEditorStatus } from "@/features/editor/statusStore";
import { Explorer } from "@/features/explorer/Explorer";
import { ReferencesPanel } from "@/features/lsp/ReferencesPanel";
import { Outline } from "@/features/outline/Outline";
import { useT } from "@/shared/i18n/i18n";
import { Button } from "@/shared/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/tabs";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { restartLsp, useLsp } from "./useLspStatus";
import { type BottomTab, useWorkspaceUi } from "./workspaceStore";

function Empty({ children }: { children: React.ReactNode }) {
  return <p className="p-4 text-muted-foreground">{children}</p>;
}

export function Sidebar() {
  const t = useT();
  const activity = useWorkspaceUi((s) => s.activity);
  const title = activity === "explorer" ? t("activity.explorer") : t("activity.outline");
  return (
    <aside aria-label={title} className="flex h-full flex-col bg-surface">
      {activity === "explorer" ? <Explorer /> : <Outline />}
    </aside>
  );
}

export function PdfPane() {
  const t = useT();
  return (
    <section aria-label={t("pdf.title")} className="flex h-full flex-col bg-muted">
      <div className="flex h-9 items-center border-b bg-surface px-2 text-xs text-muted-foreground">
        {t("pdf.title")}
      </div>
      <Empty>{t("pdf.empty")}</Empty>
    </section>
  );
}

export function BottomPanel() {
  const t = useT();
  const tab = useWorkspaceUi((s) => s.bottomTab);
  const setTab = useWorkspaceUi((s) => s.setBottomTab);
  return (
    <section aria-label={t("bottom.label")} className="h-full bg-surface">
      <Tabs value={tab} onValueChange={(v) => setTab(v as BottomTab)} className="h-full gap-0">
        <TabsList className="h-9 rounded-none bg-transparent px-1">
          <TabsTrigger value="problems">
            {t("bottom.problems")}
            <ProblemsCount />
          </TabsTrigger>
          <TabsTrigger value="log">{t("bottom.buildLog")}</TabsTrigger>
          <TabsTrigger value="refs">{t("bottom.references")}</TabsTrigger>
        </TabsList>
        <TabsContent value="problems" className="min-h-0">
          <ProblemsPanel />
        </TabsContent>
        <TabsContent value="log">
          <Empty>{t("bottom.buildLogEmpty")}</Empty>
        </TabsContent>
        <TabsContent value="refs" className="min-h-0">
          <ReferencesPanel />
        </TabsContent>
      </Tabs>
    </section>
  );
}

function LspItem() {
  const t = useT();
  const status = useLsp((s) => s.status);
  const projectId = useWorkspace((s) => s.current?.project.id);
  if (!status) return <span>{t("status.texlab")}</span>;
  const label = t("status.texlabState").replace("{state}", t(`lsp.state.${status.state}`));
  const reason = status.reason === "lsp.missing" || status.reason === "lsp.failed" ? t(status.reason) : undefined;
  return (
    <span className="flex items-center gap-1.5" title={reason}>
      <span>{label}</span>
      {status.state === "failed" && status.reason !== "lsp.missing" && projectId && (
        <Button variant="link" size="sm" className="h-auto p-0 text-xs" onClick={() => void restartLsp(projectId)}>
          {t("lsp.restart")}
        </Button>
      )}
    </span>
  );
}

export function StatusBar() {
  const t = useT();
  const st = useEditorStatus();
  const position = st.line
    ? t("status.position").replace("{line}", String(st.line)).replace("{col}", String(st.col))
    : "";
  return (
    <footer className="flex h-6 shrink-0 items-center gap-4 border-t bg-surface px-3 text-xs text-muted-foreground">
      <span>{t("status.git")}</span>
      <LspItem />
      <EngineItem />
      {position && <span>{position}</span>}
      {st.encoding && <span>{st.readOnly ? `${st.encoding} · ${t("status.readOnly")}` : st.encoding}</span>}
      {st.eol && <span>{st.eol}</span>}
      <BuildStatusItem />
      <ShellEscapeItem />
    </footer>
  );
}
