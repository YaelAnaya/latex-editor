import { useId, useState } from "react";
import { useNavigate } from "react-router";
import { useLocale, useT } from "@/shared/i18n/i18n";
import { Button } from "@/shared/ui/button";
import { Checkbox } from "@/shared/ui/checkbox";
import { Choice } from "@/shared/ui/choice";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { Input } from "@/shared/ui/input";
import { Label } from "@/shared/ui/label";
import { useWorkspace } from "@/shared/workspace/workspaceStore";

/** Create Project from the template (APP_FLOW §2.3): options and summary first, then the native folder dialog. */
export function CreateProjectDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const t = useT();
  const locale = useLocale();
  const navigate = useNavigate();
  const { create, busy } = useWorkspace();
  const [title, setTitle] = useState("");
  const [language, setLanguage] = useState<"es" | "en">(locale);
  const [bibliography, setBibliography] = useState(false);
  const [git, setGit] = useState(false);
  const ids = { title: useId(), language: useId(), bib: useId(), git: useId() };
  const files = ["main.tex", bibliography && "references.bib", git && ".gitignore"].filter(Boolean).join(", ");

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const s = await create({ title: title.trim(), language, bibliography, git }, t("dialog.createTitle"));
    onOpenChange(false);
    if (s) navigate(`/workspace/${s.project.id}`);
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <form onSubmit={(e) => void submit(e)} className="space-y-4">
          <DialogHeader>
            <DialogTitle>{t("create.title")}</DialogTitle>
            <DialogDescription>{t("create.description")}</DialogDescription>
          </DialogHeader>
          <div className="space-y-1">
            <Label htmlFor={ids.title}>{t("create.name")}</Label>
            <Input id={ids.title} value={title} onChange={(e) => setTitle(e.target.value)} maxLength={200} autoFocus />
          </div>
          <div className="flex items-center justify-between gap-4">
            <Label htmlFor={ids.language}>{t("create.language")}</Label>
            <Choice
              id={ids.language}
              label={t("create.language")}
              value={language}
              onChange={(v) => setLanguage(v as "es" | "en")}
              options={[
                { value: "es", label: "Español" },
                { value: "en", label: "English" },
              ]}
              className="w-40"
            />
          </div>
          <div className="flex items-center gap-2">
            <Checkbox id={ids.bib} checked={bibliography} onCheckedChange={(v) => setBibliography(v === true)} />
            <Label htmlFor={ids.bib}>{t("create.bibliography")}</Label>
          </div>
          <div className="flex items-center gap-2">
            <Checkbox id={ids.git} checked={git} onCheckedChange={(v) => setGit(v === true)} />
            <Label htmlFor={ids.git}>{t("create.git")}</Label>
          </div>
          <p className="text-xs text-muted-foreground">{t("create.summary").replace("main.tex", files)}</p>
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={() => onOpenChange(false)}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={busy}>
              {t("create.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
