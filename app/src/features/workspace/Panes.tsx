import { FileText } from "lucide-react";
import { useT } from "@/shared/i18n/i18n";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/tabs";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { useWorkspaceUi } from "./workspaceStore";

function Empty({ children }: { children: React.ReactNode }) {
  return <p className="p-4 text-muted-foreground">{children}</p>;
}

/** Until the file tree (M2-02): say what is open instead of looking empty. */
function ExplorerPlaceholder() {
  const t = useT();
  const current = useWorkspace((s) => s.current);
  if (!current) return <Empty>{t("explorer.empty")}</Empty>;
  return (
    <div className="space-y-2 p-3 text-xs">
      <p className="font-medium break-words">{current.project.displayName}</p>
      <p className="break-all text-muted-foreground">{current.project.rootPath}</p>
      {current.mainDocument && (
        <p>
          <span className="text-muted-foreground">{t("explorer.mainDocument")}: </span>
          <code className="font-mono">{current.mainDocument}</code>
        </p>
      )}
      <p className="text-muted-foreground">{t("explorer.pending")}</p>
    </div>
  );
}

export function Sidebar() {
  const t = useT();
  const activity = useWorkspaceUi((s) => s.activity);
  const title = activity === "explorer" ? t("activity.explorer") : t("activity.outline");
  return (
    <aside aria-label={title} className="flex h-full flex-col bg-surface">
      <h2 className="flex h-9 items-center px-3 text-xs font-semibold tracking-wide text-muted-foreground uppercase">
        {title}
      </h2>
      {activity === "explorer" ? <ExplorerPlaceholder /> : <Empty>{t("outline.empty")}</Empty>}
    </aside>
  );
}

export function EditorPane() {
  const t = useT();
  return (
    <section aria-label={t("workspace.showEditor")} className="flex h-full flex-col bg-background">
      <div className="flex h-9 items-center border-b px-2 text-xs text-muted-foreground">
        <FileText className="mr-1 size-4" aria-hidden />—
      </div>
      <div className="flex-1 font-mono text-[length:var(--editor-font-size)]">
        <Empty>{t("editor.pending")}</Empty>
      </div>
    </section>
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
  return (
    <section aria-label={t("bottom.label")} className="h-full bg-surface">
      <Tabs defaultValue="problems" className="h-full gap-0">
        <TabsList className="h-9 rounded-none bg-transparent px-1">
          <TabsTrigger value="problems">{t("bottom.problems")}</TabsTrigger>
          <TabsTrigger value="log">{t("bottom.buildLog")}</TabsTrigger>
          <TabsTrigger value="refs">{t("bottom.references")}</TabsTrigger>
        </TabsList>
        <TabsContent value="problems">
          <Empty>{t("bottom.problemsEmpty")}</Empty>
        </TabsContent>
        <TabsContent value="log">
          <Empty>{t("bottom.buildLogEmpty")}</Empty>
        </TabsContent>
        <TabsContent value="refs">
          <Empty>{t("bottom.referencesEmpty")}</Empty>
        </TabsContent>
      </Tabs>
    </section>
  );
}

export function StatusBar() {
  const t = useT();
  const items = [
    "status.git",
    "status.texlab",
    "status.engine",
    "status.position",
    "status.encoding",
    "status.build",
  ] as const;
  return (
    <footer className="flex h-6 shrink-0 items-center gap-4 border-t bg-surface px-3 text-xs text-muted-foreground">
      {items.map((k) => (
        <span key={k} aria-live={k === "status.build" ? "polite" : undefined}>
          {t(k)}
        </span>
      ))}
    </footer>
  );
}
