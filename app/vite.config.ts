import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import type { Plugin } from "vite";
import { defineConfig } from "vitest/config";
import { pdfjsAssets } from "./vite.pdfjs.ts";

const E2E_NONCE = "e2e-nonce";

/** E2E only: stands in for Tauri, which nonces the <style> carrier and the CSP at load time. */
function e2eNonce(): Plugin {
  return {
    name: "e2e-csp-nonce",
    apply: "build",
    transformIndexHtml: (html) =>
      process.env.VITE_E2E === "1"
        ? html.replace('<style id="csp-nonce-carrier">', `<style id="csp-nonce-carrier" nonce="${E2E_NONCE}">`)
        : html,
  };
}

// Tauri expects a fixed dev port and serves `dist/` in release builds.
export default defineConfig({
  plugins: [react(), tailwindcss(), e2eNonce(), pdfjsAssets()],
  resolve: { alias: { "@": decodeURIComponent(new URL("./src", import.meta.url).pathname) } },
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  // Playwright runs against `vite preview` with the same CSP as the Tauri window (tauri.conf.json):
  // `connect-src` has no 'self' there either, so a same-origin fetch fails in both.
  preview: {
    port: Number(process.env.E2E_PORT ?? 4173),
    strictPort: true,
    headers: {
      "Content-Security-Policy": `default-src 'self'; script-src 'self'; style-src 'self' 'nonce-${E2E_NONCE}'; img-src 'self' data:; connect-src ipc: http://ipc.localhost`,
    },
  },
  build: { target: "safari16", outDir: "dist" },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test-setup.ts"],
    include: ["src/**/*.test.{ts,tsx}"],
  },
});
