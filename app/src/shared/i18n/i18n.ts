import { useSettings } from "@/shared/settings/settingsStore";
import { en, es, type MessageKey } from "./messages";

export type Locale = "en" | "es";
const catalogs: Record<Locale, Record<MessageKey, string>> = { en, es };

export function systemLocale(): Locale {
  const lang = globalThis.navigator?.language?.toLowerCase() ?? "en";
  return lang.startsWith("es") ? "es" : "en";
}

export function useLocale(): Locale {
  const pref = useSettings((s) => s.language);
  return pref === "system" ? systemLocale() : pref;
}

export function useT(): (key: MessageKey) => string {
  const catalog = catalogs[useLocale()];
  return (key) => catalog[key];
}

/** Text for an AppError's messageKey; unknown keys fall back to the generic internal error. */
export function useErrorText(): (messageKey: string) => string {
  const t = useT();
  return (messageKey) => (messageKey in en ? t(messageKey as MessageKey) : t("error.internal"));
}
