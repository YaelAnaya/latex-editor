import { describe, expect, it } from "vitest";
import { hasPlaceholder, requiredPackages, wrapEquation } from "../src/equation";

describe("placeholder guard", () => {
  it("detects MathLive placeholders", () => {
    expect(hasPlaceholder("\\frac{a}{\\placeholder{}}")).toBe(true);
    expect(hasPlaceholder("\\frac{a}{b}")).toBe(false);
  });
});

describe("equation wrappers", () => {
  it("inline, display and numbered equation", () => {
    expect(wrapEquation(" x^2 ", "inline")).toBe("\\(x^2\\)");
    expect(wrapEquation("x^2", "display")).toBe("\\[\nx^2\n\\]");
    expect(wrapEquation("x^2", "equation")).toBe("\\begin{equation}\nx^2\n\\end{equation}");
  });

  it("warns about amsmath/amssymb, never inserts them", () => {
    expect(requiredPackages("\\frac{a}{b}")).toEqual([]);
    expect(requiredPackages("\\begin{pmatrix}a\\end{pmatrix}")).toEqual(["amsmath"]);
    expect(requiredPackages("\\mathbb{R}")).toEqual(["amssymb"]);
  });
});
