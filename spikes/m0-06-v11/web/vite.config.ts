import { cpSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";
import { defineConfig } from "vitest/config";

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));

/**
 * Copies MathLive's fonts into the build so they are served from the app origin
 * (`/mathlive/fonts/*.woff2`). Nothing is fetched from a CDN. Sounds are not copied:
 * the spike disables them (`MathfieldElement.soundsDirectory = null`).
 */
function bundleMathliveFonts(): Plugin {
  return {
    name: "bundle-mathlive-fonts",
    apply: "build",
    writeBundle(options) {
      const out = options.dir ?? here("./dist");
      cpSync(here("./node_modules/mathlive/fonts"), `${out}/mathlive/fonts`, { recursive: true });
    },
  };
}

export default defineConfig({
  plugins: [bundleMathliveFonts()],
  clearScreen: false,
  build: { target: "safari16", outDir: "dist", assetsInlineLimit: 0 },
  test: {
    environment: "node",
    include: ["tests/**/*.test.ts"],
    testTimeout: 60_000,
  },
});
