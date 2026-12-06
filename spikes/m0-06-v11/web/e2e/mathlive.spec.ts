import { mkdirSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, type Page, test } from "@playwright/test";
import { hasPlaceholder, requiredPackages, wrapEquation } from "../src/equation";
import { compile, findPdflatex, firstError } from "../tests/tex";

const REPORTS = fileURLToPath(new URL("../../reports/", import.meta.url));
const ORIGIN = "http://localhost:4180";
const results: Record<string, unknown> = {};

interface Session {
  requests: { url: string; method: string; status?: number }[];
  consoleErrors: string[];
}

async function open(page: Page, query: string): Promise<Session> {
  const s: Session = { requests: [], consoleErrors: [] };
  page.on("request", (r) => s.requests.push({ url: r.url(), method: r.method() }));
  page.on("response", (r) => {
    const e = s.requests.find((x) => x.url === r.url() && x.status === undefined);
    if (e) e.status = r.status();
  });
  page.on("console", (m) => {
    if (m.type() === "error") s.consoleErrors.push(m.text());
  });
  await page.addInitScript(() => {
    (window as unknown as { __csp: string[] }).__csp = [];
    addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __csp: string[] }).__csp.push(`${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  await page.goto(`/index.html?${query}`);
  await page.waitForFunction(() => customElements.get("math-field") !== undefined);
  return s;
}

const violations = (page: Page) => page.evaluate(() => (window as unknown as { __csp: string[] }).__csp);

/** Sets a value, renders, and returns the rendered box of the formula inside the shadow root. */
async function renderBox(page: Page, latex: string) {
  return page.evaluate(async (v) => {
    const mf = document.querySelector("math-field") as HTMLElement & { setValue(v: string): void };
    mf.setValue(v);
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const content = mf.shadowRoot?.querySelector(".ML__latex") as HTMLElement | null;
    const r = content?.getBoundingClientRect();
    return r ? { w: Math.round(r.width), h: Math.round(r.height) } : null;
  }, latex);
}

const PROBE = "\\frac{a}{b}+\\sqrt{x^2+1}+\\sum_{i=1}^{n} i+\\begin{pmatrix}1&0\\\\0&1\\end{pmatrix}";

async function exercise(page: Page) {
  // Typing, the virtual keyboard and the context menu all go through MathLive's innerHTML paths.
  await page.locator("math-field").click();
  await page.keyboard.type("x^2");
  await page.evaluate(() => (window as unknown as { mathVirtualKeyboard: { show(): void } }).mathVirtualKeyboard.show());
  await expect(page.locator(".ML__keyboard")).toBeVisible();
  await page.evaluate(() => (window as unknown as { mathVirtualKeyboard: { hide(): void } }).mathVirtualKeyboard.hide());
  return renderBox(page, PROBE);
}

function sameOriginOnly(s: Session) {
  const foreign = s.requests.filter((r) => !r.url.startsWith(ORIGIN) && !r.url.startsWith("data:"));
  expect(foreign, "no remote loads").toEqual([]);
}

test.afterAll(() => {
  mkdirSync(REPORTS, { recursive: true });
  writeFileSync(`${REPORTS}mathlive-webkit.json`, `${JSON.stringify(results, null, 2)}\n`);
});

test("Tauri CSP as-is: local assets and fonts work, only style attributes are blocked", async ({ page }) => {
  const s = await open(page, "csp=tauri");
  expect(await page.evaluate(() => window.__spike.fontsReady())).toBe(true);
  const box = await exercise(page);
  const v = await violations(page);
  sameOriginOnly(s);
  const fonts = s.requests.filter((r) => r.url.includes("/mathlive/fonts/"));
  expect(fonts.length).toBeGreaterThan(0);
  expect(fonts.every((r) => r.status === 200)).toBe(true);
  expect(s.requests.some((r) => r.method === "HEAD"), "no HEAD probe with an absolute fontsDirectory").toBe(false);
  expect(s.requests.some((r) => r.url.includes("sounds"))).toBe(false);
  // The only blocked thing is the parsed `style="…"` attribute in MathLive's generated markup.
  expect(v.length).toBeGreaterThan(0);
  expect(v.every((x) => /^style-src(-attr)? /.test(x)), v.join("\n")).toBe(true);
  // Without style attributes MathLive's layout collapses (vertical metrics live in inline styles).
  const p = await page.context().newPage();
  await open(p, "csp=attr");
  await p.evaluate(() => window.__spike.fontsReady());
  const ref = await renderBox(p, PROBE);
  await p.close();
  expect(box?.h ?? 0).toBeLessThan((ref?.h ?? 0) * 0.75);
  results.tauriCsp = {
    violations: v.length,
    distinct: [...new Set(v)],
    box,
    referenceBox: ref,
    fontRequests: fonts.length,
    consoleErrors: [...new Set(s.consoleErrors)],
  };
  await page.screenshot({ path: `${REPORTS}mathlive-tauri-csp.png` });
});

test("Tauri CSP + style-src-attr 'unsafe-inline': zero violations", async ({ page }) => {
  const s = await open(page, "csp=attr");
  expect(await page.evaluate(() => window.__spike.fontsReady())).toBe(true);
  const box = await exercise(page);
  sameOriginOnly(s);
  expect(await violations(page)).toEqual([]);
  results.attrCsp = { violations: 0, box, loadedFonts: (await page.evaluate(() => window.__spike.loadedFonts())).length };
  await page.screenshot({ path: `${REPORTS}mathlive-attr-csp.png` });
});

async function fingerprintOf(page: Page) {
  await page.evaluate(() => window.__spike.fontsReady());
  await exercise(page);
  await page.locator("h1").click(); // blur: no caret in the comparison
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  return page.evaluate(() => window.__spike.fingerprint());
}

test("rejected: stylesheet shim keeps the Tauri CSP and every box geometry, but not inline-style semantics", async ({ browser }) => {
  const a = await browser.newPage();
  await open(a, "csp=attr");
  const reference = await fingerprintOf(a);
  await a.close();

  const page = await browser.newPage();
  const s = await open(page, "csp=tauri&shim=1");
  const fp = await fingerprintOf(page);
  sameOriginOnly(s);
  expect(await violations(page)).toEqual([]);
  const stats = await page.evaluate(() => window.__spike.shimStats());
  expect(stats.errors).toBe(0);
  expect(stats.rules).toBeGreaterThan(0);
  expect(reference[0]).toBe("container visibility=visible");
  expect(reference.length).toBeGreaterThan(20);
  // Same position, size and vertical-align for every box: the vertical metrics are reproduced ...
  const geometry = (xs: string[]) => xs.slice(1).map((x) => x.replace(/ (visible|hidden) /, " "));
  expect(geometry(fp)).toEqual(geometry(reference));
  // ... but MathLive later calls `style.removeProperty("visibility")` on the container (and sets
  // `style.display = ""` on its toggles). Removing an inline property falls back to the cascade,
  // where the shim's rule still says hidden: the formula stays invisible.
  expect(fp[0]).toBe("container visibility=hidden");
  results.stylesheetShim = { violations: 0, boxesCompared: fp.length, sameGeometry: true, container: fp[0], ...stats };
  await page.screenshot({ path: `${REPORTS}mathlive-stylesheet-shim-rejected.png` });
  await page.close();
});

test("rejected: re-applying styles in a microtask races MathLive and hides the formula", async ({ page }) => {
  await open(page, "csp=tauri&shim=microtask");
  const fp = await fingerprintOf(page);
  expect(await violations(page)).toEqual([]);
  // MathLive removes `visibility:hidden` from the container via CSSOM right after the
  // innerHTML; the deferred copy of the original attribute then hides it again.
  expect(fp[0]).toBe("container visibility=hidden");
  results.microtaskShim = { container: fp[0] };
  await page.screenshot({ path: `${REPORTS}mathlive-microtask-shim-rejected.png` });
});

test("works with Object.prototype frozen (tauri.conf.json freezePrototype: true)", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.addInitScript(() => Object.freeze(Object.prototype));
  const s = await open(page, "csp=attr");
  expect(await page.evaluate(() => Object.isFrozen(Object.prototype))).toBe(true);
  expect(await page.evaluate(() => window.__spike.fontsReady())).toBe(true);
  const box = await exercise(page);
  await page.locator("math-field").click();
  await page.keyboard.type("+y/2");
  const latex = await page.evaluate(() => (document.querySelector("math-field") as HTMLElement & { getValue(f: string): string }).getValue("latex-expanded"));
  expect(latex).toContain("\\frac");
  sameOriginOnly(s);
  expect(errors).toEqual([]);
  expect(await violations(page)).toEqual([]);
  results.frozenPrototype = { box, latex, pageErrors: errors.length };
});

test("control: a relative fontsDirectory triggers a HEAD fetch that the Tauri connect-src blocks", async ({ page }) => {
  const s = await open(page, "csp=attr&fonts=relative");
  await page.evaluate(() => window.__spike.fontsReady());
  const v = await violations(page);
  expect(v.some((x) => x.startsWith("connect-src"))).toBe(true);
  results.relativeFonts = {
    violations: v,
    fontRequests: s.requests.filter((r) => r.url.includes(".woff2")).map((r) => `${r.url.replace(ORIGIN, "")} ${r.status}`),
  };
});

// --- getValue → LaTeX → pdflatex -------------------------------------------------------------

type Format = "latex" | "latex-expanded" | "latex-without-placeholders" | "latex-unstyled";
const FORMATS: Format[] = ["latex", "latex-expanded", "latex-without-placeholders", "latex-unstyled"];

interface Case {
  name: string;
  /** Either typed on the keyboard or set with setValue. */
  type?: string;
  set?: string;
}

const CASES: Case[] = [
  { name: "typed fraction + power", type: "x^2+1/2" },
  { name: "typed incomplete fraction (placeholder)", type: "a/" },
  { name: "typed inline shortcuts (alpha, sqrt, pi)", type: "alpha+sqrt(2)+pi" },
  { name: "matrix", set: "\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}" },
  { name: "sum, integral, limits", set: "\\sum_{i=1}^{n} i^2=\\int_0^1 f(x)\\,dx+\\lim_{x\\to0}\\frac{\\sin x}{x}" },
  { name: "cases + text", set: "f(x)=\\begin{cases} 1 & \\text{if } x>0 \\\\ 0 & \\text{otherwise}\\end{cases}" },
  { name: "MathLive-specific macros", set: "\\exponentialE^{\\imaginaryI\\pi}+1=0,\\ \\differentialD x" },
  { name: "sets and operators", set: "\\forall x\\in\\mathbb{R},\\ \\operatorname{sgn}(x)\\le|x|" },
  { name: "colour", set: "\\textcolor{red}{x}+\\colorbox{yellow}{y}" },
];

const pdflatex = findPdflatex();

test("getValue output compiles with pdflatex (per format)", async ({ page }) => {
  test.skip(!pdflatex, "pdflatex not installed");
  test.setTimeout(300_000);
  await open(page, "csp=attr");
  const table: Record<string, Record<string, { latex: string; compiles: boolean; error?: string; warn?: string[] }>> = {};
  for (const c of CASES) {
    const values = await page.evaluate(
      async ({ c, formats }) => {
        const mf = document.querySelector("math-field") as HTMLElement & {
          setValue(v: string): void;
          getValue(f: string): string;
        };
        mf.setValue(c.set ?? "");
        mf.focus();
        return formats;
      },
      { c, formats: FORMATS },
    );
    if (c.type) {
      await page.locator("math-field").click();
      await page.keyboard.type(c.type, { delay: 20 });
    }
    const out = await page.evaluate(
      (formats) => {
        const mf = document.querySelector("math-field") as HTMLElement & { getValue(f: string): string };
        return Object.fromEntries(formats.map((f) => [f, mf.getValue(f)]));
      },
      values,
    );
    const row: (typeof table)[string] = {};
    table[c.name] = row;
    for (const f of FORMATS) {
      const latex = out[f] ?? "";
      const pkgs = requiredPackages(latex);
      const src = [
        "\\documentclass{article}",
        "\\usepackage{amsmath,amssymb}",
        "\\usepackage{xcolor}",
        "\\begin{document}",
        wrapEquation(latex, "display"),
        wrapEquation(latex, "inline"),
        "\\end{document}",
        "",
      ].join("\n");
      const r = compile(src, "eq");
      row[f] = { latex, compiles: r.ok, ...(r.ok ? {} : { error: firstError(r.log).split("\n")[0] }), ...(pkgs.length ? { warn: pkgs } : {}) };
    }
  }
  results.compile = table;
  // Done-when: the formula compiles. Every complete formula must compile in the format the product uses.
  const productFormat: Format = "latex-expanded";
  const PLACEHOLDER = "typed incomplete fraction (placeholder)";
  const failing = Object.entries(table).filter(([k, v]) => k !== PLACEHOLDER && !v[productFormat]?.compiles);
  expect(failing.map(([k, v]) => `${k}: ${v[productFormat]?.latex} → ${v[productFormat]?.error}`)).toEqual([]);
  // Findings: MathLive macros only compile when expanded; placeholders only vanish in a format that does not expand.
  expect(table["MathLive-specific macros"]?.latex?.compiles).toBe(false);
  expect(table["MathLive-specific macros"]?.["latex-without-placeholders"]?.compiles).toBe(false);
  expect(table[PLACEHOLDER]?.[productFormat]?.compiles).toBe(false);
  expect(hasPlaceholder(table[PLACEHOLDER]?.[productFormat]?.latex ?? "")).toBe(true);
  expect(table[PLACEHOLDER]?.["latex-without-placeholders"]?.compiles).toBe(true);
});
