import { defineConfig, devices } from "@playwright/test";

// WebKit is the closest engine to the macOS WKWebView. This does not prove native Tauri behaviour.
export default defineConfig({
  testDir: "e2e",
  fullyParallel: false,
  workers: 1,
  reporter: "list",
  timeout: 60_000,
  use: { baseURL: "http://localhost:4180", trace: "retain-on-failure" },
  projects: [{ name: "webkit", use: { ...devices["Desktop Safari"], viewport: { width: 1100, height: 800 } } }],
  webServer: {
    command: "./node_modules/.bin/vite build && exec node scripts/serve.mjs",
    url: "http://localhost:4180/index.html",
    reuseExistingServer: false,
  },
});
