import { describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS, sanitize } from "./settingsStore";

describe("sanitize", () => {
  it("falls back to defaults for unknown or corrupt values", () => {
    expect(sanitize(null)).toEqual(DEFAULT_SETTINGS);
    expect(sanitize({ theme: "neon", language: "fr", editorFontSize: "big" })).toEqual(DEFAULT_SETTINGS);
    expect(sanitize({ theme: "dark", language: "es", editorFontSize: 3.6 })).toEqual({
      theme: "dark",
      language: "es",
      editorFontSize: 10,
    });
  });
});
