import { describe, expect, it } from "vitest";
import { clampFontSize, createSettingsStore, DEFAULT_SETTINGS } from "./settingsStore";

describe("settings store", () => {
  it("clamps font sizes before sending them", () => {
    expect([clampFontSize(3.6), clampFontSize(14.4), clampFontSize(99)]).toEqual([10, 14, 24]);
  });

  it("hydrates from the port and keeps defaults when it fails", async () => {
    const ok = createSettingsStore({
      load: async () => ({ ...DEFAULT_SETTINGS, theme: "dark" }),
      update: async (p) => ({ ...DEFAULT_SETTINGS, ...p }),
    });
    await ok.getState().hydrate();
    expect(ok.getState().theme).toBe("dark");
    const failing = createSettingsStore({ load: () => Promise.reject("boom"), update: () => Promise.reject("boom") });
    await failing.getState().hydrate();
    expect(failing.getState().theme).toBe("system");
    expect(failing.getState().error).toMatchObject({ code: "INTERNAL", messageKey: "error.ipc" });
  });

  it("takes the backend's answer as authoritative", async () => {
    const store = createSettingsStore({
      load: async () => DEFAULT_SETTINGS,
      update: async () => ({ ...DEFAULT_SETTINGS, theme: "light" }),
    });
    await store.getState().update({ theme: "dark" });
    expect(store.getState().theme).toBe("light");
  });
});
