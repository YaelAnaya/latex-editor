import { describe, expect, it } from "vitest";
import { en, es } from "./messages";

describe("translations", () => {
  it("Spanish provides every key with non-empty text", () => {
    for (const key of Object.keys(en) as (keyof typeof en)[]) {
      expect(es[key], key).toBeTruthy();
    }
    expect(Object.keys(es).sort()).toEqual(Object.keys(en).sort());
  });
});
