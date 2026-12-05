import { ArrowLeft } from "lucide-react";
import { useId } from "react";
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
import { Label } from "@/shared/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/select";
import { Slider } from "@/shared/ui/slider";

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
            <Select
              value={settings.language}
              onValueChange={(v) => void settings.update({ language: v as LanguagePreference })}
            >
              <SelectTrigger id={ids.language} className="w-48">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="system">{t("settings.language.system")}</SelectItem>
                <SelectItem value="es">Español</SelectItem>
                <SelectItem value="en">English</SelectItem>
              </SelectContent>
            </Select>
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
            <Select value={settings.theme} onValueChange={(v) => void settings.update({ theme: v as ThemePreference })}>
              <SelectTrigger id={ids.theme} className="w-48">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {themes.map(([v, k]) => (
                  <SelectItem key={v} value={v}>
                    {t(k)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </Row>
        </Section>
        <Section title={t("settings.toolchain")}>
          <p className="text-muted-foreground">{t("settings.toolchainHint")}</p>
        </Section>
        <Section title={t("settings.trust")}>
          <p className="text-muted-foreground">{t("settings.trustHint")}</p>
        </Section>
      </main>
    </div>
  );
}
