// The editor's navigation UI (M3-04): the context menu for definition,
// references, hover and back/forward (every shortcut has a menu item, UX brief
// §5), and the inline notice for navigation that can't happen (no result, a
// destination outside the Project shown as a plain path, a failed request).
import { useId, useRef, useState } from "react";
import { useArtifacts } from "@/features/pdf/artifactStore";
import { FORWARD_SHORTCUT, useSyncUnavailable } from "@/features/pdf/SyncBar";
import { syncForward } from "@/features/pdf/sync";
import { useT } from "@/shared/i18n/i18n";
import { Button } from "@/shared/ui/button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuLabel,
  ContextMenuSeparator,
  ContextMenuShortcut,
  ContextMenuTrigger,
} from "@/shared/ui/context-menu";
import { showHover } from "./hover";
import {
  goBack,
  goForward,
  goToDefinition,
  lspFor,
  paneView,
  shortcuts,
  useNavHistory,
  useNavNotice,
} from "./navigation";
import { findReferences } from "./references";

/** Inline, polite notice above the editor; the path is text, never a link. */
function NavNoticeBar() {
  const t = useT();
  const notice = useNavNotice((s) => s.notice);
  return (
    // Always mounted (a live region announces what is added to it), empty when there is no notice.
    <div aria-live="polite" className={notice ? "border-b bg-surface px-3 py-1.5 text-xs" : "sr-only"}>
      {notice && (
        <p className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span>{t(notice.key)}</span>
          {notice.path && (
            <code className="rounded bg-muted px-1 font-code break-all text-muted-foreground">{notice.path}</code>
          )}
          <Button
            variant="link"
            size="sm"
            className="h-auto p-0 text-xs"
            onClick={() => useNavNotice.setState({ notice: null })}
          >
            {t("editor.dismiss")}
          </Button>
        </p>
      )}
    </div>
  );
}

const lspEnabled = () => {
  const v = paneView();
  return {
    definition: !!lspFor(v, "definitionProvider")?.enabled,
    references: !!lspFor(v, "referencesProvider")?.enabled,
    hover: !!lspFor(v, "hoverProvider")?.enabled,
  };
};

/** Wraps the editor host: renders the notice before it and the context menu around it. */
export function EditorNavigation({ children }: { children: React.ReactElement }) {
  const t = useT();
  const canBack = useNavHistory((s) => s.back.length > 0);
  const canForward = useNavHistory((s) => s.forward.length > 0);
  const [enabled, setEnabled] = useState({ definition: false, references: false, hover: false });
  // M5-04: forward SyncTeX ("Show in PDF"), unavailable without a PDF or without SyncTeX data.
  const hasPdf = useArtifacts((s) => !!s.status?.lastGood);
  const syncOff = useSyncUnavailable();
  const syncOffId = useId();
  const rightClick = useRef(false);
  const run = (f: (v: NonNullable<ReturnType<typeof paneView>>) => unknown) => () => {
    const v = paneView();
    if (v) f(v);
  };

  return (
    <>
      <NavNoticeBar />
      <ContextMenu onOpenChange={(open) => open && setEnabled(lspEnabled())}>
        <ContextMenuTrigger
          asChild
          onPointerDown={(e) => {
            rightClick.current = e.button === 2 || (e.button === 0 && e.ctrlKey);
          }}
          onContextMenu={(e) => {
            // A right click acts on the clicked word (the keyboard menu key keeps the cursor).
            const v = paneView();
            if (!rightClick.current || !v) return;
            rightClick.current = false;
            const pos = v.posAtCoords({ x: e.clientX, y: e.clientY });
            const sel = v.state.selection.main;
            if (pos !== null && (pos < sel.from || pos > sel.to)) v.dispatch({ selection: { anchor: pos } });
          }}
        >
          {children}
        </ContextMenuTrigger>
        <ContextMenuContent
          aria-label={t("nav.menu")}
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            paneView()?.focus();
          }}
        >
          <ContextMenuItem disabled={!enabled.definition} onSelect={run(goToDefinition)}>
            {t("nav.goToDefinition")}
            <ContextMenuShortcut>{shortcuts.definition}</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuItem disabled={!enabled.references} onSelect={run(findReferences)}>
            {t("nav.findReferences")}
            <ContextMenuShortcut>{shortcuts.references}</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuItem disabled={!enabled.hover} onSelect={run(showHover)}>
            {t("nav.showHover")}
            <ContextMenuShortcut>{shortcuts.hover}</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem
            disabled={!hasPdf || syncOff !== null}
            aria-describedby={syncOff ? syncOffId : undefined}
            onSelect={() => void syncForward(paneView()?.contentDOM ?? null)}
          >
            {t("sync.showInPdf")}
            <ContextMenuShortcut>{FORWARD_SHORTCUT}</ContextMenuShortcut>
          </ContextMenuItem>
          {syncOff && (
            <ContextMenuLabel id={syncOffId} className="max-w-64 text-xs font-normal text-muted-foreground">
              {t(syncOff === "noSyncTex" ? "sync.noFile" : "sync.userUnit")}
            </ContextMenuLabel>
          )}
          <ContextMenuSeparator />
          <ContextMenuItem disabled={!canBack} onSelect={() => void goBack()}>
            {t("nav.back")}
            <ContextMenuShortcut>{shortcuts.back}</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuItem disabled={!canForward} onSelect={() => void goForward()}>
            {t("nav.forward")}
            <ContextMenuShortcut>{shortcuts.forward}</ContextMenuShortcut>
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    </>
  );
}
