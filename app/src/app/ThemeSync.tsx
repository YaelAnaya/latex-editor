import { useEffect, useState } from "react";
import { useLocale } from "@/shared/i18n/i18n";
import { useSettings } from "@/shared/settings/settingsStore";

function prefersDark(): boolean {
  return globalThis.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false;
}

/** Applies theme, language and editor font size to <html>; follows the OS when the theme is "system". */
export function ThemeSync() {
  const theme = useSettings((s) => s.theme);
  const fontSize = useSettings((s) => s.editorFontSize);
  const locale = useLocale();
  const [osDark, setOsDark] = useState(prefersDark);

  useEffect(() => {
    const mq = globalThis.matchMedia?.("(prefers-color-scheme: dark)");
    if (!mq) return;
    const onChange = () => setOsDark(mq.matches);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);

  useEffect(() => {
    const root = document.documentElement;
    root.dataset.theme = theme === "system" ? (osDark ? "dark" : "light") : theme;
    root.lang = locale;
    root.style.setProperty("--editor-font-size", `${fontSize}px`);
  }, [theme, osDark, locale, fontSize]);

  return null;
}
