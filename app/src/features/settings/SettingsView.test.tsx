import { act, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useSettings } from "@/shared/settings/settingsStore";
import { renderApp } from "@/test-utils";

describe("settings", () => {
  it("applies the theme to <html> and follows changes", () => {
    renderApp("/settings");
    expect(document.documentElement.dataset.theme).toBe("light");
    act(() => useSettings.getState().update({ theme: "dark" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
  });

  it("switches the UI language and <html lang>", () => {
    renderApp("/settings");
    act(() => useSettings.getState().update({ language: "es" }));
    expect(screen.getByRole("heading", { level: 1, name: "Ajustes" })).toBeInTheDocument();
    expect(document.documentElement.lang).toBe("es");
  });

  it("clamps the editor font size to 10–24 px and exposes it as a CSS variable", () => {
    renderApp("/settings");
    act(() => useSettings.getState().update({ editorFontSize: 40 }));
    expect(useSettings.getState().editorFontSize).toBe(24);
    expect(document.documentElement.style.getPropertyValue("--editor-font-size")).toBe("24px");
    expect(screen.getByRole("slider", { name: "Editor font size" })).toHaveAttribute("aria-valuenow", "24");
  });

  it("persists settings", () => {
    renderApp("/settings");
    act(() => useSettings.getState().update({ theme: "dark", language: "es" }));
    expect(JSON.parse(localStorage.getItem("latex-editor.settings.v1") ?? "{}")).toMatchObject({
      theme: "dark",
      language: "es",
    });
  });
});
