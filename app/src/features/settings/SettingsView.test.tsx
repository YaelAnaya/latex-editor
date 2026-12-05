import { act, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useSettings } from "@/shared/settings/settingsStore";
import { renderApp } from "@/test-utils";

const update = (patch: Parameters<ReturnType<typeof useSettings.getState>["update"]>[0]) =>
  act(() => useSettings.getState().update(patch));

describe("settings", () => {
  it("applies the theme to <html> and follows changes", async () => {
    renderApp("/settings");
    expect(document.documentElement.dataset.theme).toBe("light");
    await update({ theme: "dark" });
    expect(document.documentElement.dataset.theme).toBe("dark");
  });

  it("switches the UI language and <html lang>", async () => {
    renderApp("/settings");
    await update({ language: "es" });
    expect(screen.getByRole("heading", { level: 1, name: "Ajustes" })).toBeInTheDocument();
    expect(document.documentElement.lang).toBe("es");
  });

  it("clamps the editor font size to 10–24 px and exposes it as a CSS variable", async () => {
    renderApp("/settings");
    await update({ editorFontSize: 40 });
    expect(useSettings.getState().editorFontSize).toBe(24);
    expect(document.documentElement.style.getPropertyValue("--editor-font-size")).toBe("24px");
    expect(screen.getByRole("slider", { name: "Editor font size" })).toHaveAttribute("aria-valuenow", "24");
  });

  it("persists through the backend (settings_update)", async () => {
    const { bridge } = renderApp("/settings");
    await update({ theme: "dark", language: "es" });
    expect(await bridge.invoke("settings_get", {})).toMatchObject({ theme: "dark", language: "es" });
  });

  it("reverts and explains when the backend rejects the change", async () => {
    renderApp("/settings", {
      settings_update: () => {
        throw { code: "IO_ERROR", messageKey: "error.io", retryable: true };
      },
    });
    await update({ theme: "dark" });
    expect(useSettings.getState().theme).toBe("light");
    expect(screen.getByRole("alert")).toHaveTextContent(
      "The setting couldn't be saved. The file couldn't be read or written.",
    );
  });
});
