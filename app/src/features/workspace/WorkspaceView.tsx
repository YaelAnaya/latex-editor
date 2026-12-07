import { useEffect, useRef } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import { Navigate, useParams } from "react-router";
import { LatexmkrcDialog, useBuildNotices } from "@/features/build/BuildControls";
import { useBuildLogStream } from "@/features/build/buildLog";
import { useAutoBuild, useBuildShortcut, useBuildStatus } from "@/features/build/buildStore";
import { useLatexmkrcCheck } from "@/features/build/latexmkrc";
import { useBuildDiagnosticsStream } from "@/features/diagnostics/buildDiagnostics";
import { EditorPane } from "@/features/editor/EditorPane";
import { useRecovery } from "@/features/editor/recoveryStore";
import { usePdfArtifacts } from "@/features/pdf/artifactStore";
import { useSyncWorkspace } from "@/features/pdf/SyncBar";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import { localStore } from "@/shared/storage/localStore";
import { Button } from "@/shared/ui/button";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { ActivityRail } from "./ActivityRail";
import { BottomPanel, PdfPane, Sidebar, StatusBar } from "./Panes";
import { beginSession } from "./session";
import { Toolbar } from "./Toolbar";
import { TrustDialog } from "./TrustDialog";
import { useCompact } from "./useCompact";
import { useFsWatch } from "./useFsWatch";
import { useLspStatus } from "./useLspStatus";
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
  const postponed = useRecovery((s) => s.postponed.length);
  const buildNotes = useBuildNotices();
  if (!current) return null;
  const notes: { key: string; text: string; tone: "info" | "error"; action?: { label: string; run(): void } }[] = [];
  if (postponed > 0)
    notes.push({
      key: "recovery",
      text: t("recovery.waiting").replace("{count}", String(postponed)),
      tone: "info",
      action: { label: t("recovery.review"), run: () => useRecovery.getState().review() },
    });
  if (error) notes.push({ key: "error", text: errorText(error.messageKey), tone: "error" });
  notes.push(...buildNotes);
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
              : "flex items-center gap-2 bg-surface px-3 py-1.5 text-xs text-muted-foreground"
          }
        >
          {n.text}
          {n.action && (
            <Button variant="link" size="sm" className="h-auto p-0 text-xs" onClick={n.action.run}>
              {n.action.label}
            </Button>
          )}
        </p>
      ))}
    </div>
  );
}

export function WorkspaceView() {
  const { projectId } = useParams();
  const { current, busy, openRecent } = useWorkspace();
  const matches = current?.project.id === projectId;
  // The Project this route was shown (or tried) for: once closed, it isn't reopened behind Welcome.
  const tried = useRef<string | null>(null);
  // A direct route (dev reload) reopens the Project through the backend, once.
  useEffect(() => {
    if (matches || !projectId) {
      tried.current = projectId ?? null;
      return;
    }
    if (!busy && tried.current !== projectId) {
      tried.current = projectId;
      void openRecent(projectId);
    }
  }, [matches, projectId, busy, openRecent]);
  if (!matches) {
    const settled = tried.current === projectId && !busy;
    return settled || useWorkspace.getState().error ? <Navigate to="/" replace /> : null;
  }
  return <WorkspaceShell />;
}

function WorkspaceShell() {
  const t = useT();
  const compact = useCompact();
  const ui = useWorkspaceUi();
  const projectId = useWorkspace((s) => s.current?.project.id);
  const mainDocument = useWorkspace((s) => s.current?.mainDocument ?? null);
  useFsWatch(projectId);
  useLspStatus(projectId);
  useBuildStatus(projectId);
  useAutoBuild(projectId);
  useBuildShortcut();
  useLatexmkrcCheck(projectId, mainDocument);
  usePdfArtifacts(projectId, mainDocument);
  useSyncWorkspace(projectId);
  useBuildLogStream(projectId);
  useBuildDiagnosticsStream(projectId);
  // Tabs, panels and recovered changes come back once per opened Project.
  useEffect(() => {
    if (projectId) void beginSession(projectId);
  }, [projectId]);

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
      <LatexmkrcDialog />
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
