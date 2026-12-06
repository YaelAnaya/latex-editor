import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { FileText, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import { cn } from "@/shared/lib/utils";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { ConflictDialog } from "./ConflictDialog";
import { nonceExtension, reconfigureTheme } from "./cm/setup";
import { useEditor } from "./editorStore";
import { getBuffer, isDark, labelExtension, publishStatus, setContentLabel, setShownView } from "./registry";
import { useEditorStatus } from "./statusStore";

const baseName = (p: string) => p.slice(p.lastIndexOf("/") + 1);

/** Tabs + one CodeMirror view whose state is swapped per tab (cursor, undo and scroll survive). */
export function EditorPane() {
  const t = useT();
  const errorText = useErrorText();
  const projectId = useWorkspace((s) => s.current?.project.id);
  const { tabs, active, revision, error, notice, activate, close, reset, convertToUtf8, clearError, clearNotice } =
    useEditor();
  const dirty = useBuffers((s) => s.dirty);
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const shown = useRef<string | null>(null);
  const [confirmClose, setConfirmClose] = useState<string | null>(null);
  const [confirmConvert, setConfirmConvert] = useState<string | null>(null);

  // A different Project: drop every buffer.
  // biome-ignore lint/correctness/useExhaustiveDependencies: projectId is the trigger, not a value read inside.
  useEffect(() => {
    reset();
  }, [projectId, reset]);

  // Cmd/Ctrl+S saves the active file, Cmd/Ctrl+Shift+S saves all (wherever the focus is in the Workspace).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.key.toLowerCase() !== "s") return;
      e.preventDefault();
      const { save, saveAll } = useEditor.getState();
      void (e.shiftKey ? saveAll() : save());
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // One EditorView for the pane's lifetime (the label is localized once; tabs carry their own).
  // biome-ignore lint/correctness/useExhaustiveDependencies: recreating the view on language change would drop the active state.
  useEffect(() => {
    if (!host.current) return;
    setContentLabel(t("editor.label"));
    const v = new EditorView({
      parent: host.current,
      state: EditorState.create({ extensions: [labelExtension(), nonceExtension] }),
    });
    view.current = v;
    setShownView(v);
    const mo = new MutationObserver(() => reconfigureTheme(v, isDark()));
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    return () => {
      mo.disconnect();
      setShownView(null);
      v.destroy();
      view.current = null;
      shown.current = null;
    };
  }, []);

  // Swap the view's state when the active tab (or its buffer) changes.
  // biome-ignore lint/correctness/useExhaustiveDependencies: revision forces a swap when the active buffer is replaced.
  useEffect(() => {
    const v = view.current;
    if (!v) return;
    const prev = shown.current ? getBuffer(shown.current) : undefined;
    if (prev && prev.state.doc === v.state.doc) {
      prev.state = v.state;
      prev.scrollTop = v.scrollDOM.scrollTop;
    }
    const next = active ? getBuffer(active) : undefined;
    shown.current = next ? active : null;
    if (!next) {
      useEditorStatus.getState().clear();
      v.dom.hidden = true;
      return;
    }
    v.dom.hidden = false;
    v.setState(next.state);
    reconfigureTheme(v, isDark());
    publishStatus(v.state, next.snapshot);
    requestAnimationFrame(() => {
      v.scrollDOM.scrollTop = next.scrollTop;
      v.focus();
    });
  }, [active, revision]);

  const activeBuffer = active ? getBuffer(active) : undefined;
  const readOnly = activeBuffer?.snapshot.readOnly === "non-utf8";

  return (
    <section aria-label={t("workspace.showEditor")} className="flex h-full min-h-0 flex-col bg-background">
      <div
        role="tablist"
        aria-label={t("editor.tabs")}
        className="flex h-9 shrink-0 items-stretch overflow-x-auto border-b bg-surface"
      >
        {tabs.map((path) => {
          const selected = path === active;
          const isDirty = dirty.has(path);
          return (
            <div
              key={path}
              className={cn("group flex items-center border-r", selected ? "bg-background" : "text-muted-foreground")}
            >
              <button
                type="button"
                role="tab"
                aria-selected={selected}
                title={path}
                onClick={() => activate(path)}
                className="flex h-full items-center gap-1.5 pr-1 pl-3 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
              >
                <FileText className="size-3.5" aria-hidden />
                {baseName(path)}
                {isDirty && (
                  <span className="size-2 rounded-full bg-foreground" role="img" aria-label={t("explorer.dirty")} />
                )}
              </button>
              <button
                type="button"
                aria-label={`${t("editor.close")} ${baseName(path)}`}
                onClick={() => (close(path) ? undefined : setConfirmClose(path))}
                className="mr-1 rounded p-0.5 opacity-60 hover:bg-muted hover:opacity-100 focus-visible:opacity-100"
              >
                <X className="size-3.5" aria-hidden />
              </button>
            </div>
          );
        })}
      </div>
      {error && (
        <p role="alert" className="flex items-center gap-2 border-b bg-surface px-3 py-1.5 text-xs text-error">
          {errorText(error.messageKey)}
          <Button variant="link" size="sm" className="h-auto p-0 text-xs" onClick={clearError}>
            {t("editor.dismiss")}
          </Button>
        </p>
      )}
      {notice && (
        <p role="status" className="flex items-center gap-2 border-b bg-surface px-3 py-1.5 text-xs">
          {notice.key === "editor.eolNormalized"
            ? t(notice.key).replace("{file}", baseName(notice.file)).replace("{eol}", notice.eol)
            : t(notice.key).replace("{count}", String(notice.count))}
          <Button variant="link" size="sm" className="h-auto p-0 text-xs" onClick={clearNotice}>
            {t("editor.dismiss")}
          </Button>
        </p>
      )}
      {readOnly && active && (
        <p role="status" className="flex items-center gap-2 border-b bg-surface px-3 py-1.5 text-xs">
          {t("editor.nonUtf8").replace("{encoding}", activeBuffer?.snapshot.encoding ?? "")}
          <Button variant="outline" size="sm" className="h-6 text-xs" onClick={() => setConfirmConvert(active)}>
            {t("editor.convert")}
          </Button>
        </p>
      )}
      <div ref={host} className="min-h-0 flex-1 overflow-hidden [&_.cm-editor]:h-full" />
      {tabs.length === 0 && (
        <p className="absolute p-4 text-muted-foreground" aria-live="polite">
          {t("editor.empty")}
        </p>
      )}

      <Dialog open={!!confirmClose} onOpenChange={(o) => !o && setConfirmClose(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("editor.discardTitle")}</DialogTitle>
            <DialogDescription>
              {t("editor.discardBody").replace("{file}", confirmClose ? baseName(confirmClose) : "")}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setConfirmClose(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                if (confirmClose) close(confirmClose, true);
                setConfirmClose(null);
              }}
            >
              {t("editor.discard")}
            </Button>
            <Button
              onClick={async () => {
                const path = confirmClose;
                setConfirmClose(null);
                if (path && (await useEditor.getState().save(path))) close(path);
              }}
            >
              {t("editor.saveAndClose")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={!!confirmConvert} onOpenChange={(o) => !o && setConfirmConvert(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("editor.convertTitle")}</DialogTitle>
            <DialogDescription>{t("editor.convertBody")}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setConfirmConvert(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              onClick={async () => {
                if (confirmConvert) await convertToUtf8(confirmConvert);
                setConfirmConvert(null);
              }}
            >
              {t("editor.convert")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <ConflictDialog />
    </section>
  );
}
