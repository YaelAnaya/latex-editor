// The PDF.js data bundled by `app/vite.pdfjs.ts` (M5-01).
declare module "virtual:pdfjs-data" {
  /**
   * The CMaps (`cMapUrl`) and standard fonts (`standardFontDataUrl`) of the
   * pinned pdfjs-dist, by file name: each import resolves to its bytes in base64.
   */
  export const files: Record<
    "cMapUrl" | "standardFontDataUrl",
    Record<string, (() => Promise<{ default: string }>) | undefined>
  >;
  /** Where the JS fallbacks of PDF.js's wasm decoders are served, relative to the page (PDF.js's `wasmUrl`). */
  export const wasmDir: string;
}
