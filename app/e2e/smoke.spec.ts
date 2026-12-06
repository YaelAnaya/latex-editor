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

test("settings: theme and language through the choice menus", async ({ page }) => {
  await page.getByRole("button", { name: "Settings" }).click();
  await page.getByRole("button", { name: "Theme: System" }).click();
  await page.getByRole("menuitemradio", { name: "Dark" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.getByRole("button", { name: "Language: System default" }).click();
  await page.getByRole("menuitemradio", { name: "Español" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Ajustes" })).toBeVisible();
  // Keyboard on the font size slider.
  await page.getByRole("slider", { name: "Tamaño de letra del editor" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("slider", { name: "Tamaño de letra del editor" })).toHaveAttribute("aria-valuenow", "15");
  await page.getByRole("button", { name: "Volver" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "LaTeX Editor" })).toBeVisible();
  expect(await cspViolations(page)).toEqual([]);
});

async function openDemo(page: Page) {
  await page.getByRole("button", { name: "Open folder" }).click();
  await expect(page.getByRole("dialog", { name: "Do you trust this folder?" })).toBeVisible();
  await page.getByRole("button", { name: "Open for editing only" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
}

test("create project dialog and trust dialog under the strict CSP", async ({ page }) => {
  await page.getByRole("button", { name: "Create project" }).click();
  await page.getByLabel("Title").fill("Mi tesis");
  await page.getByRole("checkbox", { name: "Add a bibliography (references.bib)" }).click();
  await expect(page.getByRole("dialog", { name: "Create project" })).toContainText("main.tex, references.bib");
  await page.getByRole("button", { name: "Choose folder and create" }).click();
  await expect(page.getByRole("toolbar", { name: "Workspace toolbar" })).toBeVisible();
  await page.getByRole("button", { name: /Mi tesis/ }).click();
  await page.getByRole("menuitem", { name: "Close project" }).click();
  await expect(page.getByRole("button", { name: "Open Mi tesis" })).toBeVisible();
  await openDemo(page);
  await expect(page.getByText("Editing only: tools are disabled for this Project.")).toBeVisible();
  expect(await cspViolations(page)).toEqual([]);
});

test("editor: open a file from the Explorer, type, switch tabs under the strict CSP", async ({ page }) => {
  await openDemo(page);
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  await expect(page.getByRole("tab", { name: /main\.tex/, selected: true })).toBeVisible();
  const editor = page.getByRole("textbox", { name: "Editor: main.tex" });
  await expect(editor).toContainText("\\documentclass{article}");
  await editor.click();
  await page.keyboard.press("End");
  await page.keyboard.type(" % escrito");
  await expect(
    page.getByRole("tab", { name: /main\.tex/ }).getByRole("img", { name: "unsaved changes" }),
  ).toBeVisible();
  await page.getByRole("treeitem", { name: /^refs\.bib/ }).click();
  await expect(page.getByRole("textbox", { name: "Editor: refs.bib" })).toContainText("@book{knuth1984");
  await page.getByRole("tab", { name: /main\.tex/ }).click();
  await expect(page.getByRole("textbox", { name: "Editor: main.tex" })).toContainText("% escrito");
  await expect(page.getByRole("contentinfo")).toContainText("UTF-8");
  expect(await cspViolations(page)).toEqual([]);
});

test("save: Cmd+S, external-edit conflict and Compare under the strict CSP", async ({ page }) => {
  await openDemo(page);
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  const main = page.getByRole("textbox", { name: "Editor: main.tex" });
  await main.click();
  await page.keyboard.type("% guardado ");
  const dirtyMark = page.getByRole("tab", { name: /main\.tex/ }).getByRole("img", { name: "unsaved changes" });
  await expect(dirtyMark).toBeVisible();
  await page.keyboard.press("ControlOrMeta+s");
  await expect(dirtyMark).toHaveCount(0);
  // The mock changes externo.tex on disk right after it is read.
  await page.getByRole("treeitem", { name: /^externo\.tex/ }).click();
  await page.getByRole("textbox", { name: "Editor: externo.tex" }).click();
  await page.keyboard.type("Mío. ");
  await page.keyboard.press("ControlOrMeta+s");
  const dialog = page.getByRole("dialog", { name: "File changed on disk" });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Compare" }).click();
  await expect(dialog.getByRole("textbox", { name: "On disk" })).toContainText("Versión editada fuera");
  await expect(dialog.getByRole("textbox", { name: "Your copy" })).toContainText("Mío.");
  await dialog.getByRole("button", { name: "Keep my copy" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByRole("tab", { name: /externo\.tex/ }).getByRole("img", { name: "unsaved changes" }),
  ).toHaveCount(0);
  expect(await cspViolations(page)).toEqual([]);
});

test("workspace: keyboard resizing, panel toggles and tooltips", async ({ page }) => {
  await openDemo(page);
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
  await openDemo(page);
  await expect(page.getByRole("complementary")).toHaveCount(0);
  await page.getByRole("button", { name: "PDF", exact: true }).click();
  await expect(page.getByRole("region", { name: "PDF" })).toBeVisible();
  await expect(page.getByRole("region", { name: "Editor" })).toHaveCount(0);
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth);
  expect(overflow).toBe(false);
  expect(await cspViolations(page)).toEqual([]);
});

test("completion: the popup opens on typing and Ctrl+Space and accepts with Enter under the strict CSP", async ({
  page,
}) => {
  await openDemo(page);
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  const editor = page.getByRole("textbox", { name: "Editor: main.tex" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("\n\\sec");
  const list = page.getByRole("listbox");
  await expect(list).toBeVisible();
  await expect(list.getByRole("option", { name: /^section/ })).toBeVisible();
  // CodeMirror ignores an accept within its interaction delay (75 ms) after the list opens.
  await page.waitForTimeout(150);
  await page.keyboard.press("Enter");
  await expect(editor).toContainText("\\section");
  await expect(list).toHaveCount(0);
  await page.keyboard.type(" ");
  await page.keyboard.press("Control+Space");
  await expect(page.getByRole("listbox")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("listbox")).toHaveCount(0);
  expect(await cspViolations(page)).toEqual([]);
});
