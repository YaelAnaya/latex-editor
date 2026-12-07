import { ChevronDown, ChevronUp, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { isMac } from "@/features/lsp/navigation";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import type { AppError, SyncLocation } from "@/shared/ipc";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { IconButton } from "@/shared/ui/icon-button";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { useArtifacts } from "./artifactStore";
import {
  artifactChanged,
  chooseLocation,
  clearSync,
  cycleAlternative,
  dismissChooser,
  dismissMessage,
  originElement,
  resetSync,
  type SyncMessage,
  saveAndBuild,
  syncForward,
  unavailableReason,
  useSync,
} from "./sync";

/** Ctrl/Cmd+Shift+Enter (UX brief §5): forward SyncTeX from the editor's cursor. */
export const FORWARD_SHORTCUT = isMac ? "⌘⇧↩" : "Ctrl+Shift+Enter";
export const FORWARD_KEYS = isMac ? "Meta+Shift+Enter" : "Control+Shift+Enter";
/** F4 / Shift+F4: next and previous forward location (F3 and F8 are CodeMirror's). */
export const NEXT_KEYS = "F4";
export const PREV_KEYS = "Shift+F4";
/** Shown in the tooltips: on a Mac laptop the function keys need fn. */
const NEXT_LABEL = isMac ? "F4 (fn+F4)" : "F4";
const PREV_LABEL = isMac ? "⇧F4 (fn+⇧F4)" : "Shift+F4";

/** The id of the visible explanation when sync is unavailable (the actions point at it, `aria-describedby`). */
export const SYNC_UNAVAILABLE_ID = "pdf-sync-unavailable";

/** Why sync is off for the PDF on screen, if it is (`hasSyncTex: false`, a /UserUnit other than 1). */
export function useSyncUnavailable() {
  const lastGood = useArtifacts((s) => s.status?.lastGood ?? null);
  const blocked = useSync((s) => s.unitBlocked);
  return unavailableReason(lastGood, blocked);
}

const isDialog = (t: EventTarget | null) =>
  t instanceof Element && t.closest('[role="dialog"],[role="alertdialog"],[role="menu"]') !== null;

/**
 * Workspace-wide SyncTeX keys and lifetime (M5-04): Ctrl/Cmd+Shift+Enter
 * syncs forward from anywhere in the Workspace (bound in the capture phase,
 * like Build's Ctrl/Cmd+Enter, which ignores Shift; CodeMirror has no
 * Shift-Mod-Enter); F4 / Shift+F4 move between the locations of a result;
 * an Escape nobody else used clears the highlight and the notice. A new Last
 * Good Artifact (or another Main Document) clears what referred to the old
 * one; closing the Workspace clears everything.
 */
export function useSyncWorkspace(projectId: string | undefined) {
  useEffect(() => {
    resetSync();
    if (!projectId) return;
    // The Last Good Artifact or the Main Document changed: in-flight answers and results go.
    const keyOf = (s: ReturnType<typeof useArtifacts.getState>) =>
      `${s.status?.mainDocument ?? ""}\n${s.status?.lastGood?.id ?? ""}`;
    let last = keyOf(useArtifacts.getState());
    const off = useArtifacts.subscribe((s) => {
      const key = keyOf(s);
      if (key === last) return;
      last = key;
      artifactChanged(s.status?.lastGood?.id ?? null);
    });
    return () => {
      off();
      resetSync();
    };
  }, [projectId]);

  useEffect(() => {
    const onCapture = (e: KeyboardEvent) => {
      if (e.key !== "Enter" || !(e.metaKey || e.ctrlKey) || !e.shiftKey || e.altKey || e.isComposing) return;
      if (isDialog(e.target) || !useWorkspace.getState().current) return;
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) void syncForward();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || isDialog(e.target)) return;
      const { highlight, message } = useSync.getState();
      if (e.key === "F4" && !e.metaKey && !e.ctrlKey && !e.altKey && highlight && highlight.boxes.length > 1) {
        e.preventDefault();
        cycleAlternative(e.shiftKey ? -1 : 1);
      } else if (e.key === "Escape" && (highlight || message)) {
        clearSync();
      }
    };
    window.addEventListener("keydown", onCapture, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onCapture, true);
      window.removeEventListener("keydown", onKey);
    };
  }, []);
}

/** `{tool}` / `{path}` of an error's details in its message. */
function errorMessage(text: string, e: AppError) {
  const d = e.details ?? {};
  return text
    .replace("{tool}", () => (typeof d.tool === "string" ? d.tool : "synctex"))
    .replace("{path}", () => (typeof d.path === "string" ? d.path : ""));
}

/**
 * The PDF pane's SyncTeX bar (M5-04): the explanation when sync is
 * unavailable, the notices (different revision with Save and build, no match,
 * outside the page, no selection) in a polite live region, the "1 of 3"
 * alternatives control, an sr-only polite region with the results ("Page 2,
 * match 1 of 3"; "chapters/intro.tex, line 12") and the chooser of source
 * locations. Nothing here takes the focus by itself; after a notice's action
 * or the chooser the focus goes back where the action started.
 */
export function SyncBar() {
  const t = useT();
  const errorText = useErrorText();
  const unavailable = useSyncUnavailable();
  const message = useSync((s) => s.message);
  const nonce = useSync((s) => s.messageNonce);
  const highlight = useSync((s) => s.highlight);
  const announcement = useSync((s) => s.announcement);
  const chooser = useSync((s) => s.chooser);
  /** The location chosen in the chooser: the jump runs once the dialog has closed. */
  const picked = useRef<{ location: SyncLocation; artifactId: string } | null>(null);

  const text = (m: SyncMessage): string => {
    switch (m.kind) {
      case "stale":
        return t("sync.differentRevision");
      case "notInBuild":
        return t("sync.notInPdf");
      case "deleted":
        return t("sync.deletedSinceBuild");
      case "noMatch":
        return t(m.direction === "pdf" ? "sync.noMatchPdf" : "sync.noMatchSource");
      case "outside":
        return t("sync.outside");
      case "noSelection":
        return t("sync.noSelection");
      case "noSource":
        return t("sync.noSource");
      case "noPdf":
        return t("sync.noPdf");
      case "unavailable":
        return t(m.reason === "noSyncTex" ? "sync.noFile" : "sync.userUnit");
      case "error":
        return errorMessage(errorText(m.error.messageKey), m.error);
    }
  };

  const said =
    announcement?.kind === "match"
      ? announcement.total > 1
        ? t("sync.match")
            .replace("{page}", () => String(announcement.page))
            .replace("{index}", () => String(announcement.index))
            .replace("{total}", () => String(announcement.total))
        : t("sync.matchOne").replace("{page}", () => String(announcement.page))
      : announcement?.kind === "source"
        ? t("sync.source")
            .replace("{path}", () => announcement.path)
            .replace("{line}", () => String(announcement.line))
        : "";
  const total = highlight?.boxes.length ?? 0;

  return (
    <>
      {unavailable && (
        <p id={SYNC_UNAVAILABLE_ID} className="shrink-0 border-b bg-surface px-3 py-1.5 text-xs text-muted-foreground">
          {t(unavailable === "noSyncTex" ? "sync.noFile" : "sync.userUnit")}
        </p>
      )}
      {/* Always mounted: a live region announces what is added to it. */}
      <div aria-live="polite" data-sync-message="" className="shrink-0 text-sm">
        {message && (
          <div
            key={nonce}
            data-sync-kind={message.kind}
            className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b bg-surface px-3 py-1.5 text-foreground"
          >
            <p className="min-w-0 flex-1">{text(message)}</p>
            {message.kind === "stale" && (
              <Button size="sm" variant="outline" onClick={saveAndBuild}>
                {t("sync.saveAndBuild")}
              </Button>
            )}
            <IconButton label={t("sync.dismiss")} onClick={dismissMessage} className="size-7">
              <X aria-hidden />
            </IconButton>
          </div>
        )}
      </div>
      {total > 1 && highlight && (
        // biome-ignore lint/a11y/useSemanticElements: a group of controls, not a form fieldset.
        <div
          role="group"
          aria-label={t("sync.alternatives")}
          className="flex shrink-0 items-center gap-1 border-b bg-surface px-2 py-0.5 text-xs text-muted-foreground"
        >
          <span className="tabular-nums" data-sync-count="">
            {t("sync.matchCount")
              .replace("{index}", () => String(highlight.current + 1))
              .replace("{total}", () => String(total))}
          </span>
          <IconButton
            label={t("sync.prevMatch")}
            aria-keyshortcuts={PREV_KEYS}
            shortcut={PREV_LABEL}
            className="size-7"
            onClick={() => cycleAlternative(-1)}
          >
            <ChevronUp aria-hidden />
          </IconButton>
          <IconButton
            label={t("sync.nextMatch")}
            aria-keyshortcuts={NEXT_KEYS}
            shortcut={NEXT_LABEL}
            className="size-7"
            onClick={() => cycleAlternative(1)}
          >
            <ChevronDown aria-hidden />
          </IconButton>
        </div>
      )}
      <div aria-live="polite" className="sr-only" data-sync-announcement="">
        {said && <p key={announcement?.nonce}>{said}</p>}
      </div>
      <Dialog open={chooser !== null} onOpenChange={(o) => !o && dismissChooser()}>
        <DialogContent
          className="sm:max-w-md"
          onCloseAutoFocus={(e) => {
            // A choice jumps now that the dialog (which keeps the focus while open) is gone, so the
            // editor gets the focus; a cancel goes back where the action started.
            e.preventDefault();
            const choice = picked.current;
            picked.current = null;
            if (choice) {
              void chooseLocation(choice.location, choice.artifactId);
              return;
            }
            const back = originElement();
            if (back?.isConnected) back.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("sync.chooserTitle")}</DialogTitle>
            <DialogDescription>{t("sync.chooserBody")}</DialogDescription>
          </DialogHeader>
          <ul className="space-y-1">
            {chooser?.locations.map((l) => (
              <li key={`${l.path}:${l.line}`}>
                <Button
                  variant="ghost"
                  className="h-auto w-full justify-start px-2 py-1.5 text-left font-normal"
                  onClick={() => {
                    if (chooser) picked.current = { location: l, artifactId: chooser.artifactId };
                    dismissChooser();
                  }}
                >
                  {t("sync.source")
                    .replace("{path}", () => l.path)
                    .replace("{line}", () => String(l.line))}
                </Button>
              </li>
            ))}
          </ul>
        </DialogContent>
      </Dialog>
    </>
  );
}
