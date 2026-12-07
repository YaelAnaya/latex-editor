import { defineConfig, devices } from "@playwright/test";

// `E2E_PORT` moves the preview server off 4173 when another checkout uses it (vite.config.ts reads it too).
const port = Number(process.env.E2E_PORT ?? 4173);

// SPA smoke in WebKit (closest to the macOS WKWebView). It does not prove native Tauri behaviour (TRD §10).
export default defineConfig({
  testDir: "e2e",
  fullyParallel: true,
  reporter: process.env.CI ? "github" : "list",
  use: { baseURL: `http://localhost:${port}`, trace: "retain-on-failure" },
  projects: [{ name: "webkit", use: { ...devices["Desktop Safari"], viewport: { width: 1280, height: 820 } } }],
  webServer: {
    // Call vite directly: the pnpm wrapper does not forward the stop signal and Playwright waits forever.
    command: "./node_modules/.bin/vite build && exec ./node_modules/.bin/vite preview",
    env: { VITE_E2E: "1" },
    url: `http://localhost:${port}`,
    reuseExistingServer: !process.env.CI,
  },
});
