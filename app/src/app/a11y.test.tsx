import axe from "axe-core";
import { describe, expect, it } from "vitest";
import { renderApp, renderWorkspace } from "@/test-utils";

// color-contrast needs real layout; contrast is checked against the brief's token table instead.
const options: axe.RunOptions = { rules: { "color-contrast": { enabled: false } } };

describe("accessibility (axe)", () => {
  for (const path of ["/", "/workspace", "/settings"]) {
    it(`${path} has no violations`, async () => {
      const { container } = path === "/workspace" ? await renderWorkspace() : renderApp(path);
      const r = await axe.run(container, options);
      expect(r.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`)).toEqual([]);
    });
  }
});
