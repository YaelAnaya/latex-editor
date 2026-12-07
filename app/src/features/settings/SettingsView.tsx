import { ArrowLeft } from "lucide-react";
import { useId, useState } from "react";
import { ENGINE_LABELS } from "@/features/build/BuildControls";
import { useErrorText, useT } from "@/shared/i18n/i18n";
import type { MessageKey } from "@/shared/i18n/messages";
import { useSettingsBack } from "@/shared/settings/navigation";
import {
  FONT_SIZE_MAX,
  FONT_SIZE_MIN,
  type LanguagePreference,
  type ThemePreference,
  useSettings,
} from "@/shared/settings/settingsStore";
import { Button } from "@/shared/ui/button";
import { Choice } from "@/shared/ui/choice";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/dialog";
import { Label } from "@/shared/ui/label";
import { Slider } from "@/shared/ui/slider";
import { Switch } from "@/shared/ui/switch";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { ToolchainPanel } from "./ToolchainPanel";

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className="space-y-3 border-b py-5 last:border-b-0">
      <h2 id={id} className="text-base font-medium">
        {title}
      </h2>
      {children}
    </section>
  );
}

function Row({ label, htmlFor, children }: { label: string; htmlFor?: string; children: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4">
      <Label htmlFor={htmlFor}>{label}</Label>
      {children}
    </div>
  );
}

/**
 * Restricted shell-escape (ADR-0015): a Trust capability, so it needs Trust,
 * and turning it on asks a second confirmation first.
 */
function RestrictedShellEscape() {
  const t = useT();
  const id = useId();
  const [confirming, setConfirming] = useState(false);
  const caps = useWorkspace((s) => s.current?.capabilities);
  const set = useWorkspace((s) => s.setRestrictedShellEscape);
  return (
    <>
      <div className="flex items-center justify-between gap-4">
        <div>
          <Label htmlFor={id}>{t("settings.shellEscape")}</Label>
          <p className="text-xs text-muted-foreground">{t("settings.shellEscapeHint")}</p>
        </div>
        <Switch
          id={id}
          checked={caps?.shellEscape === "restricted"}
          disabled={!caps?.build}
          onCheckedChange={(on) => (on ? setConfirming(true) : void set(false))}
        />
      </div>
      <Dialog open={confirming} onOpenChange={setConfirming}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("settings.shellEscapeTitle")}</DialogTitle>
            <DialogDescription>{t("settings.shellEscapeBody")}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirming(false)}>
              {t("common.cancel")}
            </Button>
            <Button
              onClick={() => {
                setConfirming(false);
                void set(true);
              }}
            >
              {t("settings.shellEscapeConfirm")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

/** Project-scoped Build settings (M4-01) and restricted shell-escape (M4-03). */
function ProjectBuildSettings() {
  const t = useT();
  const current = useWorkspace((s) => s.current);
  const update = useWorkspace((s) => s.updateSettings);
  const ids = { engine: useId(), autoSave: useId() };
  if (!current) return <p className="text-muted-foreground">{t("settings.buildHint")}</p>;
  const s = current.settings;
  return (
    <>
      <Row label={t("settings.engine")} htmlFor={ids.engine}>
        <Choice
          id={ids.engine}
          label={t("settings.engine")}
          value={s.engine}
          onChange={(v) => void update({ engine: v as keyof typeof ENGINE_LABELS })}
          options={Object.entries(ENGINE_LABELS).map(([value, label]) => ({ value, label }))}
        />
      </Row>
      <Row label={t("settings.autoSave")} htmlFor={ids.autoSave}>
        <Switch id={ids.autoSave} checked={s.autoSave} onCheckedChange={(v) => void update({ autoSave: v })} />
      </Row>
      <Row label={t("settings.debounce")}>
        <div className="flex w-56 items-center gap-3">
          <Slider
            aria-label={t("settings.debounce")}
            min={300}
            max={3000}
            step={100}
            value={[s.debounceMs]}
            onValueChange={([v]) => v !== undefined && void update({ debounceMs: v })}
          />
          <output className="w-16 text-right whitespace-nowrap tabular-nums">{s.debounceMs} ms</output>
        </div>
      </Row>
      <Row label={t("settings.timeout")}>
        <div className="flex w-56 items-center gap-3">
          <Slider
            aria-label={t("settings.timeout")}
            min={30}
            max={600}
            step={10}
            value={[s.timeoutSeconds]}
            onValueChange={([v]) => v !== undefined && void update({ timeoutSeconds: v })}
          />
          <output className="w-16 text-right whitespace-nowrap tabular-nums">{s.timeoutSeconds} s</output>
        </div>
      </Row>
      <RestrictedShellEscape />
    </>
  );
}

export function SettingsView() {
  const t = useT();
  const back = useSettingsBack();
  const settings = useSettings();
  const errorText = useErrorText();
  const ids = { language: useId(), theme: useId() };
  const themes: [ThemePreference, MessageKey][] = [
    ["system", "settings.theme.system"],
    ["light", "settings.theme.light"],
    ["dark", "settings.theme.dark"],
  ];
  return (
    <div className="flex h-full flex-col">
      <header className="flex h-12 shrink-0 items-center gap-2 border-b bg-surface px-2">
        <Button variant="ghost" size="sm" onClick={back}>
          <ArrowLeft className="size-4" aria-hidden />
          {t("common.back")}
        </Button>
        <h1 className="text-base font-semibold">{t("settings.title")}</h1>
      </header>
      <main className="mx-auto w-full max-w-2xl flex-1 overflow-auto px-6">
        {settings.error && (
          <p role="alert" className="mt-4 rounded-md border border-error/40 px-3 py-2 text-error">
            {t("settings.saveFailed")} {errorText(settings.error.messageKey)}
          </p>
        )}
        <Section title={t("settings.general")}>
          <Row label={t("settings.language")} htmlFor={ids.language}>
            <Choice
              id={ids.language}
              label={t("settings.language")}
              value={settings.language}
              onChange={(v) => void settings.update({ language: v as LanguagePreference })}
              options={[
                { value: "system", label: t("settings.language.system") },
                { value: "es", label: "Español" },
                { value: "en", label: "English" },
              ]}
            />
          </Row>
          <Row label={t("settings.updates")}>
            <span className="text-xs text-muted-foreground">{t("settings.updatesHint")}</span>
          </Row>
        </Section>
        <Section title={t("settings.editor")}>
          <Row label={t("settings.fontSize")}>
            <div className="flex w-56 items-center gap-3">
              <Slider
                aria-label={t("settings.fontSize")}
                min={FONT_SIZE_MIN}
                max={FONT_SIZE_MAX}
                step={1}
                value={[settings.editorFontSize]}
                onValueChange={([v]) => v !== undefined && void settings.update({ editorFontSize: v })}
              />
              <output className="w-12 text-right whitespace-nowrap tabular-nums">{settings.editorFontSize} px</output>
            </div>
          </Row>
        </Section>
        <Section title={t("settings.appearance")}>
          <Row label={t("settings.theme")} htmlFor={ids.theme}>
            <Choice
              id={ids.theme}
              label={t("settings.theme")}
              value={settings.theme}
              onChange={(v) => void settings.update({ theme: v as ThemePreference })}
              options={themes.map(([v, k]) => ({ value: v, label: t(k) }))}
            />
          </Row>
        </Section>
        <Section title={t("settings.build")}>
          <ProjectBuildSettings />
        </Section>
        <Section title={t("settings.toolchain")}>
          <ToolchainPanel />
        </Section>
        <Section title={t("settings.trust")}>
          <p className="text-muted-foreground">{t("settings.trustHint")}</p>
        </Section>
      </main>
    </div>
  );
}
