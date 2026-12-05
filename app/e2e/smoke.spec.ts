import { expect, type Page, test } from "@playwright/test";

// Records CSP violations so every test can assert the strict policy holds.
async function trackCsp(page: Page) {
  await page.addInitScript(() => {
    (window as unknown as { __csp: string[] }).__csp = [];
    addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __csp: string[] }).__csp.push(
        `${e.violatedDirective} ${e.blockedURI} ${e.sourceFile}:${e.lineNumber}`,
      );
    });
  });
}
const cspViolations = (page: Page) => page.evaluate(() => (window as unknown as { __csp: string[] }).__csp);

test.beforeEach(async ({ page }) => {
  await trackCsp(page);
  await page.goto("/");
});

test("settings: theme and language through the real Select popovers", async ({ page }) => {
  await page.getByRole("button", { name: "Settings" }).click();
  await page.getByRole("combobox", { name: "Theme" }).click();
  await page.getByRole("option", { name: "Dark" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.getByRole("combobox", { name: "Language" }).click();
  await page.getByRole("option", { name: "Español" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Ajustes" })).toBeVisible();
  // Keyboard on the font size slider.
  await page.getByRole("slider", { name: "Tamaño de letra del editor" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("slider", { name: "Tamaño de letra del editor" })).toHaveAttribute("aria-valuenow", "15");
  await page.getByRole("button", { name: "Volver" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "LaTeX Editor" })).toBeVisible();
  expect(await cspViolations(page)).toEqual([]);
});

test("workspace: keyboard resizing, panel toggles and tooltips", async ({ page }) => {
  await page.getByRole("button", { name: /Preview workspace/ }).click();
  await expect(page.getByRole("toolbar", { name: "Workspace toolbar" })).toBeVisible();
  const sidebar = page.getByRole("complementary", { name: "Explorer" });
  const before = (await sidebar.boundingBox())?.width ?? 0;
  expect(Math.round(before)).toBe(248);
  const resizer = page.getByRole("separator").first();
  await resizer.focus();
  for (let i = 0; i < 5; i++) await page.keyboard.press("ArrowRight");
  const after = (await sidebar.boundingBox())?.width ?? 0;
  expect(after).toBeGreaterThan(before);
  await page.getByRole("button", { name: "Show or hide the bottom panel" }).hover();
  await expect(page.getByRole("tooltip")).toHaveText("Show or hide the bottom panel");
  await page.getByRole("button", { name: "Show or hide the bottom panel" }).click();
  await expect(page.getByRole("region", { name: "Bottom panel" })).toHaveCount(0);
  await expect(page.getByRole("tab", { name: "Problems" })).toHaveCount(0);
  expect(await cspViolations(page)).toEqual([]);
});

test("workspace at the 900×600 minimum switches between editor and PDF", async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 600 });
  await page.getByRole("button", { name: /Preview workspace/ }).click();
  await expect(page.getByRole("complementary")).toHaveCount(0);
  await page.getByRole("button", { name: "PDF", exact: true }).click();
  await expect(page.getByRole("region", { name: "PDF" })).toBeVisible();
  await expect(page.getByRole("region", { name: "Editor" })).toHaveCount(0);
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth);
  expect(overflow).toBe(false);
  expect(await cspViolations(page)).toEqual([]);
});
