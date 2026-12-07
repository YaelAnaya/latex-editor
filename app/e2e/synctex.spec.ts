import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, type Page, test } from "@playwright/test";

// SyncTeX in the app (M5-04, FR-08) against the mock backend, with the real
// PDF.js in WebKit under the app's CSP: the recorded PDFs of the
// `synctex-geometry` fixture and the real `synctex` output recorded for them
// (tests/fixtures/synctex-geometry/recorded, M5-03). The mock answers forward
// with the recorded `synctex view` of the cursor's line and emulates
// `synctex edit` by returning the recorded marker whose line box holds the
// point. The CLI itself, real TeX and the stale guard on disk are tested in
// crates/infrastructure/tests/synctex_real.rs; the real window (WKWebView,
// Retina DPR 2, VoiceOver) is the manual macOS check.

const FIXTURE = fileURLToPath(new URL("../../tests/fixtures/synctex-geometry/", import.meta.url));
const RECORDED = `${FIXTURE}recorded/`;

interface Query {
  marker: string;
  path: string;
  line: number;
  view: string;
  edit: string;
}
interface Recording {
  mainDocument: string;
  pdf: string;
  pageBoxes: { media: number[]; crop: number[]; rotate: number }[];
  queries: Query[];
}
const INDEX = JSON.parse(readFileSync(`${RECORDED}index.json`, "utf8")) as { recordings: Recording[] };
const recording = (main: string) => {
  const r = INDEX.recordings.find((x) => x.mainDocument === main);
  if (!r) throw new Error(`no recording of ${main}`);
  return r;
};

/** The Project as the fixture has it (the included file under the name TeX recorded). */
const PROJECT_FILES: Record<string, string> = {
  "main.tex": readFileSync(`${FIXTURE}main.tex`, "utf8"),
  "cropped.tex": readFileSync(`${FIXTURE}cropped.tex`, "utf8"),
  "rotated.tex": readFileSync(`${FIXTURE}rotated.tex`, "utf8"),
  "alternatives.tex": readFileSync(`${FIXTURE}alternatives.tex`, "utf8"),
  "capítulos/sección.tex": readFileSync(`${FIXTURE}capítulos/sección.tex`, "utf8"),
};

/** The line boxes of a recorded `synctex view` output (SyncTeX space: left h, top v − H). */
function recordedBoxes(view: string) {
  const out = readFileSync(`${RECORDED}${view}`, "utf8");
  const boxes: { page: number; x: number; y: number; width: number; height: number }[] = [];
  for (const rec of out.split("Output:").slice(1)) {
    const get = (k: string) => Number(new RegExp(`^${k}:(.*)$`, "m").exec(rec)?.[1]);
    const [h, v, w, hh] = [get("h"), get("v"), get("W"), get("H")];
    boxes.push({ page: get("Page"), x: h, y: v - hh, width: w, height: hh });
  }
  return boxes;
}

type SyncCall = { command: string; input: { page?: number; x?: number; y?: number; path?: string; line?: number } };
type Probe = {
  __csp: string[];
  __console: string[];
  __LATEX_EDITOR_MOCK_ACKS__: string[];
  __LATEX_EDITOR_MOCK_SYNC_CALLS__: SyncCall[];
  /** `sync_forward`/`sync_inverse` calls the mock answered (or refused). */
  __LATEX_EDITOR_MOCK_SYNC_DONE__: number;
  __LATEX_EDITOR_PDF_HOOK__: { rotate?(d: number): void; zoom?(z: number | string): void };
};

interface Setup {
  main: string;
  /** Mock SyncTeX options beyond the recorded answers. */
  sync?: Record<string, unknown>;
  files?: Record<string, string>;
  /** False: the mock Build's own PDF (shaped by `% mock:` lines) instead of the recorded one. */
  recordedPdf?: boolean;
  /** False: the PDF pane is not expected on screen (compact width shows the editor). */
  painted?: boolean;
}

async function setup(page: Page, s: Setup) {
  const pdf = s.recordedPdf === false ? "" : readFileSync(`${RECORDED}${recording(s.main).pdf}`).toString("base64");
  await page.addInitScript(
    ({ files, main, pdf, sync }) => {
      const w = window as unknown as Probe & Record<string, unknown>;
      w.__csp = [];
      w.__console = [];
      w.__LATEX_EDITOR_MOCK_ACKS__ = [];
      w.__LATEX_EDITOR_MOCK_SYNC_CALLS__ = [];
      w.__LATEX_EDITOR_MOCK_SYNC_DONE__ = 0;
      w.__LATEX_EDITOR_PDF_HOOK__ = {};
      w.__LATEX_EDITOR_MOCK_PROJECT__ = { files, main };
      w.__LATEX_EDITOR_MOCK_SYNCTEX__ = { recorded: true, ...sync };
      if (pdf) {
        const bin = atob(pdf);
        const bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
        w.__LATEX_EDITOR_MOCK_PDF__ = bytes;
      }
      addEventListener("securitypolicyviolation", (e) => {
        w.__csp.push(`${e.violatedDirective} ${e.blockedURI}`);
      });
    },
    { files: s.files ?? PROJECT_FILES, main: s.main, pdf, sync: s.sync ?? {} },
  );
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
  await page.goto("/");
  await page.getByRole("button", { name: "Open folder" }).click();
  await page.getByRole("button", { name: "Trust and enable tools" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await build(page);
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_ACKS__"), { timeout: 20_000 }).toEqual(["valid"]);
  if (s.painted !== false) await painted(page, 1);
}

const probe = <K extends keyof Probe>(page: Page, key: K) =>
  page.evaluate((k) => (window as unknown as Probe)[k], key) as Promise<Probe[K]>;
const syncCalls = async (page: Page, command?: string) =>
  (await probe(page, "__LATEX_EDITOR_MOCK_SYNC_CALLS__")).filter((c) => !command || c.command === command);

const pdfPane = (page: Page) => page.getByRole("region", { name: "PDF" });
const pages = (page: Page) => pdfPane(page).getByRole("document", { name: "PDF pages" });
const toolbar = (page: Page) => pdfPane(page).getByRole("toolbar", { name: "PDF toolbar" });
const pageBox = (page: Page, n: number) => pdfPane(page).locator(`[data-page="${n}"]`);
const status = (page: Page) => page.getByRole("contentinfo").getByText(/^Build: /);
const position = (page: Page) => page.getByRole("contentinfo").getByText(/^Ln \d+, Col \d+$/);
const syncMessage = (page: Page) => pdfPane(page).locator("[data-sync-message]");
const announcement = (page: Page) => pdfPane(page).locator("[data-sync-announcement]");
const currentHit = (page: Page) => pdfPane(page).locator('[data-sync-hit="current"]');
const editor = (page: Page, path: string) => page.getByRole("textbox", { name: `Editor: ${path}` });

async function build(page: Page) {
  await page.getByRole("button", { name: "Build", exact: true }).click();
}

async function painted(page: Page, n: number, timeout = 20_000) {
  await expect(pageBox(page, n)).toHaveAttribute("data-state", "rendered", { timeout });
}

/** Shows `path` in the editor (its tab, or the Explorer). */
async function openFile(page: Page, path: string) {
  if (await editor(page, path).isVisible()) return;
  const name = path.slice(path.lastIndexOf("/") + 1);
  const tab = page.getByRole("tab", { name, exact: true });
  if (await tab.count()) {
    await tab.click();
  } else {
    if (path.includes("/")) {
      const folder = path.slice(0, path.indexOf("/"));
      const item = page.getByRole("treeitem", { name: new RegExp(`^${name.replace(".", "\\.")}`) });
      if (!(await item.isVisible())) await page.getByRole("treeitem", { name: new RegExp(`^${folder}`) }).click();
    }
    await page.getByRole("treeitem", { name: new RegExp(`^${name.replace(".", "\\.")}`) }).click();
  }
  await expect(editor(page, path)).toBeVisible();
}

/** Puts the editor's cursor at the start of `line` (one-based) of `path`. */
async function cursorAt(page: Page, path: string, line: number) {
  await openFile(page, path);
  await editor(page, path)
    .locator(".cm-line")
    .nth(line - 1)
    .click({ position: { x: 2, y: 4 } });
  await expect(position(page)).toHaveText(new RegExp(`^Ln ${line}, `));
}

async function forward(page: Page) {
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
}

/** Where the marker word and the current highlight are on page `n`, in client pixels, and whether the canvas has ink under the highlight. */
function measure(page: Page, n: number, marker: string) {
  return page.evaluate(
    ({ n, marker }) => {
      const pageEl = document.querySelector<HTMLElement>(`[data-page="${n}"]:not(.invisible *)`);
      if (!pageEl) return null;
      const hitEl = pageEl.querySelector<HTMLElement>('[data-sync-hit="current"]');
      const walker = document.createTreeWalker(pageEl.querySelector(".textLayer") ?? pageEl, NodeFilter.SHOW_TEXT);
      let node: Text | null = null;
      while (walker.nextNode()) {
        const t = walker.currentNode as Text;
        if (t.data.includes(marker)) {
          node = t;
          break;
        }
      }
      if (!hitEl || !node?.parentElement) return null;
      const r = (el: { getBoundingClientRect(): DOMRect }) => {
        const b = el.getBoundingClientRect();
        return { x: b.left + b.width / 2, y: b.top + b.height / 2, left: b.left, top: b.top, w: b.width, h: b.height };
      };
      const range = document.createRange();
      const at = node.data.indexOf(marker);
      range.setStart(node, at);
      range.setEnd(node, at + marker.length);
      const hit = r(hitEl);
      // Ink: some dark device pixels of the canvas under the highlight.
      const canvas = pageEl.querySelector("canvas");
      let ink = 0;
      let ratio = 0;
      if (canvas) {
        const c = canvas.getBoundingClientRect();
        ratio = canvas.width / c.width;
        const sx = canvas.width / c.width;
        const sy = canvas.height / c.height;
        const x0 = Math.max(0, Math.floor((hit.left - c.left) * sx));
        const y0 = Math.max(0, Math.floor((hit.top - c.top) * sy));
        const w = Math.min(canvas.width - x0, Math.ceil(hit.w * sx));
        const h = Math.min(canvas.height - y0, Math.ceil(hit.h * sy));
        const data = canvas.getContext("2d")?.getImageData(x0, y0, Math.max(1, w), Math.max(1, h)).data;
        // Small glyphs (25 %: 2.5 px) are anti-aliased grey: anything clearly off the white page counts.
        if (data) for (let i = 0; i < data.length; i += 4) if ((data[i] ?? 255) < 224 && (data[i + 3] ?? 0) > 0) ink++;
      }
      return { hit, page: r(pageEl), span: r(node.parentElement), word: r(range), ink, ratio, dpr: devicePixelRatio };
    },
    { n, marker },
  );
}

/** Scrolls the pages so the marker word is in the middle of the view; returns its centre (client pixels). */
function revealWord(page: Page, n: number, marker: string) {
  return page.evaluate(
    ({ n, marker }) => {
      const scroller = document.querySelector<HTMLElement>('[role="document"][aria-label="PDF pages"]');
      const pageEl = document.querySelector<HTMLElement>(`[data-page="${n}"]:not(.invisible *)`);
      const layer = pageEl?.querySelector(".textLayer");
      if (!scroller || !layer) return null;
      const walker = document.createTreeWalker(layer, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const t = walker.currentNode as Text;
        const at = t.data.indexOf(marker);
        if (at < 0) continue;
        const range = document.createRange();
        range.setStart(t, at);
        range.setEnd(t, at + marker.length);
        const view = scroller.getBoundingClientRect();
        let b = range.getBoundingClientRect();
        scroller.scrollTop += b.top + b.height / 2 - (view.top + view.height / 2);
        scroller.scrollLeft += b.left + b.width / 2 - (view.left + view.width / 2);
        b = range.getBoundingClientRect();
        return { x: b.left + b.width / 2, y: b.top + b.height / 2 };
      }
      return null;
    },
    { n, marker },
  );
}

/**
 * Lets the page react to what just happened (two animation frames, then
 * `ms`): for "nothing else happens" checks, after polling for the answers
 * themselves.
 */
const settle = (page: Page, ms = 100) =>
  page.evaluate(
    (ms) => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, ms)))),
    ms,
  );

/** Alt/Option+Click at a client point. */
async function altClick(page: Page, at: { x: number; y: number }) {
  await page.keyboard.down("Alt");
  await page.mouse.click(at.x, at.y);
  await page.keyboard.up("Alt");
}

const hook = (page: Page, what: "rotate" | "zoom", value: number) =>
  page.evaluate(
    ({ what, value }) => {
      const h = (window as unknown as Probe).__LATEX_EDITOR_PDF_HOOK__;
      if (what === "rotate") h.rotate?.(value);
      else h.zoom?.(value);
    },
    { what, value },
  );

/** The text layer of page `n` holds `marker` (painted at the current zoom and rotation). */
async function markerShown(page: Page, n: number, marker: string) {
  await painted(page, n);
  await expect(pageBox(page, n).locator(".textLayer")).toContainText(marker, { timeout: 15_000 });
}

async function expectCleanConsole(page: Page) {
  expect(await probe(page, "__csp")).toEqual([]);
  const log = await probe(page, "__console");
  expect(log.filter((l) => /RenderingCancelled|TextLayer task cancelled|pageerror|Unable to load/.test(l))).toEqual([]);
}

test.use({ reducedMotion: "reduce" });

// ---- The geometry matrix -------------------------------------------------------------------------------------

/** The highlight is drawn this many CSS pixels around the box (`syncOverlay.ts`). */
const HIT_PAD = 2;

/**
 * Where a SyncTeX box must be drawn on a page (CSS pixels from the page's
 * top-left), stated independently of the app: SyncTeX → PDF user space from
 * the MediaBox's top-left, then PDF.js's viewport for the CropBox, the zoom
 * and the total rotation (clockwise), written out per rotation.
 */
function expectedRect(
  g: { media: number[]; crop: number[] },
  b: { x: number; y: number; width: number; height: number },
  s: number,
  rotation: number,
) {
  const [mx0 = 0, , , my1 = 0] = g.media;
  const [cx0 = 0, cy0 = 0, cx1 = 0, cy1 = 0] = g.crop;
  const css = (x: number, y: number): [number, number] => {
    const px = mx0 + x;
    const py = my1 - y;
    switch (rotation) {
      case 90:
        return [s * (py - cy0), s * (px - cx0)];
      case 180:
        return [s * (cx1 - px), s * (py - cy0)];
      case 270:
        return [s * (cy1 - py), s * (cx1 - px)];
      default:
        return [s * (px - cx0), s * (cy1 - py)];
    }
  };
  const pts = [css(b.x, b.y), css(b.x + b.width, b.y), css(b.x, b.y + b.height), css(b.x + b.width, b.y + b.height)];
  const xs = pts.map((p) => p[0]);
  const ys = pts.map((p) => p[1]);
  return { left: Math.min(...xs), top: Math.min(...ys), width: Math.max(...xs) - Math.min(...xs) };
}

/** The page each marker is on. */
const pageOf = (marker: string) => (marker === "MARKDELTA" || marker === "MARKEPSILON" ? 2 : 1);
const TOLERANCE_PT = 10;

for (const main of ["main.tex", "cropped.tex", "rotated.tex"]) {
  for (const dpr of [1, 2]) {
    for (const rotation of [0, 90, 180, 270]) {
      test.describe(`${main} at DPR ${dpr}, viewer rotation ${rotation}°`, () => {
        test.use({ deviceScaleFactor: dpr });
        test(`forward and Alt+Click on every marker at zoom 50/100/200 %${rotation === 0 ? " (and 25/400 %)" : ""}`, async ({
          page,
        }) => {
          // Bounded: one step per zoom, each with its own limit (CI runners are slower than a laptop).
          test.setTimeout(120_000);
          const rec = recording(main);
          await setup(page, { main });
          const pageRotate = rec.pageBoxes[0]?.rotate ?? 0;
          await hook(page, "rotate", rotation);
          const zooms = rotation === 0 ? [0.25, 0.5, 1, 2, 4] : [0.5, 1, 2];
          let worst = 0;
          let cases = 0;
          for (const zoom of zooms) {
            await test.step(
              `zoom ${zoom * 100}%`,
              async () => {
                await hook(page, "zoom", zoom);
                await expect(toolbar(page).getByText(`${zoom * 100}%`)).toBeVisible();
                for (const q of rec.queries) {
                  const what = `${main} dpr ${dpr} rot ${rotation} zoom ${zoom * 100}% ${q.marker}`;
                  const n = pageOf(q.marker);
                  // Forward: the cursor on the marker's line, Ctrl/Cmd+Shift+Enter.
                  await cursorAt(page, q.path, q.line);
                  const before = (await syncCalls(page, "sync_forward")).length;
                  await forward(page);
                  await expect(announcement(page)).toHaveText(`Page ${n}`);
                  await expect(pageBox(page, n).locator('[data-sync-hit="current"]')).toHaveCount(1);
                  await markerShown(page, n, q.marker);
                  expect((await syncCalls(page, "sync_forward")).length, what).toBe(before + 1);
                  const m = await measure(page, n, q.marker);
                  expect(m, what).not.toBeNull();
                  if (!m) continue;
                  // Across the line (y on an upright page, x on its side), the highlight's centre is
                  // within the tolerance of the centre of the text-layer span holding the word (TRD §6).
                  const sideways = (pageRotate + rotation) % 180 !== 0;
                  const across = (sideways ? Math.abs(m.hit.x - m.span.x) : Math.abs(m.hit.y - m.span.y)) / zoom;
                  expect(across, `${what}: ${across.toFixed(2)} pt across the line`).toBeLessThanOrEqual(TOLERANCE_PT);
                  worst = Math.max(worst, across);
                  cases += 1;
                  // Along the line the word lies inside the line box.
                  const [lo, hi, w] = sideways
                    ? [m.hit.top, m.hit.top + m.hit.h, m.word.y]
                    : [m.hit.left, m.hit.left + m.hit.w, m.word.x];
                  expect(w >= lo && w <= hi, `${what}: the word is inside the line box`).toBe(true);
                  // The whole rectangle, along the line too: the recorded box through an independent
                  // statement of PDF.js's viewport (the highlight is drawn PAD px around the box).
                  const g = rec.pageBoxes[n - 1];
                  const box0 = recordedBoxes(q.view)[0];
                  if (g && box0) {
                    const want = expectedRect(g, box0, zoom, (pageRotate + rotation) % 360);
                    const got = {
                      left: m.hit.left - m.page.left + HIT_PAD,
                      top: m.hit.top - m.page.top + HIT_PAD,
                      width: m.hit.w - 2 * HIT_PAD,
                    };
                    expect(Math.abs(got.left - want.left), `${what}: left edge`).toBeLessThanOrEqual(1.5);
                    expect(Math.abs(got.top - want.top), `${what}: top edge`).toBeLessThanOrEqual(1.5);
                    expect(Math.abs(got.width - want.width), `${what}: width`).toBeLessThanOrEqual(1.5);
                  }
                  expect(m.ink, `${what}: ink under the highlight`).toBeGreaterThan(0);
                  expect(m.dpr).toBe(dpr);
                  // The canvas has the display's pixels (fewer past the 2^24 cap at 400 % on DPR 2).
                  if (zoom <= 2) expect(m.ratio, what).toBeCloseTo(dpr, 1);

                  // Inverse: Alt+Click on the marker word's centre.
                  const word = await revealWord(page, n, q.marker);
                  expect(word, what).not.toBeNull();
                  if (!word) continue;
                  const inv = (await syncCalls(page, "sync_inverse")).length;
                  await altClick(page, word);
                  await expect
                    .poll(async () => (await syncCalls(page, "sync_inverse")).length, { message: what })
                    .toBe(inv + 1);
                  const sent = (await syncCalls(page, "sync_inverse")).at(-1)?.input;
                  const box = recordedBoxes(q.view)[0];
                  expect(sent?.page, what).toBe(n);
                  expect(box, what).toBeDefined();
                  if (box && sent?.x !== undefined && sent.y !== undefined) {
                    // Inside the marker's recorded line box (SyncTeX space).
                    expect(sent.x, `${what}: x`).toBeGreaterThanOrEqual(box.x);
                    expect(sent.x, `${what}: x`).toBeLessThanOrEqual(box.x + box.width);
                    expect(sent.y, `${what}: y`).toBeGreaterThanOrEqual(box.y - 1);
                    expect(sent.y, `${what}: y`).toBeLessThanOrEqual(box.y + box.height + 1);
                  }
                  // The editor opens the file at the exact line, with the focus.
                  await expect(editor(page, q.path)).toBeFocused();
                  await expect(position(page)).toHaveText(`Ln ${q.line}, Col 1`);
                  await expect(announcement(page)).toHaveText(`${q.path}, line ${q.line}`);
                  // No text was selected and no link followed by the Alt+Click.
                  expect(await page.evaluate(() => document.getSelection()?.toString() ?? "")).toBe("");
                }
              },
              { timeout: 45_000 },
            );
          }
          // Reported for TRD §6 (the M0-04 spike measured at most 0.73 pt).
          test.info().annotations.push({
            type: "geometry",
            description: `${cases} cases, worst ${worst.toFixed(3)} pt across the line`,
          });
          console.log(`GEOMETRY ${main} dpr ${dpr} rot ${rotation}: ${cases} cases, worst ${worst.toFixed(3)} pt`);
          await expectCleanConsole(page);
        });
      });
    }
  }
}

// ---- Guards and messages -------------------------------------------------------------------------------------

const DIFFERENT_REVISION = "This location belongs to a different revision of the file.";
const scrollTop = (page: Page) => pages(page).evaluate((el) => el.scrollTop);
const hits = (page: Page) => pdfPane(page).locator("[data-sync-hit]");
const forwardCalls = async (page: Page) => (await syncCalls(page, "sync_forward")).length;
const disk = (page: Page, path: string, text: string) =>
  page.evaluate(
    ({ path, text }) =>
      (
        window as unknown as { __LATEX_EDITOR_MOCK_DISK__: { write(p: string, t: string): void } }
      ).__LATEX_EDITOR_MOCK_DISK__.write(path, text),
    { path, text },
  );

test("a dirty buffer blocks both directions; Save and build saves, builds, and sync works again", async ({ page }) => {
  test.setTimeout(90_000);
  await setup(page, { main: "main.tex" });
  // An unsaved edit at the end of line 8 (the line numbers stay).
  await cursorAt(page, "main.tex", 8);
  await page.keyboard.press("End");
  await page.keyboard.type(" Edited");
  await forward(page);
  await expect(syncMessage(page)).toContainText(DIFFERENT_REVISION);
  expect(await forwardCalls(page)).toBe(0);
  await expect(hits(page)).toHaveCount(0);

  // Inverse: the answer's file has unsaved edits: no jump.
  await cursorAt(page, "main.tex", 1);
  const word = await revealWord(page, 1, "MARKBETA");
  if (!word) throw new Error("no MARKBETA");
  await altClick(page, word);
  await expect.poll(async () => (await syncCalls(page, "sync_inverse")).length).toBe(1);
  await expect(syncMessage(page)).toContainText(DIFFERENT_REVISION);
  await expect(position(page)).toHaveText("Ln 1, Col 1");

  // Save and build: everything is saved, then a manual Build.
  await syncMessage(page).getByRole("button", { name: "Save and build" }).click();
  await expect(syncMessage(page)).toBeEmpty();
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_ACKS__"), { timeout: 20_000 }).toEqual(["valid", "valid"]);
  await expect(page.getByRole("tab", { name: "main.tex" }).getByRole("img", { name: "unsaved changes" })).toHaveCount(
    0,
  );
  await cursorAt(page, "main.tex", 8);
  await forward(page);
  await expect(announcement(page)).toHaveText("Page 1");
  await expect(currentHit(page)).toHaveCount(1);
  await expectCleanConsole(page);
});

test("a STALE_VERSION answer gets the same notice: the file changed on disk after the build", async ({ page }) => {
  await setup(page, { main: "main.tex" });
  await cursorAt(page, "capítulos/sección.tex", 4);
  // Another program rewrites the included file (the buffer follows the disk: not dirty).
  await disk(page, "capítulos/sección.tex", "% Changed elsewhere.\nAcentos.\n\nMARKGAMMA lives in an included file.\n");
  await expect(editor(page, "capítulos/sección.tex")).toContainText("Changed elsewhere");
  await cursorAt(page, "capítulos/sección.tex", 4);
  await forward(page);
  await expect(syncMessage(page)).toContainText(DIFFERENT_REVISION);
  await expect(syncMessage(page).getByRole("button", { name: "Save and build" })).toBeVisible();
  // The backend refused it (the frontend could not know).
  expect((await syncCalls(page, "sync_forward")).map((c) => c.input.path)).toEqual(["capítulos/sección.tex"]);
  await expect(hits(page)).toHaveCount(0);

  // Inverse on the changed file: refused too, the editor doesn't move.
  await cursorAt(page, "main.tex", 1);
  const word = await revealWord(page, 1, "MARKGAMMA");
  if (!word) throw new Error("no MARKGAMMA");
  await altClick(page, word);
  await expect.poll(async () => (await syncCalls(page, "sync_inverse")).length).toBe(1);
  await expect(syncMessage(page)).toContainText(DIFFERENT_REVISION);
  await expect(editor(page, "main.tex")).toBeVisible();
  await expect(position(page)).toHaveText("Ln 1, Col 1");
  await expectCleanConsole(page);
});

test("no match: an empty answer says so and moves nothing, either way", async ({ page }) => {
  await setup(page, { main: "main.tex" });
  // Line 4 (the geometry package) has no recorded answer: the mock gives an empty list.
  await cursorAt(page, "main.tex", 4);
  await pages(page).evaluate((el) => {
    el.scrollTop = 200;
  });
  const before = await scrollTop(page);
  await forward(page);
  await expect(syncMessage(page)).toContainText("No matching location in the PDF.");
  expect(await forwardCalls(page)).toBe(1);
  await expect(hits(page)).toHaveCount(0);
  expect(await scrollTop(page)).toBe(before);
  await expect(announcement(page)).toBeEmpty();

  // Inverse in the empty top margin: nothing, and the editor stays.
  await pages(page).evaluate((el) => {
    el.scrollTop = 0;
  });
  const margin = await pageBox(page, 1).boundingBox();
  if (!margin) throw new Error("no page 1");
  await altClick(page, { x: margin.x + 10, y: margin.y + 10 });
  await expect.poll(async () => (await syncCalls(page, "sync_inverse")).length).toBe(1);
  await expect(syncMessage(page)).toContainText("No matching location in the source.");
  await expect(position(page)).toHaveText("Ln 4, Col 1");
  await expectCleanConsole(page);
});

test("a box outside the visible CropBox is reported, not scrolled to", async ({ page }) => {
  // M0-04's first crop of cropped.tex: [40 80 520 760] leaves MARKCROPA's line above the visible area (finding 5).
  await setup(page, {
    main: "cropped.tex",
    sync: { pageBoxes: [{ media: [0, 0, 595.276, 841.89], crop: [40, 80, 520, 760], rotate: 0 }] },
  });
  await hook(page, "zoom", 2);
  await expect(toolbar(page).getByText("200%")).toBeVisible();
  await pages(page).evaluate((el) => {
    el.scrollTop = 600;
  });
  const before = await scrollTop(page);
  await cursorAt(page, "cropped.tex", 6);
  await forward(page);
  await expect(syncMessage(page)).toContainText("The location is outside the visible page area.");
  await expect(hits(page)).toHaveCount(0);
  expect(await scrollTop(page)).toBe(before);
  // MARKCROPB is inside: it is shown.
  await cursorAt(page, "cropped.tex", 10);
  await forward(page);
  await expect(announcement(page)).toHaveText("Page 1");
  await expect(currentHit(page)).toHaveCount(1);
  await expect(syncMessage(page)).toBeEmpty();
});

test("hasSyncTex: false disables both actions with a visible, associated explanation", async ({ page }) => {
  const why = "This PDF has no SyncTeX data, so source and PDF can't be linked.";
  await setup(page, {
    main: "main.tex",
    files: { ...PROJECT_FILES, "main.tex": `${PROJECT_FILES["main.tex"]}% mock: no-synctex\n` },
  });
  await expect(pdfPane(page).getByText(why)).toBeVisible();
  for (const name of ["Show in PDF", "Go to source from selected point"]) {
    const button = toolbar(page).getByRole("button", { name });
    await expect(button).toHaveAttribute("aria-disabled", "true");
    await expect(button).toHaveAccessibleDescription(why);
  }
  // The shortcut explains instead of calling the backend; Alt+Click does nothing either.
  await cursorAt(page, "main.tex", 8);
  await forward(page);
  await expect(syncMessage(page)).toContainText(why);
  const word = await revealWord(page, 1, "MARKALPHA");
  if (!word) throw new Error("no MARKALPHA");
  await altClick(page, word);
  await expect(position(page)).toHaveText("Ln 8, Col 1");
  // The editor's menu item is disabled too, and says why.
  await editor(page, "main.tex").click({ button: "right" });
  const menu = page.getByRole("menu");
  await expect(menu.getByRole("menuitem", { name: /Show in PDF/ })).toHaveAttribute("aria-disabled", "true");
  await expect(menu.getByText(why)).toBeVisible();
  await page.keyboard.press("Escape");
  expect(await syncCalls(page)).toEqual([]);
});

test("alternatives: one source line on two pages cycles 1 of 4 … 4 of 4 with buttons and F4 / Shift+F4, announced", async ({
  page,
}) => {
  await setup(page, { main: "alternatives.tex" });
  await cursorAt(page, "alternatives.tex", 8);
  await forward(page);
  const control = pdfPane(page).getByRole("group", { name: "SyncTeX locations" });
  const count = control.locator("[data-sync-count]");
  await expect(count).toHaveText("1 of 4");
  await expect(announcement(page)).toHaveText("Page 1, match 1 of 4");
  await expect(currentHit(page)).toHaveCount(1);
  await expect(pageBox(page, 1).locator('[data-sync-hit="current"]')).toHaveAttribute("data-n", "1");
  // The alternatives on the painted pages are drawn dimmer and numbered.
  await expect(pageBox(page, 1).locator('[data-sync-hit="alternative"]')).toHaveAttribute("data-n", "2");
  await control.getByRole("button", { name: "Next location" }).click();
  await expect(count).toHaveText("2 of 4");
  await expect(announcement(page)).toHaveText("Page 1, match 2 of 4");
  await page.keyboard.press("F4");
  await expect(count).toHaveText("3 of 4");
  await expect(announcement(page)).toHaveText("Page 2, match 3 of 4");
  await expect(pageBox(page, 2).locator('[data-sync-hit="current"]')).toHaveAttribute("data-n", "3");
  await page.keyboard.press("F4");
  await expect(count).toHaveText("4 of 4");
  await page.keyboard.press("F4");
  await expect(count).toHaveText("1 of 4");
  await page.keyboard.press("Shift+F4");
  await expect(count).toHaveText("4 of 4");
  await control.getByRole("button", { name: "Previous location" }).click();
  await expect(count).toHaveText("3 of 4");
  // Only the one forward action called the backend.
  expect(await forwardCalls(page)).toBe(1);
  expect(await syncCalls(page, "sync_inverse")).toEqual([]);
  await expectCleanConsole(page);
});

// ---- No loops -------------------------------------------------------------------------------------------------

test("no loops: one forward is one call; the cursor, scrolling and plain clicks call nothing and move nothing", async ({
  page,
}) => {
  await setup(page, { main: "main.tex" });
  const syncs = async () => (await syncCalls(page)).filter((c) => c.command !== "artifact_page_boxes").length;
  await cursorAt(page, "main.tex", 17);
  const before = await scrollTop(page);
  await forward(page);
  await expect(announcement(page)).toHaveText("Page 2");
  await expect(pageBox(page, 2).locator('[data-sync-hit="current"]')).toHaveCount(1);
  expect(await scrollTop(page)).not.toBe(before);
  // The scroll and the highlight it caused start nothing else (a loop would call again within frames).
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_SYNC_DONE__")).toBe(1);
  await settle(page, 500);
  expect(await syncs()).toBe(1);
  await expect(editor(page, "main.tex")).toBeFocused();
  await expect(position(page)).toHaveText("Ln 17, Col 1");

  // Moving the cursor never scrolls the PDF.
  const scrolled = await scrollTop(page);
  for (let i = 0; i < 5; i++) await page.keyboard.press("ArrowUp");
  await expect(position(page)).toHaveText("Ln 12, Col 1");
  await settle(page);
  expect(await scrollTop(page)).toBe(scrolled);

  // Scrolling and clicking the PDF (no Alt) never move the editor.
  await pages(page).evaluate((el) => {
    el.scrollTop = 0;
  });
  const box = await pageBox(page, 1).boundingBox();
  if (!box) throw new Error("no page 1");
  await page.mouse.move(box.x + box.width / 2, box.y + 200);
  await page.mouse.wheel(0, 300);
  await page.mouse.click(box.x + box.width / 2, box.y + 200);
  await settle(page);
  await expect(position(page)).toHaveText("Ln 12, Col 1");
  expect(await syncs()).toBe(1);

  // The inverse jump moves the editor once and starts no forward search; the PDF stays.
  const word = await revealWord(page, 1, "MARKALPHA");
  if (!word) throw new Error("no MARKALPHA");
  const top = await scrollTop(page);
  await altClick(page, word);
  await expect(position(page)).toHaveText("Ln 8, Col 1");
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_SYNC_DONE__")).toBe(2);
  await settle(page, 300);
  expect(await syncCalls(page, "sync_inverse")).toHaveLength(1);
  expect(await forwardCalls(page)).toBe(1);
  expect(await scrollTop(page)).toBe(top);
});

test("forward with the PDF pane hidden shows it, then scrolls to the box once it is drawn", async ({ page }) => {
  await setup(page, { main: "main.tex" });
  await page.getByRole("button", { name: "Show or hide the PDF" }).click();
  await expect(pdfPane(page)).toHaveCount(0);
  await cursorAt(page, "main.tex", 17);
  await forward(page);
  await expect(pdfPane(page)).toBeVisible();
  await expect(pageBox(page, 2).locator('[data-sync-hit="current"]')).toHaveCount(1, { timeout: 20_000 });
  await expect(announcement(page)).toHaveText("Page 2");
  // The box is in view (scrolled to it), and the focus stayed in the editor.
  const view = await pages(page).boundingBox();
  const hit = await currentHit(page).boundingBox();
  if (!view || !hit) throw new Error("no view or highlight");
  expect(hit.y).toBeGreaterThanOrEqual(view.y);
  expect(hit.y + hit.height).toBeLessThanOrEqual(view.y + view.height);
  await expect(editor(page, "main.tex")).toBeFocused();
});

test("a double activation applies only the latest answer", async ({ page }) => {
  // The first answer is held back until after the second one.
  await setup(page, { main: "main.tex", sync: { delays: [700, 0] } });
  await cursorAt(page, "main.tex", 8);
  await forward(page);
  await cursorAt(page, "main.tex", 17);
  await forward(page);
  await expect(announcement(page)).toHaveText("Page 2");
  await expect(pageBox(page, 2).locator('[data-sync-hit="current"]')).toHaveCount(1);
  // The older answer (MARKALPHA, page 1) arrives later (both answered) and changes nothing.
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_SYNC_DONE__"), { timeout: 10_000 }).toBe(2);
  await settle(page);
  expect(await forwardCalls(page)).toBe(2);
  await expect(hits(page)).toHaveCount(1);
  await expect(pageBox(page, 2).locator('[data-sync-hit="current"]')).toHaveCount(1);
  await expect(announcement(page)).toHaveText("Page 2");
});

test("a new Artifact (and Escape) clears the highlight and its alternatives", async ({ page }) => {
  await setup(page, { main: "alternatives.tex" });
  const control = pdfPane(page).getByRole("group", { name: "SyncTeX locations" });
  await cursorAt(page, "alternatives.tex", 8);
  await forward(page);
  await expect(currentHit(page)).toHaveCount(1);
  await expect(control).toContainText("1 of 4");
  await build(page);
  await expect.poll(() => probe(page, "__LATEX_EDITOR_MOCK_ACKS__"), { timeout: 20_000 }).toEqual(["valid", "valid"]);
  await expect(control).toHaveCount(0);
  await painted(page, 1);
  await expect(hits(page)).toHaveCount(0);
  // F4 has nothing left to move through.
  await page.keyboard.press("F4");
  await expect(hits(page)).toHaveCount(0);
  await cursorAt(page, "alternatives.tex", 8);
  await forward(page);
  await expect(currentHit(page)).toHaveCount(1);
  await expect(control).toContainText("1 of 4");
  await page.keyboard.press("Escape");
  await expect(hits(page)).toHaveCount(0);
  await expect(control).toHaveCount(0);
});

// ---- Keyboard only -------------------------------------------------------------------------------------------

/** Selects `length` characters of page `n`'s text layer from the start of `marker` (what a user's drag does). */
function selectText(page: Page, n: number, marker: string, length: number) {
  return page.evaluate(
    ({ n, marker, length }) => {
      const layer = document.querySelector(`[data-page="${n}"]:not(.invisible *) .textLayer`);
      const walker = document.createTreeWalker(layer ?? document.body, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const t = walker.currentNode as Text;
        const at = t.data.indexOf(marker);
        if (at < 0) continue;
        const r = document.createRange();
        r.setStart(t, at);
        r.setEnd(t, Math.min(t.length, at + length));
        document.getSelection()?.removeAllRanges();
        document.getSelection()?.addRange(r);
        return true;
      }
      return false;
    },
    { n, marker, length },
  );
}

test("keyboard only: Ctrl/Cmd+Shift+Enter, Escape, Go to source from the selection, the chooser and the notice", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await setup(page, { main: "main.tex", sync: { inverseAlso: [{ path: "capítulos/sección.tex", line: 4 }] } });
  await openFile(page, "main.tex");
  // The cursor to line 12 with the keyboard, then forward: the focus stays in the editor.
  await editor(page, "main.tex").focus();
  await page.keyboard.press("ControlOrMeta+Home");
  for (let i = 1; i < 12; i++) await page.keyboard.press("ArrowDown");
  await expect(position(page)).toHaveText("Ln 12, Col 1");
  await forward(page);
  await expect(currentHit(page)).toHaveCount(1);
  await expect(announcement(page)).toHaveText("Page 1");
  await expect(editor(page, "main.tex")).toBeFocused();
  // No collision: CodeMirror inserted no line and Build's Ctrl/Cmd+Enter did not run.
  await expect(position(page)).toHaveText("Ln 12, Col 1");
  await expect(page.getByRole("tab", { name: "main.tex" }).getByRole("img", { name: "unsaved changes" })).toHaveCount(
    0,
  );
  await page.waitForTimeout(300);
  expect(await probe(page, "__LATEX_EDITOR_MOCK_ACKS__")).toEqual(["valid"]);
  await expect(status(page)).toHaveText("Build: succeeded");
  await page.keyboard.press("Escape");
  await expect(hits(page)).toHaveCount(0);
  await expect(editor(page, "main.tex")).toBeFocused();

  // "Go to source from selected point" without a selection: a spoken hint, the focus stays on the button.
  await pages(page).focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("End");
  const goToSource = toolbar(page).getByRole("button", { name: "Go to source from selected point" });
  await expect(goToSource).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(syncMessage(page)).toContainText("Select text in the PDF first.");
  await expect(goToSource).toBeFocused();

  // A selection on page 2 starting at MARKDELTA (D7: its start is the point).
  await pages(page).evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await markerShown(page, 2, "MARKDELTA");
  expect(await selectText(page, 2, "MARKDELTA", 20)).toBe(true);
  await page.keyboard.press("Enter");
  // Two locations: the chooser; Escape returns the focus to the button.
  const chooser = page.getByRole("dialog", { name: "Choose a source location" });
  await expect(chooser).toBeVisible();
  await expect(chooser.getByRole("listitem")).toHaveText(["main.tex, line 17", "capítulos/sección.tex, line 4"]);
  await page.keyboard.press("Escape");
  await expect(chooser).toHaveCount(0);
  await expect(goToSource).toBeFocused();
  // Again, and the keyboard picks the first: the editor gets the focus at the line.
  await page.keyboard.press("Enter");
  await expect(chooser).toBeVisible();
  await expect(chooser.getByRole("button", { name: "main.tex, line 17" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(chooser).toHaveCount(0);
  await expect(editor(page, "main.tex")).toBeFocused();
  await expect(position(page)).toHaveText("Ln 17, Col 1");
  await expect(announcement(page)).toHaveText("main.tex, line 17");

  // A notice (an unsaved edit): Dismiss returns the focus where the action started (the editor).
  await page.keyboard.type("x");
  await forward(page);
  await expect(syncMessage(page)).toContainText(DIFFERENT_REVISION);
  await syncMessage(page).getByRole("button", { name: "Dismiss" }).focus();
  await page.keyboard.press("Enter");
  await expect(syncMessage(page)).toBeEmpty();
  await expect(editor(page, "main.tex")).toBeFocused();
  await expectCleanConsole(page);
});

test("Alt+drag selects no text; the PDF's context menu goes to source from the selection's start", async ({ page }) => {
  await setup(page, { main: "main.tex" });
  const word = await revealWord(page, 1, "MARKBETA");
  if (!word) throw new Error("no MARKBETA");
  await cursorAt(page, "main.tex", 1);
  // Alt+drag along the line (from inside the word): no selection (a plain drag selects) and no sync.
  await page.keyboard.down("Alt");
  await page.mouse.move(word.x, word.y);
  await page.mouse.down();
  await page.mouse.move(word.x + 80, word.y, { steps: 5 });
  await page.mouse.up();
  await page.keyboard.up("Alt");
  expect(await page.evaluate(() => document.getSelection()?.toString() ?? "")).toBe("");
  await settle(page, 200);
  expect(await syncCalls(page, "sync_inverse")).toEqual([]);
  await expect(position(page)).toHaveText("Ln 1, Col 1");
  // A short Alt+Click (the pointer moves less than the slop) still goes to the source.
  await page.keyboard.down("Alt");
  await page.mouse.move(word.x, word.y);
  await page.mouse.down();
  await page.mouse.move(word.x + 2, word.y);
  await page.mouse.up();
  await page.keyboard.up("Alt");
  await expect(position(page)).toHaveText("Ln 12, Col 1");
  expect(await syncCalls(page, "sync_inverse")).toHaveLength(1);
  // A plain drag selects from inside MARKBETA; the context menu's Go to source uses the selection's start.
  await cursorAt(page, "main.tex", 1);
  const again = await revealWord(page, 1, "MARKBETA");
  if (!again) throw new Error("no MARKBETA");
  await page.mouse.move(again.x, again.y);
  await page.mouse.down();
  await page.mouse.move(again.x + 80, again.y, { steps: 5 });
  await page.mouse.up();
  expect(await page.evaluate(() => document.getSelection()?.toString() ?? "")).toMatch(/^[A-Z]*BETA/);
  await page.mouse.click(again.x + 40, again.y, { button: "right" });
  const menu = page.getByRole("menu", { name: "PDF actions" });
  await menu.getByRole("menuitem", { name: "Go to source from selected point" }).click();
  await expect(menu).toHaveCount(0);
  await expect(editor(page, "main.tex")).toBeFocused();
  await expect(position(page)).toHaveText("Ln 12, Col 1");
});

test("Alt+Click on a link asks for the source and does not follow the link; a plain click does", async ({ page }) => {
  // The mock Build's own PDF: 3 pages, page 1 with a `Link` annotation to page 3 (M5-02).
  await setup(page, {
    main: "main.tex",
    recordedPdf: false,
    files: { "main.tex": "% mock: pdf-links\n% mock: pdf-pages=3\n\\documentclass{article}\n" },
  });
  const link = pageBox(page, 1).getByRole("link", { name: "Link to page 3" });
  await expect(link).toBeVisible();
  const box = await link.boundingBox();
  if (!box) throw new Error("no link");
  const at = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  const field = toolbar(page).getByRole("textbox", { name: /^Page, 1 to / });
  await altClick(page, at);
  // The click went to inverse search (nothing recorded for this PDF), not to the link.
  await expect.poll(async () => (await syncCalls(page, "sync_inverse")).length).toBe(1);
  await expect(syncMessage(page)).toContainText("No matching location in the source.");
  await settle(page, 200);
  await expect(field).toHaveValue("1");
  expect(await page.evaluate(() => document.getSelection()?.toString() ?? "")).toBe("");
  // (The notice moved the pages down: the link is clicked where it is now.)
  await link.click();
  await expect(field).toHaveValue("3");
  expect(await syncCalls(page, "sync_inverse")).toHaveLength(1);
});

test("a far page outside the render window: the view scrolls there first, the highlight is drawn once it is painted", async ({
  page,
}) => {
  // The mock Build's own 20-page PDF (Letter); "Page 17" is drawn at (72, 400) in 36 pt Helvetica.
  await setup(page, {
    main: "main.tex",
    recordedPdf: false,
    files: { "main.tex": "% mock: pdf-pages=20\n\\documentclass{article}\n" },
    sync: { recorded: false, forwardBox: { page: 17, x: 72, y: 392 - 26, width: 140, height: 26 } },
  });
  // Only pages near the top are painted (render window: the page in view ±2).
  await expect(pageBox(page, 17)).toHaveAttribute("data-state", "placeholder");
  await cursorAt(page, "main.tex", 1);
  // The toolbar button, with a real mouse click.
  await toolbar(page).getByRole("button", { name: "Show in PDF" }).click();
  await expect(announcement(page)).toHaveText("Page 17");
  await painted(page, 17);
  const hit = pageBox(page, 17).locator('[data-sync-hit="current"]');
  await expect(hit).toHaveCount(1);
  await markerShown(page, 17, "Page 17");
  const m = await measure(page, 17, "Page 17");
  if (!m) throw new Error("no measurement");
  const zoom = (m.page.w || 1) / 612;
  expect(Math.abs(m.hit.y - m.word.y) / zoom).toBeLessThanOrEqual(TOLERANCE_PT);
  expect(m.word.x).toBeGreaterThan(m.hit.left);
  expect(m.word.x).toBeLessThan(m.hit.left + m.hit.w);
  // In view, and only one forward call; the click left the focus on the button.
  const view = await pages(page).boundingBox();
  const box = await hit.boundingBox();
  if (!view || !box) throw new Error("no view or highlight");
  expect(box.y).toBeGreaterThanOrEqual(view.y);
  expect(box.y + box.height).toBeLessThanOrEqual(view.y + view.height);
  expect(await forwardCalls(page)).toBe(1);
  await expect(toolbar(page).getByRole("button", { name: "Show in PDF" })).toBeFocused();
});

test("SyncTeX's wrong inverse answer (a line the point is not on) is dropped: no jump, said so", async ({ page }) => {
  // As the real CLI answers `main.tex` line 9 on `multi-file`'s "Equation~\eqref" (M5-04 review):
  // here MARKALPHA's point is answered with line 10, whose boxes don't hold it.
  await setup(page, { main: "main.tex", sync: { editAnswer: [{ path: "main.tex", line: 10 }] } });
  await cursorAt(page, "main.tex", 1);
  const word = await revealWord(page, 1, "MARKALPHA");
  if (!word) throw new Error("no MARKALPHA");
  await altClick(page, word);
  await expect(syncMessage(page)).toContainText("No matching location in the source.");
  await expect(position(page)).toHaveText("Ln 1, Col 1");
});

test("STALE_VERSION reasons: a file not in the PDF says so, with no Save and build", async ({ page }) => {
  await setup(page, { main: "main.tex" });
  // A file added after the Build (not in its manifest).
  await disk(page, "notas.tex", "Notas.\n");
  await cursorAt(page, "notas.tex", 1);
  await forward(page);
  await expect(syncMessage(page)).toContainText("This file isn't part of the PDF.");
  await expect(syncMessage(page).getByRole("button", { name: "Save and build" })).toHaveCount(0);
});

test.describe("compact width", () => {
  test.use({ viewport: { width: 900, height: 820 } });
  test("forward swaps the editor for the PDF, which takes the focus; Alt+Click swaps back to the editor", async ({
    page,
  }) => {
    await setup(page, { main: "main.tex", painted: false });
    const show = (name: string) => page.getByRole("button", { name, exact: true });
    await show("Editor").click();
    // Compact width collapses the sidebar: open it to reach the file.
    await page.getByRole("button", { name: "Show or hide the sidebar" }).click();
    await cursorAt(page, "main.tex", 17);
    await forward(page);
    await expect(pdfPane(page)).toBeVisible();
    await expect(page.getByRole("textbox", { name: "Editor: main.tex" })).toHaveCount(0);
    await expect(pageBox(page, 2).locator('[data-sync-hit="current"]')).toHaveCount(1, { timeout: 20_000 });
    // The focus moved into the PDF pane (not left on the page's body).
    expect(await pdfPane(page).evaluate((el) => el.contains(document.activeElement))).toBe(true);
    const word = await revealWord(page, 2, "MARKDELTA");
    if (!word) throw new Error("no MARKDELTA");
    await altClick(page, word);
    await expect(editor(page, "main.tex")).toBeFocused();
    await expect(position(page)).toHaveText("Ln 17, Col 1");
  });
});

// ---- Phase gate (M5) ------------------------------------------------------------------------------------------

test("phase gate: edit → Build → PDF → source → fix, keeping the last PDF on failure", async ({ page }) => {
  test.setTimeout(120_000);
  await setup(page, { main: "main.tex" });
  const acks = () => probe(page, "__LATEX_EDITOR_MOCK_ACKS__");
  // Edit the chapter (the end of its marker line, so line numbers stay) and save: the auto Build updates the PDF.
  await pages(page).evaluate((el) => {
    el.scrollTop = 300;
  });
  await cursorAt(page, "capítulos/sección.tex", 4);
  await page.keyboard.press("End");
  await page.keyboard.type(" Edited.");
  await page.keyboard.press("ControlOrMeta+s");
  await expect.poll(acks, { timeout: 20_000 }).toEqual(["valid", "valid"]);
  await expect(status(page)).toHaveText("Build: succeeded");
  // The new PDF keeps the position.
  await painted(page, 1);
  expect(Math.abs((await scrollTop(page)) - 300)).toBeLessThanOrEqual(2);
  // Forward to the edited line.
  await cursorAt(page, "capítulos/sección.tex", 4);
  await forward(page);
  await expect(announcement(page)).toHaveText("Page 1");
  await expect(currentHit(page)).toHaveCount(1);

  // An error in the chapter: the Build fails, the previous PDF stays with its banner.
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("\\thisMacroDoesNotExist{}");
  await page.keyboard.press("ControlOrMeta+s");
  await expect(status(page)).toHaveText("Build: failed", { timeout: 20_000 });
  await expect(pdfPane(page).getByText(/^Result of the last successful build, /)).toBeVisible();
  await expect(pageBox(page, 1)).toHaveAttribute("data-state", "rendered");
  expect(await acks()).toEqual(["valid", "valid"]);
  // Forward on the changed file is refused; the unchanged file still navigates.
  await cursorAt(page, "capítulos/sección.tex", 4);
  await forward(page);
  await expect(syncMessage(page)).toContainText(DIFFERENT_REVISION);
  await cursorAt(page, "main.tex", 8);
  await forward(page);
  await expect(announcement(page)).toHaveText("Page 1");
  await expect(currentHit(page)).toHaveCount(1);

  // Fix it and build: Alt+Click goes back to the source line.
  await openFile(page, "capítulos/sección.tex");
  await editor(page, "capítulos/sección.tex").focus();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.press("Shift+Home");
  await page.keyboard.press("Backspace");
  await page.keyboard.press("ControlOrMeta+s");
  await expect.poll(acks, { timeout: 20_000 }).toEqual(["valid", "valid", "valid"]);
  await expect(status(page)).toHaveText("Build: succeeded");
  await expect(pdfPane(page).getByText(/^Result of the last successful build, /)).toHaveCount(0);
  await painted(page, 1);
  await cursorAt(page, "main.tex", 1);
  const word = await revealWord(page, 1, "MARKGAMMA");
  if (!word) throw new Error("no MARKGAMMA");
  await altClick(page, word);
  await expect(editor(page, "capítulos/sección.tex")).toBeFocused();
  await expect(position(page)).toHaveText("Ln 4, Col 1");
  await expect(announcement(page)).toHaveText("capítulos/sección.tex, line 4");
  await expectCleanConsole(page);
});
