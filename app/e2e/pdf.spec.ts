import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, type Page, test } from "@playwright/test";

// The PDF viewer (M5-01) against the mock backend with the real PDF.js
// (pinned pdfjs-dist, local worker, bundled CMaps/fonts) in WebKit under the
// app's CSP: each Build's candidate is opened through PDFDataRangeTransport
// fed by ranged `artifact_read_pdf` calls, acked, and shown once promoted;
// only the pages near the view hold a canvas. The native side (Rust
// commands, real TeX) is tested in crates/infrastructure.

type Probe = {
  __LATEX_EDITOR_MOCK_READS__: [number, number][];
  __LATEX_EDITOR_MOCK_ACKS__: string[];
  __LATEX_EDITOR_PDF_REQUESTS__: [number, number][];
  /** Render tasks the viewer canceled. */
  __LATEX_EDITOR_PDF_CANCELS__: number;
  __csp: string[];
  __console: string[];
  /** Most pages holding a canvas at once, seen by a MutationObserver. */
  __maxCanvases: number;
  /** Bytes read through `artifact_read_pdf` when page 1 was first painted on screen. */
  __readAtFirstPaint: number | null;
};

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as Probe;
    w.__csp = [];
    w.__console = [];
    w.__LATEX_EDITOR_MOCK_READS__ = [];
    w.__LATEX_EDITOR_MOCK_ACKS__ = [];
    w.__LATEX_EDITOR_PDF_REQUESTS__ = [];
    w.__LATEX_EDITOR_PDF_CANCELS__ = 0;
    w.__maxCanvases = 0;
    w.__readAtFirstPaint = null;
    addEventListener("securitypolicyviolation", (e) => {
      w.__csp.push(`${e.violatedDirective} ${e.blockedURI}`);
    });
    new MutationObserver(() => {
      w.__maxCanvases = Math.max(w.__maxCanvases, document.querySelectorAll("[data-page] canvas").length);
      if (w.__readAtFirstPaint === null && document.querySelector('[data-page="1"][data-state="rendered"]')) {
        w.__readAtFirstPaint = w.__LATEX_EDITOR_MOCK_READS__.reduce((n, [b, e]) => n + e - b, 0);
      }
    }).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-state"] });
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
const pageBox = (page: Page, n: number) => pdfPane(page).locator(`[data-page="${n}"]`);

async function build(page: Page) {
  await page.getByRole("button", { name: "Build", exact: true }).click();
}

/** Adds `lines` at the top of main.tex (mock markers shape the next Build's PDF). */
async function prependToMain(page: Page, ...lines: string[]) {
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  await page.getByRole("textbox", { name: "Editor: main.tex" }).click();
  await page.keyboard.press("ControlOrMeta+Home");
  for (const line of lines) {
    await page.keyboard.type(line);
    await page.keyboard.press("Enter");
  }
}

/** Waits until page `n` is painted on screen. */
async function painted(page: Page, n: number, timeout = 15_000) {
  await expect(pageBox(page, n)).toHaveAttribute("data-state", "rendered", { timeout });
}

/** Dark pixels on page `n`'s canvas (text and drawings on a white page). */
const inkOf = (page: Page, n: number) =>
  pageBox(page, n)
    .locator("canvas")
    .evaluate((c: HTMLCanvasElement) => {
      const d = (c.getContext("2d") as CanvasRenderingContext2D).getImageData(0, 0, c.width, c.height).data;
      let ink = 0;
      for (let i = 0; i < d.length; i += 4) if ((d[i] ?? 255) + (d[i + 1] ?? 255) + (d[i + 2] ?? 255) < 600) ink++;
      return ink;
    });

/** A fingerprint of what every painted page shows. */
const screenOf = (page: Page) =>
  pdfPane(page).evaluate((pane) =>
    [...pane.querySelectorAll<HTMLCanvasElement>("[data-page] canvas")].map(
      (c) => `${c.parentElement?.dataset.page}:${c.width}x${c.height}:${c.toDataURL()}`,
    ),
  );

/** Asserts no CSP violation, no PDF.js data that failed to load and no cancellation surfaced. */
async function expectCleanConsole(page: Page) {
  expect(await probe(page, "__csp")).toEqual([]);
  const log = await probe(page, "__console");
  expect(
    log.filter((l) => /RenderingCancelled|standardFontDataUrl|Unable to load|font data|pageerror/.test(l)),
  ).toEqual([]);
}

test("pdf: a Build's candidate is opened over ranged IPC, acked, then shown; a corrupt PDF leaves the pages as they were", async ({
  page,
}) => {
  await openTrusted(page);
  await expect(pdfPane(page)).toContainText("Build the Main Document to see the PDF.");
  await build(page);
  await painted(page, 1);
  await expect(status(page)).toHaveText("Build: succeeded");
  await expect(pdfPane(page).getByText("PDF ready, 1 page.")).toBeAttached();
  expect(await probe(page, "__LATEX_EDITOR_MOCK_ACKS__")).toEqual(["valid"]);
  expect((await probe(page, "__LATEX_EDITOR_MOCK_READS__")).length).toBeGreaterThan(0);
  const before = await screenOf(page);

  // The next Build's PDF is corrupt: PDF.js can't open it, the ack is
  // `invalid`, the Build fails and the pages on screen don't change.
  await prependToMain(page, "% mock: corrupt-pdf");
  await build(page);
  await expect(page.getByText(/PDF is missing or couldn't be opened/)).toBeVisible({ timeout: 10_000 });
  await expect(status(page)).toHaveText("Build: failed");
  expect(await probe(page, "__LATEX_EDITOR_MOCK_ACKS__")).toEqual(["valid", "invalid"]);
  // M5-02: the pages are the Last Good Artifact's, and the banner says so.
  await expect(pdfPane(page).getByText(/^Result of the last successful build, /)).toBeVisible();
  // A rejected PDF is explained in the Build log, and the action says so.
  await expect(pdfPane(page).getByRole("button", { name: "View build log" })).toBeVisible();
  expect(await screenOf(page)).toEqual(before);
  await expectCleanConsole(page);
});

test("pdf: a PDF cut inside its xref is acked invalid and the previous pages stay", async ({ page }) => {
  await openTrusted(page);
  await build(page);
  await painted(page, 1);
  const before = await screenOf(page);
  await prependToMain(page, "% mock: truncated-pdf");
  await build(page);
  await expect(status(page)).toHaveText("Build: failed", { timeout: 10_000 });
  expect(await probe(page, "__LATEX_EDITOR_MOCK_ACKS__")).toEqual(["valid", "invalid"]);
  expect(await screenOf(page)).toEqual(before);
  await expectCleanConsole(page);
});

test("pdf: a candidate over 100 MiB is never acked or read; the message shows and the view stays", async ({ page }) => {
  await openTrusted(page);
  await build(page);
  await painted(page, 1);
  const before = await screenOf(page);
  const readsBefore = (await probe(page, "__LATEX_EDITOR_MOCK_READS__")).length;
  await prependToMain(page, "% mock: oversize-pdf");
  await build(page);
  await expect(pdfPane(page)).toContainText(/larger than 100 MiB/, { timeout: 10_000 });
  expect(await probe(page, "__LATEX_EDITOR_MOCK_ACKS__")).toEqual(["valid"]);
  expect((await probe(page, "__LATEX_EDITOR_MOCK_READS__")).length).toBe(readsBefore);
  expect(await screenOf(page)).toEqual(before);
  await expectCleanConsole(page);
});

test("pdf: a non-embedded font (Helvetica) paints visible text with the bundled standard font data", async ({
  page,
}) => {
  await openTrusted(page);
  await build(page);
  await painted(page, 1);
  // The mock PDF draws only text: ink on the page is text.
  expect(await inkOf(page, 1)).toBeGreaterThan(50);
  await expectCleanConsole(page);
});

test("pdf: 100 pages / 20 MB: page 1 from a fraction of the bytes, at most 5 canvases, released when far", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await openTrusted(page);
  await prependToMain(page, "% mock: pdf-pages=100", "% mock: pdf-bytes=20000000");
  const started = Date.now();
  await build(page);
  await painted(page, 1, 30_000);
  console.log(`PROBE 100-page/20 MB PDF: Build click to page 1 painted ${Date.now() - started} ms (mock Build ~1.6 s)`);
  await expect(pdfPane(page).getByText("PDF ready, 100 pages.")).toBeAttached();
  expect(await probe(page, "__LATEX_EDITOR_MOCK_ACKS__")).toEqual(["valid"]);
  const read = (await probe(page, "__readAtFirstPaint")) ?? Number.NaN;
  console.log(`PROBE bytes read before page 1 was painted: ${read} (${((100 * read) / 20_000_000).toFixed(1)} %)`);
  expect(read).toBeLessThan(0.25 * 20_000_000);
  expect(await inkOf(page, 1)).toBeGreaterThan(50);

  // To page 60: it is painted, page 1's canvas is gone.
  await pageBox(page, 60).evaluate((el) => el.scrollIntoView({ block: "start" }));
  await painted(page, 60);
  await expect(pageBox(page, 1).locator("canvas")).toHaveCount(0);
  await expect(pageBox(page, 1)).toHaveAttribute("data-state", "placeholder");
  const holding = await pdfPane(page).locator("[data-page] canvas").count();
  expect(holding).toBeLessThanOrEqual(5);
  expect(await probe(page, "__maxCanvases")).toBeLessThanOrEqual(5);
  await expectCleanConsole(page);
});

test("pdf: scrolling fast through 100 pages cancels renders silently and settles in a valid state", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await openTrusted(page);
  // Heavy pages (about 8,000 tiny fills each, like a dense plot): painting one spans several frames,
  // so a page left behind is still rendering. Each fill is tiny, so no frame is long (no starvation).
  await prependToMain(page, "% mock: pdf-pages=100", "% mock: pdf-bytes=20000000", "% mock: pdf-heavy");
  await build(page);
  await painted(page, 1, 30_000);
  const scroller = pages(page);
  // Down to the end a page jump per frame; bounded in time, so a slow runner only takes fewer steps.
  await scroller.evaluate(async (el) => {
    const stop = performance.now() + 5_000;
    for (let y = 0; y < el.scrollHeight && performance.now() < stop; y += el.clientHeight) {
      el.scrollTop = y;
      await new Promise((r) => requestAnimationFrame(r));
    }
    el.scrollTop = el.scrollHeight;
  });
  // Then, until a render has been canceled: wait (polling, bounded) for a page that is painting
  // and jump away from it. Every step is a short call; nothing loops inside the page.
  // At most 12 jumps and 30 s in all, so a viewer that never cancels fails here with a clear message.
  const painting = pdfPane(page).locator('[data-state="loading"] canvas');
  const deadline = Date.now() + 30_000;
  for (
    let jump = 1;
    jump <= 12 && Date.now() < deadline && (await probe(page, "__LATEX_EDITOR_PDF_CANCELS__")) === 0;
    jump++
  ) {
    await painting
      .first()
      .waitFor({ state: "attached", timeout: Math.max(1, Math.min(5_000, deadline - Date.now())) })
      .catch(() => {});
    await scroller.evaluate((el, j) => {
      el.scrollTop = Math.max(0, el.scrollHeight - el.clientHeight * (1 + 6 * j));
    }, jump);
  }
  await expect
    .poll(() => probe(page, "__LATEX_EDITOR_PDF_CANCELS__"), { message: "a render task was canceled", timeout: 10_000 })
    .toBeGreaterThan(0);
  // Settles: the pages in the window are painted, nothing stays "loading".
  await expect(pdfPane(page).locator('[data-state="loading"]')).toHaveCount(0, { timeout: 15_000 });
  await expect(pdfPane(page).locator('[data-state="error"]')).toHaveCount(0);
  const rendered = await pdfPane(page).locator('[data-state="rendered"]').count();
  expect(rendered).toBeGreaterThanOrEqual(3);
  expect(rendered).toBeLessThanOrEqual(5);
  expect(await pdfPane(page).locator("[data-page] canvas").count()).toBe(rendered);
  expect(await probe(page, "__maxCanvases")).toBeLessThanOrEqual(5);
  // Renders really were canceled midway, and none of it surfaced.
  const canceled = await probe(page, "__LATEX_EDITOR_PDF_CANCELS__");
  console.log(`PROBE render tasks canceled while scrolling: ${canceled}`);
  expect(canceled).toBeGreaterThan(0);
  await expect(pdfPane(page)).not.toContainText(/couldn't|Opening/);
  await expectCleanConsole(page);
});

/** A fixture compiled by the installed TeX in a temp dir (null without TeX, unless LATEX_EDITOR_REQUIRE_TEX). */
function compile(fixture: string, engine: "-pdf" | "-pdfxe"): Buffer | null {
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
      ["-norc", engine, "-interaction=nonstopmode", "-halt-on-error", "-latexoption=-no-shell-escape", "main.tex"],
      { cwd: dir, env: { PATH: `${texbin}:/usr/bin:/bin`, HOME: dir, openout_any: "p" }, stdio: "ignore" },
    );
    return readFileSync(join(dir, "main.pdf"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** The mock Build's PDF becomes `pdf`. */
async function injectPdf(page: Page, pdf: Buffer) {
  await page.addInitScript((b64: string) => {
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    (globalThis as { __LATEX_EDITOR_MOCK_PDF__?: Uint8Array }).__LATEX_EDITOR_MOCK_PDF__ = bytes;
  }, pdf.toString("base64"));
}

/** Opens `pdf` as the mock Build's PDF: acked, painted, read only in the ranges PDF.js asked for. */
async function opensAndPaints(page: Page, pdf: Buffer, label: string) {
  await injectPdf(page, pdf);
  await openTrusted(page);
  await build(page);
  await painted(page, 1, 20_000);
  await expect(status(page)).toHaveText("Build: succeeded");
  expect(await probe(page, "__LATEX_EDITOR_MOCK_ACKS__")).toEqual(["valid"]);
  expect(await inkOf(page, 1)).toBeGreaterThan(50);
  const reads = await probe(page, "__LATEX_EDITOR_MOCK_READS__");
  const asked = await probe(page, "__LATEX_EDITOR_PDF_REQUESTS__");
  console.log(`PROBE ${label}: ${pdf.length} bytes, ${asked.length} ranges asked, ${reads.length} reads`);
  expect(reads.length).toBeGreaterThan(0);
  for (const [b, e] of reads) {
    expect(e <= pdf.length && asked.some(([ab, ae]) => ab <= b && e <= ae), `read ${b}..${e} was asked for`).toBe(true);
  }
}

test("pdf: the multi-file fixture (bibliography) built by TeX opens over ranged IPC, paints and is acked", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const pdf = compile("multi-file", "-pdf");
  test.skip(!pdf, "no TeX distribution with latexmk (set LATEX_EDITOR_TEXBIN)");
  await opensAndPaints(page, pdf as Buffer, "multi-file");
  await expectCleanConsole(page);
});

test("pdf: the unicode fixture built by XeLaTeX opens over ranged IPC, paints and is acked", async ({ page }) => {
  test.setTimeout(120_000);
  const pdf = compile("unicode", "-pdfxe");
  test.skip(!pdf, "no TeX distribution with latexmk (set LATEX_EDITOR_TEXBIN)");
  await opensAndPaints(page, pdf as Buffer, "unicode");
  await expectCleanConsole(page);
});

test("pdf: an image-heavy PDF (JPEG, PNG with ICC profile, JPEG 2000, CCITT, TikZ shadings) renders under the CSP", async ({
  page,
}) => {
  // Recorded with TeX Live 2026 (tests/fixtures/image-heavy/main.tex): no TeX needed.
  const pdf = readFileSync(fileURLToPath(new URL("../../tests/fixtures/image-heavy/recorded.pdf", import.meta.url)));
  await opensAndPaints(page, pdf, "image-heavy");
  const warnings = (await probe(page, "__console")).filter((l) => /^(warning|error)/.test(l));
  console.log(`PROBE image-heavy PDF.js warnings: ${JSON.stringify(warnings)}`);
  // The JS JPEG 2000 and JBIG2/CCITT decoders loaded from `wasmUrl` and decoded their images.
  expect(warnings.filter((l) => /getJsInstance|JpxError|Jbig2Error|Unable to decode|image/i.test(l))).toEqual([]);
  await expectCleanConsole(page);
});
