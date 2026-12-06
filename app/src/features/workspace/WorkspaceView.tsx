import { useEffect } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import { Navigate, useParams } from "react-router";
import { EditorPane } from "@/features/editor/EditorPane";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import { localStore } from "@/shared/storage/localStore";
import { Button } from "@/shared/ui/button";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { ActivityRail } from "./ActivityRail";
import { BottomPanel, PdfPane, Sidebar, StatusBar } from "./Panes";
import { Toolbar } from "./Toolbar";
import { TrustDialog } from "./TrustDialog";
import { useCompact } from "./useCompact";
import { useFsWatch } from "./useFsWatch";
import { useWorkspaceUi } from "./workspaceStore";

/** Keyboard-focusable resizer with a 9 px hit area over a 1 px line (brief §2, §5). */
function Resizer({ vertical = false }: { vertical?: boolean }) {
  return (
    <Separator
      className={
        vertical
          ? "relative h-px bg-border outline-none after:absolute after:inset-x-0 after:-top-1 after:-bottom-1 hover:bg-primary focus-visible:bg-primary data-[separator=active]:bg-primary"
          : "relative w-px bg-border outline-none after:absolute after:inset-y-0 after:-left-1 after:-right-1 hover:bg-primary focus-visible:bg-primary data-[separator=active]:bg-primary"
      }
    />
  );
}

/** Persisted layout per group; panels that can be hidden are listed so each combination keeps its sizes. */
function useLayout(id: string, panelIds: string[]) {
  return useDefaultLayout({ id: `latex-editor.layout.${id}`, panelIds, storage: localStore });
}

/** Inline notices under the toolbar (APP_FLOW: prefer banners over dialogs when nothing is blocked). */
function Notices() {
  const t = useT();
  const errorText = useErrorText();
  const { current, error } = useWorkspace();
  if (!current) return null;
  const notes: { key: string; text: string; tone: "info" | "error" }[] = [];
  if (error) notes.push({ key: "error", text: errorText(error.messageKey), tone: "error" });
  if (!current.mainDocument)
    notes.push({
      key: "main",
      text: current.candidates.length > 1 ? t("workspace.chooseMain") : t("workspace.noMain"),
      tone: "info",
    });
  if (!current.capabilities.build && !current.trustPrompt)
    notes.push({ key: "trust", text: t("workspace.untrusted"), tone: "info" });
  if (notes.length === 0) return null;
  return (
    <div className="space-y-px border-b">
      {notes.map((n) => (
        <p
          key={n.key}
          role={n.tone === "error" ? "alert" : "status"}
          className={
            n.tone === "error"
              ? "bg-surface px-3 py-1.5 text-xs text-error"
              : "bg-surface px-3 py-1.5 text-xs text-muted-foreground"
          }
        >
          {n.text}
        </p>
      ))}
    </div>
  );
}

export function WorkspaceView() {
  const { projectId } = useParams();
  const { current, busy, openRecent } = useWorkspace();
  const matches = current?.project.id === projectId;
  // A direct route (dev reload, session restore later) reopens the Project through the backend.
  useEffect(() => {
    if (!matches && projectId && !busy) void openRecent(projectId);
  }, [matches, projectId, busy, openRecent]);
  if (!matches) return busy || !useWorkspace.getState().error ? null : <Navigate to="/" replace />;
  return <WorkspaceShell />;
}

function WorkspaceShell() {
  const t = useT();
  const compact = useCompact();
  const ui = useWorkspaceUi();
  useFsWatch(useWorkspace((s) => s.current?.project.id));

  // Entering compact width collapses the sidebar; state is kept, nothing unmounts the editor model.
  useEffect(() => {
    if (compact) useWorkspaceUi.setState({ sidebarVisible: false });
  }, [compact]);

  const showPdf = compact ? ui.compactPane === "pdf" : ui.pdfVisible;
  const showEditor = !compact || ui.compactPane === "editor";
  const outerIds = ui.sidebarVisible ? ["sidebar", "main"] : ["main"];
  const splitIds = [showEditor && "editor", showPdf && "pdf"].filter(Boolean) as string[];
  const outer = useLayout("outer", outerIds);
  const vertical = useLayout("vertical", ui.bottomVisible ? ["content", "bottom"] : ["content"]);
  const split = useLayout("split", splitIds);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <Toolbar compact={compact} />
      <Notices />
      <TrustDialog />
      <div className="flex min-h-0 flex-1">
        <ActivityRail />
        <Group orientation="horizontal" className="min-w-0 flex-1" {...outer}>
          {ui.sidebarVisible && (
            <>
              <Panel id="sidebar" defaultSize={248} minSize={180} maxSize={420}>
                <Sidebar />
              </Panel>
              <Resizer />
            </>
          )}
          <Panel id="main" minSize={320}>
            <Group orientation="vertical" {...vertical}>
              <Panel id="content" minSize={160}>
                <main className="flex h-full flex-col">
                  {compact && (
                    <fieldset className="m-0 flex gap-1 border-0 border-b bg-surface p-1">
                      <legend className="sr-only">{t("workspace.compactSwitch")}</legend>
                      {(["editor", "pdf"] as const).map((p) => (
                        <Button
                          key={p}
                          size="sm"
                          variant={ui.compactPane === p ? "secondary" : "ghost"}
                          aria-pressed={ui.compactPane === p}
                          onClick={() => ui.setCompactPane(p)}
                        >
                          {p === "editor" ? t("workspace.showEditor") : t("workspace.showPdf")}
                        </Button>
                      ))}
                    </fieldset>
                  )}
                  <Group orientation="horizontal" className="min-h-0 flex-1" {...split}>
                    {showEditor && (
                      <Panel id="editor" defaultSize="50" minSize={320}>
                        <EditorPane />
                      </Panel>
                    )}
                    {showEditor && showPdf && <Resizer />}
                    {showPdf && (
                      <Panel id="pdf" defaultSize="50" minSize={320}>
                        <PdfPane />
                      </Panel>
                    )}
                  </Group>
                </main>
              </Panel>
              {ui.bottomVisible && (
                <>
                  <Resizer vertical />
                  <Panel id="bottom" defaultSize={180} minSize={96} maxSize={420}>
                    <BottomPanel />
                  </Panel>
                </>
              )}
            </Group>
          </Panel>
        </Group>
      </div>
      <StatusBar />
    </div>
  );
}
