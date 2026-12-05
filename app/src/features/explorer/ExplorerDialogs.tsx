import { useEffect, useId, useState } from "react";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import type { AppError, DeletePreview } from "@/shared/ipc";
import { Button } from "@/shared/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { Input } from "@/shared/ui/input";
import { Label } from "@/shared/ui/label";

/** Name prompt for New file / New folder / Rename. `onSubmit` resolves to an error to show, or null on success. */
export function NameDialog({
  title,
  initial,
  location,
  warning,
  submitLabel,
  onSubmit,
  onClose,
}: {
  title: string;
  initial: string;
  location: string;
  warning?: string;
  submitLabel: string;
  onSubmit: (name: string) => Promise<AppError | null>;
  onClose: () => void;
}) {
  const t = useT();
  const errorText = useErrorText();
  const [name, setName] = useState(initial);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const id = useId();
  const invalid = !name.trim() || name.includes("/") || name.includes("\\") || name === "." || name === "..";
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <form
          className="space-y-4"
          onSubmit={async (e) => {
            e.preventDefault();
            setBusy(true);
            const err = await onSubmit(name.trim());
            setBusy(false);
            if (err) setError(err);
            else onClose();
          }}
        >
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>
              {t("explorer.in")} <code className="font-mono">{location || "/"}</code>
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-1">
            <Label htmlFor={id}>{t("explorer.name")}</Label>
            <Input
              id={id}
              value={name}
              autoFocus
              spellCheck={false}
              autoComplete="off"
              onChange={(e) => {
                setName(e.target.value);
                setError(null);
              }}
              onFocus={(e) => {
                // Select the stem so typing replaces the name but keeps the extension.
                const dot = e.target.value.lastIndexOf(".");
                e.target.setSelectionRange(0, dot > 0 ? dot : e.target.value.length);
              }}
            />
          </div>
          {warning && <p className="text-xs text-warning">{warning}</p>}
          {error && (
            <p role="alert" className="text-xs text-error">
              {errorText(error.messageKey)}
            </p>
          )}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={invalid || busy}>
              {submitLabel}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Confirms a delete by listing what goes (APP_FLOW §3); blocked while files inside have unsaved changes. */
export function DeleteDialog({
  path,
  loadPreview,
  dirty,
  onConfirm,
  onClose,
}: {
  path: string;
  loadPreview: () => Promise<DeletePreview | AppError>;
  dirty: string[];
  onConfirm: (expected: number) => Promise<AppError | null>;
  onClose: () => void;
}) {
  const t = useT();
  const errorText = useErrorText();
  const [preview, setPreview] = useState<DeletePreview | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    void loadPreview().then((r) => ("total" in r ? setPreview(r) : setError(r)));
  }, [loadPreview]);
  const shown = preview?.paths.slice(0, 50) ?? [];
  const more = (preview?.total ?? 0) - shown.length;
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("explorer.deleteTitle")}</DialogTitle>
          <DialogDescription>{dirty.length ? t("explorer.dirtyBlock") : t("explorer.deleteBody")}</DialogDescription>
        </DialogHeader>
        {dirty.length > 0 ? (
          <ul className="max-h-48 overflow-auto rounded-md border p-2 font-mono text-xs">
            {dirty.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        ) : (
          preview && (
            <ul aria-label={path} className="max-h-48 overflow-auto rounded-md border p-2 font-mono text-xs">
              {shown.map((p) => (
                <li key={p}>{p}</li>
              ))}
              {more > 0 && (
                <li className="text-muted-foreground">{t("explorer.deleteMore").replace("{n}", String(more))}</li>
              )}
            </ul>
          )
        )}
        {error && (
          <p role="alert" className="text-xs text-error">
            {errorText(error.messageKey)}
          </p>
        )}
        <DialogFooter>
          <Button variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="destructive"
            disabled={!preview || dirty.length > 0 || busy}
            onClick={async () => {
              if (!preview) return;
              setBusy(true);
              const err = await onConfirm(preview.total);
              setBusy(false);
              if (err) setError(err);
              else onClose();
            }}
          >
            {t("explorer.deleteConfirm").replace("{n}", String(preview?.total ?? 0))}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
