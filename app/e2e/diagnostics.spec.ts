import { expect, type Page, test } from "@playwright/test";

// M4-04 against the mock backend: a Build error in the Problems panel (located,
// jumps, turns stale on an edit), an unlocated one, and the Build log tab.
// The real log parser is tested in Rust (domain::logparse, latexmk_real.rs).

async function trackCsp(page: Page) {
  await page.addInitScript(() => {
    (window as unknown as { __csp: string[] }).__csp = [];
    addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __csp: string[] }).__csp.push(`${e.violatedDirective} ${e.blockedURI}`);
    });
  });
}
const cspViolations = (page: Page) => page.evaluate(() => (window as unknown as { __csp: string[] }).__csp);

async function openTrusted(page: Page) {
  await page.getByRole("button", { name: "Open folder" }).click();
  await page.getByRole("button", { name: "Trust and enable tools" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
}
const status = (page: Page) => page.getByRole("contentinfo").getByText(/^Build: /);
const problems = (page: Page) => page.getByRole("listbox", { name: "Problems" });

test.beforeEach(async ({ page }) => {
  await trackCsp(page);
  await page.goto("/");
});

test("diagnostics: a Build error is located, jumps to its line and turns stale on an edit", async ({ page }) => {
  await openTrusted(page);
  await page.getByRole("treeitem", { name: /^capítulos/ }).click();
  await page.getByRole("treeitem", { name: /^intro\.tex/ }).click();
  const editor = page.getByRole("textbox", { name: "Editor: capítulos/intro.tex" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("\\thisMacroDoesNotExist{}");
  await page.getByRole("button", { name: "Build", exact: true }).click();
  await expect(status(page)).toHaveText("Build: failed", { timeout: 5000 });
  const row = problems(page).getByRole("option", { name: /Undefined control sequence/ });
  await expect(row).toBeVisible();
  await expect(row).toHaveAccessibleName("Error: Undefined control sequence., Ln 3, Col 1, Build");
  // Jump from another file.
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  await row.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("tab", { name: /intro\.tex/, selected: true })).toBeVisible();
  await expect(page.getByRole("contentinfo")).toContainText("Ln 3, Col 1");
  // An edit marks it stale.
  await page.keyboard.type("% ");
  await expect(row).toHaveAccessibleName(/Potentially outdated/);
  await expect(page.getByText(/build problems may be outdated/)).toBeVisible();
  // The Build log has the transcript.
  await page.getByRole("tab", { name: "Build log" }).click();
  await expect(page.getByRole("log", { name: "Build log" })).toContainText(
    "./capítulos/intro.tex:3: Undefined control sequence.",
  );
  expect(await cspViolations(page)).toEqual([]);
});

test("diagnostics: a missing \\input is listed without a location or link", async ({ page }) => {
  await openTrusted(page);
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  const editor = page.getByRole("textbox", { name: "Editor: main.tex" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("End");
  await page.keyboard.type("\\input{falta}");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(status(page)).toHaveText("Build: failed", { timeout: 5000 });
  const row = problems(page).getByRole("option", { name: /File `falta\.tex' not found/ });
  await expect(row).toHaveAccessibleName(/, No location, Build$/);
  await expect(problems(page).getByRole("group", { name: /No location/ })).toBeVisible();
  await row.click();
  await expect(page.getByRole("tab", { name: /main\.tex/, selected: true })).toBeVisible();
  expect(await cspViolations(page)).toEqual([]);
});
