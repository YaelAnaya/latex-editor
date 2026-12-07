// M5-01: PDF.js data bundled with the app instead of fetched by URL.
//
// PDF.js loads CMaps and standard fonts by URL (`cMapUrl`,
// `standardFontDataUrl`) and the JS fallbacks of its wasm decoders by dynamic
// import from `wasmUrl`. The window's CSP has `connect-src ipc:
// http://ipc.localhost` (no `'self'`), so a `fetch` of a bundled file is
// blocked; `script-src 'self'` allows modules. So:
// - `virtual:pdfjs-data` lists the CMaps and standard fonts of the pinned
//   pdfjs-dist, each a lazily imported module exporting its bytes in base64,
//   which the viewer's `BinaryDataFactory` decodes (`useWorkerFetch: false`);
// - the JS fallbacks of the wasm decoders (JPEG 2000, JBIG2) are emitted at
//   `pdfjs/wasm/` with their own names, as PDF.js imports them from `wasmUrl`.
// The wasm binaries and ICC profiles are not shipped: the CSP has no
// `'wasm-unsafe-eval'` (owner decision D9), PDF.js runs with `useWasm: false`
// and only uses ICC profiles through its qcms wasm module.

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import type { Plugin } from "vite";

const ID = "virtual:pdfjs-data";
const WASM_DIR = "pdfjs/wasm/";
const WASM_FALLBACKS = ["openjpeg_nowasm_fallback.js", "jbig2_nowasm_fallback.js"];
const KINDS = {
  cMapUrl: { dir: "cmaps", files: /\.bcmap$/ },
  standardFontDataUrl: { dir: "standard_fonts", files: /\.(pfb|ttf)$/ },
} as const;
type Kind = keyof typeof KINDS;

export function pdfjsAssets(): Plugin {
  const root = decodeURIComponent(new URL("./node_modules/pdfjs-dist/", import.meta.url).pathname);
  const list = (kind: Kind) => readdirSync(join(root, KINDS[kind].dir)).filter((f) => KINDS[kind].files.test(f));
  return {
    name: "pdfjs-local-assets",
    resolveId(id) {
      return id === ID || id.startsWith(`${ID}/`) ? `\0${id}` : null;
    },
    load(id) {
      if (id === `\0${ID}`) {
        const entries = (kind: Kind) =>
          list(kind)
            .map((f) => `${JSON.stringify(f)}: () => import(${JSON.stringify(`${ID}/${kind}/${f}`)})`)
            .join(",\n    ");
        return [
          "export const files = {",
          ...(Object.keys(KINDS) as Kind[]).map((k) => `  ${k}: {\n    ${entries(k)}\n  },`),
          "};",
          `export const wasmDir = ${JSON.stringify(WASM_DIR)};`,
        ].join("\n");
      }
      if (id.startsWith(`\0${ID}/`)) {
        const [kind, file] = id.slice(ID.length + 2).split("/") as [Kind, string];
        if (!(kind in KINDS) || !list(kind).includes(file)) throw new Error(`unknown PDF.js data ${id}`);
        const bytes = readFileSync(join(root, KINDS[kind].dir, file));
        return `export default ${JSON.stringify(bytes.toString("base64"))};`;
      }
      return null;
    },
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const name = req.url?.startsWith(`/${WASM_DIR}`) ? req.url.slice(WASM_DIR.length + 1) : null;
        if (!name || !WASM_FALLBACKS.includes(name)) return next();
        res.setHeader("Content-Type", "text/javascript");
        res.end(readFileSync(join(root, "wasm", name)));
      });
    },
    generateBundle() {
      for (const name of WASM_FALLBACKS) {
        this.emitFile({
          type: "asset",
          fileName: `${WASM_DIR}${name}`,
          source: readFileSync(join(root, "wasm", name)),
        });
      }
    },
  };
}
