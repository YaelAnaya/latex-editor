import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, type Page, test } from "@playwright/test";

// The PDF viewer's toolbar, search, text layer, links, export, persisted
// position and banners (M5-02) against the mock backend, with the real PDF.js
// in WebKit under the app's CSP. The Rust side (export safety, viewer state
// validation, URL allowlist) is tested in crates/*.

type Probe = {
  __csp: string[];
  __console: string[];
  __LATEX_EDITOR_MOCK_ACKS__: string[];
  __LATEX_EDITOR_MOCK_OPENED_URLS__: string[];
  __LATEX_EDITOR_MOCK_EXPORTS__: { artifactId: string; suggested: string }[];
  __LATEX_EDITOR_MOCK_EXPORT__?: string | null;
  __LATEX_EDITOR_MOCK_HOLD_BUILD__?: boolean;
  __LATEX_EDITOR_MOCK_DISK__: { write(path: string, text: string): void };
  /** Frames in which no painted canvas was visible in the pages' view (sampled while armed). */
  __blankFrames: number;
  __watchFrames: boolean;
};

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as Probe;
    w.__csp = [];
    w.__console = [];
    w.__LATEX_EDITOR_MOCK_ACKS__ = [];
    w.__LATEX_EDITOR_MOCK_OPENED_URLS__ = [];
    w.__LATEX_EDITOR_MOCK_EXPORTS__ = [];
    w.__blankFrames = 0;
    w.__watchFrames = false;
    addEventListener("securitypolicyviolation", (e) => {
      w.__csp.push(`${e.violatedDirective} ${e.blockedURI}`);
    });
    // Every frame while armed: is some painted canvas of a visible view inside the scroller's box?
    const tick = () => {
      if (w.__watchFrames) {
        const el = document.querySelector<HTMLElement>('[role="document"][aria-label="PDF pages"]');
        const view = el?.getBoundingClientRect();
        const shown = [...document.querySelectorAll<HTMLCanvasElement>("[data-page] canvas")].some((c) => {
          if (!view || getComputedStyle(c).visibility === "hidden") return false;
          const r = c.getBoundingClientRect();
          return c.width > 0 && r.bottom > view.top && r.top < view.bottom;
        });
        if (!shown) w.__blankFrames += 1;
      }
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
  page.on("console", (m) => {
    void page
      .evaluate((t) => (window as unknown as Probe).__console?.push(t), `${m.type()}: ${m.text()}`)
      .catch(() => {});
  });
  page.on("pageerror", (e) => {
    void page
      .evaluate((t) => (window as unknown as Probe).__console?.push(t), `pageerror: ${e.message}`)
      .catch(() => {});
  });
});

const probe = <K extends keyof Probe>(page: Page, key: K) =>
  page.evaluate((k) => (window as unknown as Probe)[k], key) as Promise<Probe[K]>;

async function openTrusted(page: Page) {
  await page.goto("/");
  await page.getByRole("button", { name: "Open folder" }).click();
  await page.getByRole("button", { name: "Trust and enable tools" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
}

const status = (page: Page) => page.getByRole("contentinfo").getByText(/^Build: /);
const pdfPane = (page: Page) => page.getByRole("region", { name: "PDF" });
const pages = (page: Page) => pdfPane(page).getByRole("document", { name: "PDF pages" });
const toolbar = (page: Page) => pdfPane(page).getByRole("toolbar", { name: "PDF toolbar" });
const pageField = (page: Page) => toolbar(page).getByRole("textbox", { name: /^Page, 1 to / });
/** The visible "k of n" / "No matches" of the search bar. */
const searchCount = (page: Page) => pdfPane(page).getByRole("search").locator("[data-search-count]");
const pageBox = (page: Page, n: number) => pdfPane(page).locator(`[data-page="${n}"]`);

async function build(page: Page) {
  await page.getByRole("button", { name: "Build", exact: true }).click();
}

/** Adds `lines` at the top of a file (mock markers shape the next Build's PDF). */
async function prepend(page: Page, path: string, ...lines: string[]) {
  const name = path.slice(path.lastIndexOf("/") + 1);
  if (path.includes("/")) {
    const folder = path.slice(0, path.indexOf("/"));
    const item = page.getByRole("treeitem", { name: new RegExp(`^${name.replace(".", "\\.")}`) });
    if (!(await item.isVisible())) await page.getByRole("treeitem", { name: new RegExp(`^${folder}`) }).click();
  }
  await page.getByRole("treeitem", { name: new RegExp(`^${name.replace(".", "\\.")}`) }).click();
  await page.getByRole("textbox", { name: `Editor: ${path}` }).click();
  await page.keyboard.press("ControlOrMeta+Home");
  for (const line of lines) {
    await page.keyboard.type(line);
    await page.keyboard.press("Enter");
  }
}
const prependToMain = (page: Page, ...lines: string[]) => prepend(page, "main.tex", ...lines);

/** Deletes the first line of the open editor. */
async function dropFirstLine(page: Page, path: string) {
  await page.getByRole("textbox", { name: `Editor: ${path}` }).click();
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Backspace");
}

async function painted(page: Page, n: number, timeout = 15_000) {
  await expect(pageBox(page, n)).toHaveAttribute("data-state", "rendered", { timeout });
}

/** The pages' scroll position and where page `n` starts and how tall it is. */
const geometry = (page: Page, n: number) =>
  pages(page).evaluate((el, n) => {
    const box = el.querySelector<HTMLElement>(`[data-page="${n}"]:not(.invisible *)`);
    return {
      scrollTop: el.scrollTop,
      top: Number.parseFloat(box?.style.top ?? "0"),
      height: Number.parseFloat(box?.style.height ?? "0"),
    };
  }, n);

async function scrollToOffset(page: Page, n: number, offset: number) {
  const g = await geometry(page, n);
  await pages(page).evaluate(
    (el, top) => {
      el.scrollTop = top;
    },
    g.top + offset * g.height,
  );
  await expect(pageField(page)).toHaveValue(String(n));
}

async function zoomTo(page: Page, percent: string) {
  const value = toolbar(page).getByText(/^\d+%$/);
  for (let i = 0; i < 10 && (await value.textContent()) !== percent; i++) {
    const now = Number.parseInt((await value.textContent()) ?? "0", 10);
    await toolbar(page)
      .getByRole("button", { name: now < Number.parseInt(percent, 10) ? "Zoom in" : "Zoom out" })
      .click();
  }
  await expect(value).toHaveText(percent);
}

async function expectCleanConsole(page: Page) {
  expect(await probe(page, "__csp")).toEqual([]);
  const log = await probe(page, "__console");
  expect(log.filter((l) => /RenderingCancelled|TextLayer task cancelled|pageerror|Unable to load/.test(l))).toEqual([]);
}

test("pdf toolbar and search, keyboard only: toolbar arrows, page field, zoom keys, Cmd/Ctrl+F, Enter/Shift+Enter, Escape", async ({
  page,
}) => {
  await openTrusted(page);
  await prependToMain(page, "% mock: pdf-pages=5", "% mock: pdf-text=Alpha beta alpha");
  await build(page);
  await painted(page, 1);

  // Tab reaches the toolbar (one stop): from the pages, Shift+Tab lands on its tabbable item.
  const prev = toolbar(page).getByRole("button", { name: "Previous page" });
  const next = toolbar(page).getByRole("button", { name: "Next page" });
  await pages(page).focus();
  await page.keyboard.press("Shift+Tab");
  await expect(prev).toBeFocused();
  const tabbable = await toolbar(page).evaluate(
    (bar) => [...bar.querySelectorAll<HTMLElement>("[data-roving]")].filter((e) => e.tabIndex === 0).length,
  );
  expect(tabbable).toBe(1);
  // Unavailable on page 1, yet it keeps the focus (aria-disabled): Enter does nothing.
  await expect(prev).toHaveAttribute("aria-disabled", "true");
  await page.keyboard.press("Enter");
  await expect(prev).toBeFocused();
  await expect(pageField(page)).toHaveValue("1");
  await page.keyboard.press("ArrowRight");
  await expect(pageField(page)).toBeFocused();
  await expect(pageField(page)).toHaveAccessibleName("Page, 1 to 5");
  // Arrows: the caret first (the field's text is selected), then the next control.
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await expect(toolbar(page).getByRole("button", { name: "Next page" })).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(toolbar(page).getByRole("button", { name: "Zoom out" })).toBeFocused();
  // The last control is SyncTeX's "Go to source from selected point" (M5-04).
  const last = toolbar(page).getByRole("button", { name: "Go to source from selected point" });
  await page.keyboard.press("End");
  await expect(last).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(prev).toBeFocused(); // wraps
  await page.keyboard.press("ArrowLeft");
  await expect(last).toBeFocused();
  await page.keyboard.press("Home");
  await expect(prev).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(pageField(page)).toBeFocused();
  // The field's text is selected: the first Left collapses the caret to its start, the second moves on.
  await page.keyboard.press("ArrowLeft");
  await expect(pageField(page)).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(prev).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(pageField(page)).toBeFocused();

  // The page field: Enter jumps, values are clamped, anything else is ignored.
  await page.keyboard.type("3");
  await page.keyboard.press("Enter");
  await expect(pageField(page)).toHaveValue("3");
  await painted(page, 3);
  const g3 = await geometry(page, 3);
  expect(Math.abs(g3.scrollTop - g3.top)).toBeLessThan(1);
  await pageField(page).fill("99");
  await page.keyboard.press("Enter");
  await expect(pageField(page)).toHaveValue("5");
  // Next page on the last page: unavailable, the focus stays on it.
  await page.keyboard.press("ArrowRight");
  await expect(next).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(next).toHaveAttribute("aria-disabled", "true");
  await expect(next).toBeFocused();
  await expect(pageField(page)).toHaveValue("5");
  await page.keyboard.press("ArrowLeft");
  await expect(pageField(page)).toBeFocused();
  await pageField(page).fill("abc");
  await page.keyboard.press("Enter");
  await expect(pageField(page)).toHaveValue("5");
  await pageField(page).fill("3");
  await page.keyboard.press("Enter");
  await expect(pageField(page)).toHaveValue("3");

  // Zoom keys inside the pane: one step at a time, clamped at 25 %.
  const value = toolbar(page).getByText(/^\d+%$/);
  const before = Number.parseInt((await value.textContent()) ?? "0", 10);
  await page.keyboard.press("ControlOrMeta+Equal");
  const up = Number.parseInt((await value.textContent()) ?? "0", 10);
  expect([25, 50, 75, 100, 125, 150, 200, 300, 400]).toContain(up);
  expect(up).toBeGreaterThan(before);
  await page.keyboard.press("ControlOrMeta+Minus");
  await expect(value).not.toHaveText(`${up}%`);
  await page.keyboard.press("ControlOrMeta+0");
  await expect(value).toHaveText("100%");
  for (let i = 0; i < 6; i++) await page.keyboard.press("ControlOrMeta+Minus");
  await expect(value).toHaveText("25%");
  await page.keyboard.press("ControlOrMeta+0");
  await expect(value).toHaveText("100%");
  await expect(pageField(page)).toHaveValue("3");
  // The zoom buttons pressed past 25 % and 400 % keep the focus.
  const zoomOutButton = toolbar(page).getByRole("button", { name: "Zoom out" });
  const zoomInButton = toolbar(page).getByRole("button", { name: "Zoom in" });
  await zoomOutButton.focus();
  for (let i = 0; i < 5; i++) await page.keyboard.press("Enter");
  await expect(value).toHaveText("25%");
  await expect(zoomOutButton).toHaveAttribute("aria-disabled", "true");
  await expect(zoomOutButton).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(zoomInButton).toBeFocused();
  for (let i = 0; i < 9; i++) await page.keyboard.press("Enter");
  await expect(value).toHaveText("400%");
  await expect(zoomInButton).toHaveAttribute("aria-disabled", "true");
  await expect(zoomInButton).toBeFocused();
  await page.keyboard.press("ControlOrMeta+0");
  await expect(value).toHaveText("100%");
  await pageField(page).fill("3");
  await pageField(page).press("Enter");
  await expect(pageField(page)).toHaveValue("3");

  // Tab leaves the toolbar for the pages; arrows scroll them; the focus ring shows.
  await page.keyboard.press("Tab");
  await expect(pages(page)).toBeFocused();
  expect(await pages(page).evaluate((el) => getComputedStyle(el).outlineStyle)).not.toBe("none");
  const top = (await geometry(page, 3)).scrollTop;
  await page.keyboard.press("ArrowDown");
  await expect.poll(async () => (await geometry(page, 3)).scrollTop).toBe(top + 40);
  await page.keyboard.press("PageDown");
  await expect.poll(async () => (await geometry(page, 3)).scrollTop).toBeGreaterThan(top + 400);
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("Home");
  await expect.poll(async () => (await geometry(page, 1)).scrollTop).toBe(0);
  await pageField(page).fill("3");
  await pageField(page).press("Enter");
  await expect
    .poll(async () => {
      const g = await geometry(page, 3);
      return Math.abs(g.scrollTop - g.top) < 1;
    })
    .toBe(true);
  await pages(page).focus();

  // Cmd/Ctrl+F in the pane opens the PDF search (the editor keeps CodeMirror's).
  await page.keyboard.press("ControlOrMeta+f");
  const search = pdfPane(page).getByRole("searchbox", { name: "Search the PDF" });
  await expect(search).toBeFocused();
  await page.keyboard.type("ALPHA");
  // Two per page, 10 in all; the first one at or after page 3 is current.
  const count = searchCount(page);
  await expect(count).toHaveText("5 of 10");
  await expect(pageBox(page, 3).locator(".textLayer .highlight.selected")).toHaveCount(1);
  await expect(pageBox(page, 3).locator(".textLayer .highlight")).toHaveCount(2);
  await page.keyboard.press("Enter");
  await expect(count).toHaveText("6 of 10");
  await page.keyboard.press("Enter");
  await expect(count).toHaveText("7 of 10");
  await expect(pageField(page)).toHaveValue("4");
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.press("Shift+Enter");
  await expect(count).toHaveText("5 of 10");
  // The count is announced politely.
  // Announced politely once the search is done (a separate live region, not at every page searched).
  await expect(pdfPane(page).getByRole("search").locator('[aria-live="polite"]')).toHaveText("5 of 10");
  // Escape closes the search and gives the focus back to the pages; the highlights go.
  await page.keyboard.press("Escape");
  await expect(search).toHaveCount(0);
  await expect(pages(page)).toBeFocused();
  await expect(pdfPane(page).locator(".textLayer .highlight")).toHaveCount(0);
  // From the pages or the toolbar too, not only from its field.
  await page.keyboard.press("ControlOrMeta+f");
  await expect(search).toBeFocused();
  await pages(page).focus();
  await page.keyboard.press("Escape");
  await expect(search).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+f");
  await toolbar(page).getByRole("button", { name: "Zoom in" }).focus();
  await page.keyboard.press("Escape");
  await expect(search).toHaveCount(0);
  await pages(page).focus();

  // No trap: Tab moves on out of the pane (no link on these pages).
  await page.keyboard.press("Tab");
  expect(await pdfPane(page).evaluate((pane) => pane.contains(document.activeElement))).toBe(false);
  await expectCleanConsole(page);
});

test("pdf: a new PDF keeps page, offset and zoom with no blank frame; fewer pages clamp to the last one", async ({
  page,
}) => {
  await openTrusted(page);
  await prependToMain(page, "% mock: pdf-pages=5");
  await build(page);
  await painted(page, 1);
  await zoomTo(page, "150%");
  await pageField(page).fill("3");
  await pageField(page).press("Enter");
  await painted(page, 3);
  // A search is open, its current match on page 3 (not where the view is).
  await pages(page).focus();
  await page.keyboard.press("ControlOrMeta+f");
  await page.keyboard.type("main");
  const count = searchCount(page);
  await expect(count).toHaveText("3 of 5");
  await scrollToOffset(page, 3, 0.4);
  await painted(page, 3);
  const before = await geometry(page, 3);
  expect((before.scrollTop - before.top) / before.height).toBeCloseTo(0.4, 2);

  // The next Build's PDF has as many pages: same place, same zoom, never a frame without a canvas.
  await page.evaluate(() => {
    (window as unknown as Probe).__watchFrames = true;
  });
  await build(page);
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_ACKS__"), { timeout: 15_000 }).toEqual(["valid", "valid"]);
  await expect(pdfPane(page).locator(".invisible")).toHaveCount(0);
  await painted(page, 3);
  const after = await geometry(page, 3);
  expect(Math.abs(after.scrollTop - before.scrollTop)).toBeLessThanOrEqual(1);
  await expect(toolbar(page).getByText("150%")).toBeVisible();
  await expect(pageField(page)).toHaveValue("3");
  await page.evaluate(() => {
    (window as unknown as Probe).__watchFrames = false;
  });
  expect(await probe(page, "__blankFrames")).toBe(0);
  // The search ran again on the new PDF without moving the view, and kept its current match, highlighted.
  await expect(count).toHaveText("3 of 5");
  await expect(pageBox(page, 3).locator(".textLayer .highlight.selected")).toHaveCount(1);
  expect(Math.abs((await geometry(page, 3)).scrollTop - before.scrollTop)).toBeLessThanOrEqual(1);
  await page.keyboard.press("Escape");

  // A 2-page PDF: page 2 from its top.
  await prependToMain(page, "% mock: pdf-pages=2");
  await build(page);
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_ACKS__"), { timeout: 15_000 }).toHaveLength(3);
  await expect(pageBox(page, 3)).toHaveCount(0);
  await expect(pageField(page)).toHaveValue("2");
  await expect(pageField(page)).toHaveAccessibleName("Page, 1 to 2");
  const clamped = await geometry(page, 2);
  expect(Math.abs(clamped.scrollTop - clamped.top)).toBeLessThanOrEqual(1);
  await expectCleanConsole(page);
});

test("pdf: a restart restores page, offset and zoom per Main Document; hiding the pane keeps them", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await openTrusted(page);
  await prependToMain(page, "% mock: pdf-pages=5");
  await build(page);
  await painted(page, 1);
  await zoomTo(page, "150%");
  await pageField(page).fill("3");
  await pageField(page).press("Enter");
  await scrollToOffset(page, 3, 0.4);
  const main = await geometry(page, 3);

  // Hiding the pane and showing it again keeps the place.
  await page.getByRole("button", { name: "Show or hide the PDF" }).click();
  await expect(pdfPane(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Show or hide the PDF" }).click();
  await painted(page, 3);
  expect(Math.abs((await geometry(page, 3)).scrollTop - main.scrollTop)).toBeLessThanOrEqual(1);
  await expect(toolbar(page).getByText("150%")).toBeVisible();

  // A second Main Document (`% !TEX root`) keeps its own place: page 2, fit page.
  await prepend(page, "capítulos/método.tex", "% !TEX root = método.tex", "% mock: pdf-pages=4");
  await build(page);
  await expect(page.getByRole("button", { name: /método\.tex/ }).first()).toBeVisible();
  await painted(page, 1);
  await toolbar(page).getByRole("button", { name: "Fit page" }).click();
  await pageField(page).fill("2");
  await pageField(page).press("Enter");
  await expect(pageField(page)).toHaveValue("2");

  // The viewer state reaches the (mock) store, then the app restarts.
  await expect
    .poll(() =>
      page.evaluate(() => {
        const key = Object.keys(localStorage).find((k) => k.startsWith("latex-editor.mock.viewer."));
        return key ? JSON.parse(localStorage.getItem(key) ?? "{}") : {};
      }),
    )
    .toMatchObject({
      "main.tex": { page: 3, zoom: 1.5 },
      "capítulos/método.tex": { page: 2, offset: 0, zoom: "fitPage" },
    });
  await page.reload();
  await openTrusted(page);
  await prependToMain(page, "% mock: pdf-pages=5");
  await build(page);
  await painted(page, 3);
  await expect(toolbar(page).getByText("150%")).toBeVisible();
  await expect(pageField(page)).toHaveValue("3");
  const restored = await geometry(page, 3);
  expect(Math.abs(restored.scrollTop - main.scrollTop)).toBeLessThanOrEqual(1);
  expect((restored.scrollTop - restored.top) / restored.height).toBeCloseTo(0.4, 2);

  await prepend(page, "capítulos/método.tex", "% !TEX root = método.tex", "% mock: pdf-pages=4");
  await build(page);
  await painted(page, 2);
  await expect(pageField(page)).toHaveValue("2");
  await expect(toolbar(page).getByRole("button", { name: "Fit page" })).toHaveAttribute("aria-pressed", "true");
  await expectCleanConsole(page);
});

test("pdf banners: failed (time, action, canceled keeps it, success clears it), no PDF yet, out of date only from disk", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await openTrusted(page);
  const problemsTab = page.getByRole("tab", { name: /^Problems/ });
  const logTab = page.getByRole("tab", { name: "Build log" });

  // No previous PDF: the empty state and "Go to Problems".
  await prependToMain(page, "\\thisMacroDoesNotExist{}");
  await build(page);
  await expect(status(page)).toHaveText("Build: failed", { timeout: 10_000 });
  await expect(pdfPane(page).getByText("No PDF yet. The build finished with errors.")).toBeVisible();
  await logTab.click();
  await pdfPane(page).getByRole("button", { name: "Go to Problems" }).click();
  await expect(problemsTab).toHaveAttribute("aria-selected", "true");

  // A successful Build: the PDF, no banner, no badge.
  await dropFirstLine(page, "main.tex");
  await build(page);
  await painted(page, 1);
  await expect(status(page)).toHaveText("Build: succeeded");
  const failedBanner = pdfPane(page).getByText(/^Result of the last successful build, /);
  await expect(failedBanner).toHaveCount(0);
  await expect(toolbar(page).getByText("Build failed")).toHaveCount(0);

  // It fails: the last successful build's PDF, with its time; the action opens Problems.
  await prependToMain(page, "\\thisMacroDoesNotExist{}");
  await build(page);
  await expect(status(page)).toHaveText("Build: failed", { timeout: 10_000 });
  await expect(failedBanner).toBeVisible();
  await expect(failedBanner).toContainText(/2026/);
  await expect(toolbar(page).getByText("Build failed")).toBeVisible();
  await logTab.click();
  await pdfPane(page).getByRole("button", { name: "View problems" }).click();
  await expect(problemsTab).toHaveAttribute("aria-selected", "true");

  // A canceled Build changes nothing.
  await page.evaluate(() => {
    (window as unknown as Probe).__LATEX_EDITOR_MOCK_HOLD_BUILD__ = true;
  });
  await build(page);
  await expect(status(page)).toHaveText(/Build: (preparing…|running…)/);
  await page.getByRole("button", { name: "Cancel build" }).click();
  await expect(status(page)).toHaveText("Build: canceled", { timeout: 10_000 });
  await expect(failedBanner).toBeVisible();
  await page.evaluate(() => {
    (window as unknown as Probe).__LATEX_EDITOR_MOCK_HOLD_BUILD__ = false;
  });

  // A successful Build clears it.
  await dropFirstLine(page, "main.tex");
  await build(page);
  await expect(status(page)).toHaveText("Build: succeeded", { timeout: 10_000 });
  await expect(failedBanner).toHaveCount(0);
  await expect(toolbar(page).getByText("Build failed")).toHaveCount(0);
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_ACKS__"), { timeout: 15_000 }).toHaveLength(2);

  // An unsaved edit never makes the PDF out of date…
  const stale = pdfPane(page).getByText("This PDF doesn't include your recent changes.");
  await prependToMain(page, "% just typing");
  await page.waitForTimeout(800);
  await expect(toolbar(page).getByText("Out of date")).toHaveCount(0);
  await expect(stale).toHaveCount(0);
  // …a change on disk does: badge, sentence and a Build action.
  await page.evaluate(() =>
    (window as unknown as Probe).__LATEX_EDITOR_MOCK_DISK__.write("refs.bib", "@book{x, title = {Nuevo}}\n"),
  );
  await expect(toolbar(page).getByText("Out of date")).toBeVisible({ timeout: 5000 });
  await expect(stale).toBeVisible();
  await expect(pdfPane(page).getByRole("button", { name: "Build", exact: true })).toBeEnabled();
  expect(await probe(page, "__csp")).toEqual([]);
});

test("pdf text layer, search, links and export on a generated PDF", async ({ page }) => {
  await openTrusted(page);
  await prependToMain(
    page,
    "% mock: pdf-pages=3",
    "% mock: pdf-text=La Motivación de la définition",
    "% mock: pdf-links",
  );
  await build(page);
  await painted(page, 1);

  // The text layer: selectable text over the canvas.
  const span = pageBox(page, 1).locator(".textLayer span", { hasText: "Motivación" });
  await expect(span).toHaveCount(1);
  expect(await span.evaluate((s) => getComputedStyle(s).webkitUserSelect || getComputedStyle(s).userSelect)).toBe(
    "text",
  );
  const selected = await span.evaluate((s) => {
    const range = document.createRange();
    range.selectNodeContents(s);
    const sel = getSelection();
    sel?.removeAllRanges();
    sel?.addRange(range);
    return sel?.toString();
  });
  expect(selected).toBe("La Motivación de la définition");

  // Search without accents or case finds one per page.
  await pages(page).focus();
  await page.keyboard.press("ControlOrMeta+f");
  await page.keyboard.type("motivacion");
  const count = searchCount(page);
  await expect(count).toHaveText("1 of 3");
  await expect(pageBox(page, 1).locator(".highlight.selected")).toHaveText("Motivación");
  await pdfPane(page).getByRole("searchbox", { name: "Search the PDF" }).fill("DEFINITION");
  await expect(count).toHaveText("1 of 3");
  await pdfPane(page).getByRole("searchbox", { name: "Search the PDF" }).fill("nothing here");
  await expect(searchCount(page).getByText("No matches")).toBeVisible();
  await page.keyboard.press("Escape");

  // Links: the internal one navigates, the javascript: one has no overlay.
  const links = pageBox(page, 1).getByRole("link");
  await expect(links).toHaveCount(2);
  await pageBox(page, 1).getByRole("link", { name: "Link to page 3" }).click();
  await expect(pageField(page)).toHaveValue("3");
  await pageField(page).fill("1");
  await pageField(page).press("Enter");

  // The external one asks first, showing the whole URL; Cancel opens nothing, Open calls the command once.
  const url = "https://example.com/report?lang=es&q=1#top";
  const external = pageBox(page, 1).getByRole("link", { name: `Link: ${url}` });
  await external.click();
  const dialog = page.getByRole("dialog", { name: "Open this link?" });
  await expect(dialog).toContainText(url);
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(external).toBeFocused();
  expect(await probe(page, "__LATEX_EDITOR_MOCK_OPENED_URLS__")).toEqual([]);
  await external.press("Enter");
  await page.getByRole("dialog", { name: "Open this link?" }).getByRole("button", { name: "Open" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(await probe(page, "__LATEX_EDITOR_MOCK_OPENED_URLS__")).toEqual([url]);

  // Export: the backend's save dialog names `main.pdf`; the chosen path is shown; Cancel says nothing.
  await toolbar(page).getByRole("button", { name: "Export PDF…" }).click();
  await expect(pdfPane(page).getByText("PDF exported to /Users/demo/Demo/main.pdf")).toBeVisible();
  expect((await probe(page, "__LATEX_EDITOR_MOCK_EXPORTS__")).map((e) => e.suggested)).toEqual(["main.pdf"]);
  await page.evaluate(() => {
    (window as unknown as Probe).__LATEX_EDITOR_MOCK_EXPORT__ = null;
  });
  await toolbar(page).getByRole("button", { name: "Export PDF…" }).click();
  await expect.poll(async () => (await probe(page, "__LATEX_EDITOR_MOCK_EXPORTS__")).length).toBe(2);
  await expectCleanConsole(page);
});

/** A fixture compiled by the installed TeX in a temp dir (null without TeX, unless LATEX_EDITOR_REQUIRE_TEX). */
function compile(fixture: string, main = "main.tex"): Buffer | null {
  const texbin = process.env.LATEX_EDITOR_TEXBIN ?? "/Library/TeX/texbin";
  if (!existsSync(join(texbin, "latexmk"))) {
    if (process.env.LATEX_EDITOR_REQUIRE_TEX)
      throw new Error(`LATEX_EDITOR_REQUIRE_TEX is set but ${texbin} has no latexmk`);
    return null;
  }
  const dir = mkdtempSync(join(tmpdir(), "le-e2e-"));
  try {
    cpSync(fileURLToPath(new URL(`../../tests/fixtures/${fixture}`, import.meta.url)), dir, { recursive: true });
    execFileSync(
      join(texbin, "latexmk"),
      ["-norc", "-pdf", "-interaction=nonstopmode", "-halt-on-error", "-latexoption=-no-shell-escape", main],
      { cwd: dir, env: { PATH: `${texbin}:/usr/bin:/bin`, HOME: dir, openout_any: "p" }, stdio: "ignore" },
    );
    return readFileSync(join(dir, main.replace(/\.tex$/, ".pdf")));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

async function showPdf(page: Page, pdf: Buffer) {
  await page.addInitScript((b64: string) => {
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    (globalThis as { __LATEX_EDITOR_MOCK_PDF__?: Uint8Array }).__LATEX_EDITOR_MOCK_PDF__ = bytes;
  }, pdf.toString("base64"));
  await openTrusted(page);
  await build(page);
  await painted(page, 1, 20_000);
}

/** The match count for `query` once the search is done. */
async function countOf(page: Page, query: string) {
  const box = pdfPane(page).getByRole("searchbox", { name: "Search the PDF" });
  if (!(await box.isVisible())) {
    await pages(page).focus();
    await page.keyboard.press("ControlOrMeta+f");
  }
  await box.fill(query);
  // The live region speaks once the search is done: its text is the final count.
  const result = pdfPane(page).getByRole("search").locator('[aria-live="polite"]');
  await expect(result).toHaveText(/ of |No matches/);
  const text = (await result.textContent()) ?? "";
  console.log(`PROBE search ${JSON.stringify(query)}: ${text}`);
  return text;
}

test("pdf search on recorded pdfLaTeX output (T1 fonts): canción and cancion both match", async ({ page }) => {
  // tests/fixtures/synctex-geometry/recorded/main.pdf (TeX Live 2026, T1 `fontenc`, `capítulos/sección.tex`).
  const pdf = readFileSync(
    fileURLToPath(new URL("../../tests/fixtures/synctex-geometry/recorded/main.pdf", import.meta.url)),
  );
  await showPdf(page, pdf);
  expect(await countOf(page, "canción")).toMatch(/^1 of 1$/);
  expect(await countOf(page, "cancion")).toMatch(/^1 of 1$/);
  expect(await countOf(page, "PINGUINO")).toMatch(/^1 of 1$/);
  await expectCleanConsole(page);
});

test("pdf on real TeX: the multi-file PDF finds a ligature word and section titles, and its \\ref links navigate", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const pdf = compile("multi-file");
  test.skip(!pdf, "no TeX distribution with latexmk (set LATEX_EDITOR_TEXBIN)");
  await showPdf(page, pdf as Buffer);
  // "define" is typeset with the fi ligature.
  expect(await countOf(page, "define")).toMatch(/^1 of \d+$/);
  expect(await countOf(page, "Method")).toMatch(/^1 of \d+$/);
  expect(await countOf(page, "Motivation")).toMatch(/^1 of \d+$/);
  await page.keyboard.press("Escape");
  // hyperref: `Section~\ref{sec:method}` is an internal link; following it moves the view.
  const internal = pdfPane(page).getByRole("link", { name: /^Link to page \d+$/ });
  await expect(internal.first()).toBeAttached({ timeout: 10_000 });
  const n = await internal.count();
  console.log(`PROBE multi-file internal links on painted pages: ${n}`);
  expect(n).toBeGreaterThan(0);
  const before = await pages(page).evaluate((el) => el.scrollTop);
  // The last link of page 1 points below where the view is (\ref{sec:motivation} or the equation).
  await pageBox(page, 1)
    .getByRole("link", { name: /^Link to page \d+$/ })
    .last()
    .click();
  await expect.poll(() => pages(page).evaluate((el) => el.scrollTop)).not.toBe(before);
  await expectCleanConsole(page);
});

test("pdf on real TeX: the synctex-geometry PDF (T1 fonts) finds canción and cancion", async ({ page }) => {
  test.setTimeout(120_000);
  const pdf = compile("synctex-geometry");
  test.skip(!pdf, "no TeX distribution with latexmk (set LATEX_EDITOR_TEXBIN)");
  await showPdf(page, pdf as Buffer);
  expect(await countOf(page, "canción")).toMatch(/^1 of 1$/);
  expect(await countOf(page, "cancion")).toMatch(/^1 of 1$/);
  await expectCleanConsole(page);
});
