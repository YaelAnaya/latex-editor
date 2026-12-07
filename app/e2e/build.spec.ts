import { expect, type Page, test } from "@playwright/test";

// M4-01 against the mock backend: save-all guard → build, Cancel while busy,
// the Ctrl/Cmd+Enter shortcut and the blocked case; M4-03 close flow and restricted
// shell-escape. Real compilation is tested in Rust (crates/infrastructure/tests/latexmk_real.rs).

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

test.beforeEach(async ({ page }) => {
  await trackCsp(page);
  await page.goto("/");
});

test("build: Ctrl/Cmd+Enter saves all, builds without inserting a line, Cancel while busy", async ({ page }) => {
  await openTrusted(page);
  await expect(status(page)).toHaveText("Build: idle");
  await expect(page.getByRole("contentinfo")).toContainText("pdfLaTeX");
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  const editor = page.getByRole("textbox", { name: "Editor: main.tex" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.type("% compilado");
  const lines = await editor.locator(".cm-line").count();
  const dirtyMark = page.getByRole("tab", { name: /main\.tex/ }).getByRole("img", { name: "unsaved changes" });
  await expect(dirtyMark).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Enter");
  // Saved first, and the shortcut never reached CodeMirror's Mod-Enter (insert blank line).
  await expect(dirtyMark).toHaveCount(0);
  await expect(editor.locator(".cm-line")).toHaveCount(lines);
  await expect(editor.locator(".cm-line").first()).toHaveText("% compilado\\documentclass{article}");
  await expect(status(page)).toHaveText(/Build: (preparing…|running…)/);
  await page.getByRole("button", { name: "Cancel build" }).click();
  await expect(status(page)).toHaveText("Build: canceled");
  await expect(page.getByRole("button", { name: "Cancel build" })).toHaveCount(0);
  // A second request during a Build queues.
  await page.getByRole("button", { name: "Build", exact: true }).click();
  await expect(status(page)).toHaveText("Build: running…");
  await page.getByRole("button", { name: "Build", exact: true }).click();
  await expect(page.getByText("Build queued")).toBeVisible();
  await expect(page.getByText("Build queued")).toHaveCount(0, { timeout: 5000 });
  await expect(status(page)).toHaveText("Build: succeeded", { timeout: 5000 });
  expect(await cspViolations(page)).toEqual([]);
});

test("build: a file that can't be saved blocks the build and is named", async ({ page }) => {
  await openTrusted(page);
  // The mock changes externo.tex on disk right after it is read: saving it conflicts.
  await page.getByRole("treeitem", { name: /^externo\.tex/ }).click();
  await page.getByRole("textbox", { name: "Editor: externo.tex" }).click();
  await page.keyboard.type("Mío. ");
  await page.getByRole("button", { name: "Build", exact: true }).click();
  await expect(page.getByText("The build didn't start: these files couldn't be saved: externo.tex.")).toBeVisible();
  await expect(page.getByRole("dialog", { name: "File changed on disk" })).toBeVisible();
  await expect(status(page)).toHaveText("Build: idle");
  expect(await cspViolations(page)).toEqual([]);
});

test("build: without Trust the controls are disabled", async ({ page }) => {
  await page.getByRole("button", { name: "Open folder" }).click();
  await page.getByRole("button", { name: "Open for editing only" }).click();
  await expect(page.getByRole("button", { name: "Build", exact: true })).toBeDisabled();
  await expect(page.getByRole("switch", { name: "Auto build" })).toBeDisabled();
});

test("build: Clean and rebuild confirms what is cleaned, then builds (M4-02)", async ({ page }) => {
  await openTrusted(page);
  await expect(status(page)).toHaveText("Build: idle");
  await page.getByRole("button", { name: "More build actions" }).click();
  await page.getByRole("menuitem", { name: "Clean and rebuild…" }).click();
  const dialog = page.getByRole("dialog", { name: "Clean and rebuild?" });
  await expect(dialog).toContainText(".aux, .bbl, .toc, .log");
  await expect(dialog).toContainText("Your Project files and the PDF you already have aren't changed.");
  await dialog.getByRole("button", { name: "Clean and rebuild" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(status(page)).toHaveText(/Build: (preparing…|running…)/);
  await expect(status(page)).toHaveText("Build: succeeded", { timeout: 5000 });
  expect(await cspViolations(page)).toEqual([]);
});

test("build: without Trust Clean and rebuild is disabled too", async ({ page }) => {
  await page.getByRole("button", { name: "Open folder" }).click();
  await page.getByRole("button", { name: "Open for editing only" }).click();
  await expect(page.getByRole("button", { name: "More build actions" })).toBeDisabled();
});

test("build: closing during a Build offers Keep editing / Cancel build and close (M4-03)", async ({ page }) => {
  // The mock Build stays running until canceled: no race with its 1.2 s timing.
  await page.evaluate(() => {
    (globalThis as { __LATEX_EDITOR_MOCK_HOLD_BUILD__?: boolean }).__LATEX_EDITOR_MOCK_HOLD_BUILD__ = true;
  });
  await openTrusted(page);
  await page.getByRole("button", { name: "Build", exact: true }).click();
  await expect(status(page)).toHaveText(/Build: (preparing…|running…)/);
  const closeProject = async () => {
    await page.getByRole("button", { name: /Demo/ }).click();
    await page.getByRole("menuitem", { name: "Close project" }).click();
  };
  await closeProject();
  const dialog = page.getByRole("dialog", { name: "A build is running" });
  await dialog.getByRole("button", { name: "Keep editing" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(status(page)).toHaveText("Build: running…");
  await closeProject();
  await page
    .getByRole("dialog", { name: "A build is running" })
    .getByRole("button", { name: "Cancel build and close" })
    .click();
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible();
  expect(await cspViolations(page)).toEqual([]);
});

test("build: restricted shell-escape needs a second confirmation and stays in the status bar (M4-03)", async ({
  page,
}) => {
  await openTrusted(page);
  await page.getByRole("button", { name: "Settings" }).click();
  await page.getByRole("switch", { name: "Restricted shell-escape" }).click();
  const confirm = page.getByRole("dialog", { name: "Allow restricted shell-escape?" });
  await confirm.getByRole("button", { name: "Allow restricted shell-escape" }).click();
  await expect(page.getByRole("switch", { name: "Restricted shell-escape" })).toBeChecked();
  await page.getByRole("button", { name: "Back" }).click();
  await expect(page.getByRole("contentinfo").getByText("Restricted shell-escape")).toBeVisible();
  expect(await cspViolations(page)).toEqual([]);
});
