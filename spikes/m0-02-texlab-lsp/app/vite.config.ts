import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("../../..", import.meta.url));

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    // Fixtures live in <repo>/tests/fixtures and are imported with ?raw.
    fs: { allow: [repoRoot] },
  },
  build: { target: "safari16", outDir: "dist" },
});
