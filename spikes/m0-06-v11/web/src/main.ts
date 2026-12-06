import { MathfieldElement } from "mathlive";

/**
 * Spike page. Query flags:
 *   ?shim=1          rejected variant: a createHTML shim that turns MathLive's `style="…"` attributes
 *                    into rules of a constructable stylesheet. No CSP violation and the same geometry,
 *                    but MathLive's later `style.removeProperty()` calls fall back to those rules.
 *   ?shim=microtask  rejected variant: re-apply the styles through CSSOM in a microtask after
 *                    the innerHTML. Kept to show why it fails (it races MathLive's own CSSOM writes).
 *   ?fonts=relative  control case: use a relative fonts directory to show the HEAD fetch.
 */
const params = new URLSearchParams(location.search);
const shim = params.get("shim");

// Absolute URL on purpose: a relative `fontsDirectory` makes MathLive issue
// `fetch(<script url>, {method: "HEAD"})` to resolve it, which needs `connect-src 'self'`
// (the Tauri CSP only allows `ipc:`). An absolute URL skips that fetch.
MathfieldElement.fontsDirectory =
  params.get("fonts") === "relative" ? "../mathlive/fonts" : new URL("/mathlive/fonts/", location.href).href;
// No sounds: avoids fetches + AudioContext; nothing to bundle.
MathfieldElement.soundsDirectory = null;

const STYLE_ATTR = /(\s)style=("[^"]*"|'[^']*'|[^\s>]+)/g;

function unquote(v: string): string {
  const s = (v.startsWith('"') && v.endsWith('"')) || (v.startsWith("'") && v.endsWith("'")) ? v.slice(1, -1) : v;
  return s.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");
}

// --- Stylesheet shim (rejected) ---------------------------------------------------------------
// Constructable stylesheets are not subject to CSP `style-src` (MathLive itself relies on
// that for its own CSS). Each distinct inline style becomes one rule keyed by a data attribute;
// the selector is repeated to outrank MathLive's class rules, while later CSSOM writes by
// MathLive (inline) still win, as they would over the original attribute.
const shimSheet = new CSSStyleSheet();
const ruleIds = new Map<string, string>();
let shimRuleErrors = 0;

function ruleFor(css: string): string | undefined {
  let id = ruleIds.get(css);
  if (id) return id;
  id = (ruleIds.size + 1).toString(36);
  const sel = `[data-mls="${id}"]`;
  try {
    shimSheet.insertRule(`${sel}${sel}${sel}${sel}{${css}}`, shimSheet.cssRules.length);
  } catch {
    shimRuleErrors++;
    return undefined;
  }
  ruleIds.set(css, id);
  return id;
}

// --- Microtask shim (rejected) ----------------------------------------------------------------
let scanQueued = false;
function applyDeferredStyles(root: ParentNode) {
  for (const el of root.querySelectorAll<HTMLElement | SVGElement>("[data-ml-style]")) {
    el.style.cssText = unquote(el.getAttribute("data-ml-style") ?? "");
    el.removeAttribute("data-ml-style");
  }
}
function scanAll() {
  scanQueued = false;
  applyDeferredStyles(document);
  for (const m of document.querySelectorAll("math-field")) if (m.shadowRoot) applyDeferredStyles(m.shadowRoot);
}

if (shim === "1") {
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, shimSheet];
  MathfieldElement.createHTML = (html: string) =>
    html.replace(STYLE_ATTR, (_m, sp: string, v: string) => {
      const id = ruleFor(unquote(v));
      return id ? `${sp}data-mls="${id}"` : sp;
    });
} else if (shim === "microtask") {
  MathfieldElement.createHTML = (html: string) => {
    if (!scanQueued) {
      scanQueued = true;
      queueMicrotask(scanAll);
    }
    return html.replace(STYLE_ATTR, (_m, sp: string, v: string) => `${sp}data-ml-style="${unquote(v).replace(/"/g, "&quot;")}"`);
  };
}

const mf = new MathfieldElement();
mf.id = "mf";
mf.setAttribute("aria-label", "Equation");
// The shadow root exists after construction; adopt the shim sheet before the first render.
if (shim === "1" && mf.shadowRoot) mf.shadowRoot.adoptedStyleSheets = [...mf.shadowRoot.adoptedStyleSheets, shimSheet];
document.getElementById("host")?.append(mf);
const modeEl = document.getElementById("mode");
if (modeEl) modeEl.textContent = `mode: ${shim === "1" ? "stylesheet shim" : shim === "microtask" ? "microtask shim (rejected)" : "plain"}`;

mf.addEventListener("input", () => {
  const out = document.getElementById("latex");
  if (out) out.textContent = mf.getValue("latex");
});

async function fontsReady(): Promise<boolean> {
  await document.fonts.ready;
  // Force use, then wait for the FontFace objects MathLive added.
  for (let i = 0; i < 50; i++) {
    if (document.fonts.check("16px KaTeX_Main") && document.fonts.check("italic 16px KaTeX_Math")) {
      const loaded = [...document.fonts].filter((f) => f.family.startsWith("KaTeX") && f.status === "loaded");
      if (loaded.length > 0) return true;
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  return false;
}

declare global {
  interface Window {
    __spike: {
      fontsReady: () => Promise<boolean>;
      loadedFonts: () => string[];
      deferredStyleAttrs: () => number;
      shimStats: () => { rules: number; errors: number; leftoverStyleAttrs: number };
      fingerprint: () => string[];
    };
  }
}

window.__spike = {
  fontsReady,
  loadedFonts: () =>
    [...document.fonts].filter((f) => f.status === "loaded").map((f) => `${f.family}/${f.style}/${f.weight}`),
  deferredStyleAttrs: () => mf.shadowRoot?.querySelectorAll("[data-ml-style]").length ?? -1,
  shimStats: () => ({
    rules: shimSheet.cssRules.length,
    errors: shimRuleErrors,
    leftoverStyleAttrs: mf.shadowRoot?.querySelectorAll("[style]").length ?? -1,
  }),
  // Layout + visibility of every rendered box, relative to the formula: equal fingerprints
  // mean the shim reproduces what the inline styles did.
  fingerprint: () => {
    const root = mf.shadowRoot?.querySelector<HTMLElement>(".ML__latex");
    const container = mf.shadowRoot?.querySelector<HTMLElement>("[part=container]");
    if (!root || !container) return [];
    const base = root.getBoundingClientRect();
    const out = [`container visibility=${getComputedStyle(container).visibility}`];
    for (const el of root.querySelectorAll<HTMLElement>("*")) {
      const r = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      out.push(
        `${el.tagName}.${el.getAttribute("class") ?? ""} ${Math.round(r.left - base.left)},${Math.round(r.top - base.top)} ${Math.round(r.width)}x${Math.round(r.height)} ${cs.visibility} ${cs.verticalAlign}`,
      );
    }
    return out;
  },
};
