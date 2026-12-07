import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, type Page, test } from "@playwright/test";

// M4-05 against the mock backend with the real PDF.js (pinned pdfjs-dist, local
// worker) in WebKit: each Build's candidate is opened through
// PDFDataRangeTransport fed by ranged `artifact_read_pdf` calls and acked; a
// corrupt PDF is acked invalid and the Last Good Artifact stays. The native
// side (Rust commands, real TeX) is tested in crates/infrastructure.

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
const pdfPane = (page: Page) => page.getByRole("region", { name: "PDF" });

type Probe = { __LATEX_EDITOR_MOCK_READS__: [number, number][]; __LATEX_EDITOR_MOCK_ACKS__: string[] };

/** Records the ranged reads and the acks that cross the mock IPC. */
async function spyIpc(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as Probe;
    w.__LATEX_EDITOR_MOCK_READS__ = [];
    w.__LATEX_EDITOR_MOCK_ACKS__ = [];
  });
}
const reads = (page: Page) => page.evaluate(() => (window as unknown as Probe).__LATEX_EDITOR_MOCK_READS__);
const acks = (page: Page) => page.evaluate(() => (window as unknown as Probe).__LATEX_EDITOR_MOCK_ACKS__);

/** The multi-file fixture (with its bibliography) compiled by the installed TeX, in a temp dir. */
function compileMultiFile(): Buffer | null {
  const texbin = process.env.LATEX_EDITOR_TEXBIN ?? "/Library/TeX/texbin";
  if (!existsSync(join(texbin, "latexmk"))) {
    if (process.env.LATEX_EDITOR_REQUIRE_TEX)
      throw new Error(`LATEX_EDITOR_REQUIRE_TEX is set but ${texbin} has no latexmk`);
    return null;
  }
  const dir = mkdtempSync(join(tmpdir(), "le-e2e-"));
  try {
    cpSync(fileURLToPath(new URL("../../tests/fixtures/multi-file", import.meta.url)), dir, { recursive: true });
    execFileSync(
      join(texbin, "latexmk"),
      ["-norc", "-pdf", "-interaction=nonstopmode", "-halt-on-error", "-latexoption=-no-shell-escape", "main.tex"],
      { cwd: dir, env: { PATH: `${texbin}:/usr/bin:/bin`, HOME: dir, openout_any: "p" }, stdio: "ignore" },
    );
    return readFileSync(join(dir, "main.pdf"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test.beforeEach(async ({ page }) => {
  await trackCsp(page);
  await spyIpc(page);
});

test("pdf: a Build's candidate opens in PDF.js over ranged IPC and becomes the last successful build", async ({
  page,
}) => {
  await page.goto("/");
  await openTrusted(page);
  await expect(pdfPane(page)).toContainText("Build the Main Document to see the PDF.");
  await page.getByRole("button", { name: "Build", exact: true }).click();
  await expect(pdfPane(page)).toContainText(/Last successful build: /, { timeout: 10_000 });
  await expect(status(page)).toHaveText("Build: succeeded");
  expect(await acks(page)).toEqual(["valid"]);
  expect((await reads(page)).length).toBeGreaterThan(0);

  // The next Build's PDF is corrupt: PDF.js can't open it, the ack is
  // `invalid`, the Build fails and the last successful build stays.
  await page.getByRole("treeitem", { name: /^main\.tex/ }).click();
  await page.getByRole("textbox", { name: "Editor: main.tex" }).click();
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.type("% mock: corrupt-pdf");
  await page.keyboard.press("Enter");
  const before = await pdfPane(page).textContent();
  await page.getByRole("button", { name: "Build", exact: true }).click();
  await expect(page.getByText(/PDF is missing or couldn't be opened/)).toBeVisible({ timeout: 10_000 });
  await expect(status(page)).toHaveText("Build: failed");
  await expect(pdfPane(page)).toHaveText(before ?? "");
  expect(await acks(page)).toEqual(["valid", "invalid"]);
  expect(await cspViolations(page)).toEqual([]);
});

test("pdf: a real PDF of the multi-file fixture opens through ranged binary IPC and is acked", async ({ page }) => {
  const pdf = compileMultiFile();
  test.skip(!pdf, "no TeX distribution with latexmk (set LATEX_EDITOR_TEXBIN)");
  const base64 = (pdf as Buffer).toString("base64");
  await page.addInitScript((b64: string) => {
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    (globalThis as { __LATEX_EDITOR_MOCK_PDF__?: Uint8Array }).__LATEX_EDITOR_MOCK_PDF__ = bytes;
  }, base64);
  await page.goto("/");
  await openTrusted(page);
  await page.getByRole("button", { name: "Build", exact: true }).click();
  await expect(pdfPane(page)).toContainText(/Last successful build: /, { timeout: 15_000 });
  await expect(status(page)).toHaveText("Build: succeeded");
  expect(await acks(page)).toEqual(["valid"]);
  // PDF.js asked for ranges (64 KiB chunks), never the whole file in one read.
  const ranges = await reads(page);
  const size = (pdf as Buffer).length;
  console.log(`PROBE multi-file PDF ${size} bytes read in ${ranges.length} ranges`);
  expect(ranges.length).toBeGreaterThan(1);
  expect(ranges.every(([b, e]) => e - b <= 65_536 && e <= size)).toBe(true);
  expect(await cspViolations(page)).toEqual([]);
});
