import { expect, type Page, test } from "@playwright/test";

// M3-04 under the strict CSP: hover tooltip (sanitized), F12 + history, references panel.
// The mock bridge answers hover/definition/references for `knuth1984` only (mock-bridge.ts).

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

async function openMain(page: Page) {
  await page.getByRole("button", { name: "Open folder" }).click();
  await page.getByRole("button", { name: "Open for editing only" }).click();
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  await expect(page.getByRole("textbox", { name: "Editor: main.tex" })).toContainText("\\cite{knuth1984}");
}

test.beforeEach(async ({ page }) => {
  await trackCsp(page);
  await page.goto("/");
});

test("hover: the pointer shows sanitized server docs; elsewhere nothing", async ({ page }) => {
  await openMain(page);
  // The on-screen box of "knuth1984" in the editor.
  const box = await page.evaluate(() => {
    const walker = document.createTreeWalker(document.querySelector(".cm-content") as Node, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const i = n.textContent?.indexOf("knuth1984") ?? -1;
      if (i < 0) continue;
      const r = document.createRange();
      r.setStart(n, i);
      r.setEnd(n, i + 9);
      const { x, y, width, height } = r.getBoundingClientRect();
      return { x, y, width, height };
    }
    return null;
  });
  if (!box) throw new Error("knuth1984 not shown");
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  const tip = page.getByRole("tooltip");
  await expect(tip).toContainText("The TeXbook");
  await expect(tip.locator("strong")).toHaveText("knuth1984");
  expect(await tip.locator("script, img, [onerror], [href]").count()).toBe(0);
  await expect(tip.locator("a")).toHaveText("source");
  // Leaving hides it; over other text (where the server has nothing) none appears.
  const explorer = await page.getByRole("complementary", { name: "Explorer" }).boundingBox();
  await page.mouse.move((explorer?.x ?? 0) + 20, (explorer?.y ?? 0) + 200);
  await expect(tip).toHaveCount(0);
  const end = await page.locator(".cm-line", { hasText: "\\end{document}" }).boundingBox();
  await page.mouse.move((end?.x ?? 0) + 30, (end?.y ?? 0) + (end?.height ?? 0) / 2);
  await page.waitForTimeout(800);
  await expect(tip).toHaveCount(0);
  expect(await cspViolations(page)).toEqual([]);
});

test("keyboard: F12, back/forward and the references panel", async ({ page }) => {
  await openMain(page);
  const editor = page.getByRole("textbox", { name: "Editor: main.tex" });
  await page.locator(".cm-line", { hasText: "\\cite{knuth1984}" }).click();
  await page.keyboard.press("End");
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("F12");
  await expect(page.getByRole("tab", { name: /refs\.bib/, selected: true })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Editor: refs.bib" })).toBeFocused();
  await page.keyboard.press("ControlOrMeta+BracketLeft");
  await expect(page.getByRole("tab", { name: /main\.tex/, selected: true })).toBeVisible();
  await expect(editor).toBeFocused();

  await page.keyboard.press("Shift+F12");
  const list = page.getByRole("listbox", { name: "References" });
  await expect(list).toBeFocused();
  await expect(page.getByText("2 reference(s) to “knuth1984” in 2 file(s)")).toBeVisible();
  await expect(list.getByRole("option")).toHaveCount(2);
  await page.keyboard.press("ArrowDown");
  await expect(list.getByRole("option", { selected: true })).toContainText("@book{knuth1984,");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("textbox", { name: "Editor: refs.bib" })).toBeFocused();
  await page.keyboard.press("ControlOrMeta+BracketLeft");
  await expect(editor).toBeFocused();
  await page.keyboard.press("ControlOrMeta+BracketRight");
  await expect(page.getByRole("textbox", { name: "Editor: refs.bib" })).toBeFocused();
  expect(await cspViolations(page)).toEqual([]);
});
