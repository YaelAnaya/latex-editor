// The SyncTeX ↔ page transform (M5-04) as pure functions, fed by the real
// PDF.js viewports of the recorded PDFs (tests/fixtures/synctex-geometry/
// recorded: `main`, `cropped` with CropBox [40 60 530 800], `rotated` with
// /Rotate 90 + CropBox [30 50 560 800]) and their recorded page boxes and
// `synctex view` output (M5-03).

import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { PageBoxes } from "@/shared/ipc";
import { recordedIndex, recordedOutput, syncTexViewBoxes } from "@/shared/ipc/mock-sync";
import {
  apply,
  boxCentre,
  cssToSyncTex,
  invert,
  type Matrix,
  outsideCrop,
  pdfToSyncTex,
  syncBoxToCss,
  syncTexToCss,
  syncTexToPdf,
  unitSupported,
} from "./geometry";

const RECORDED = "../tests/fixtures/synctex-geometry/recorded/";
const ZOOMS = [0.25, 0.5, 1, 2, 4];
const ROTATIONS = [0, 90, 180, 270];

type PdfJs = typeof import("pdfjs-dist/legacy/build/pdf.mjs");
interface Doc {
  numPages: number;
  getPage(n: number): Promise<PdfJsPage>;
  loadingTask: { destroy(): Promise<void> };
}
interface PdfJsPage {
  view: number[];
  rotate: number;
  userUnit: number;
  getViewport(p: { scale: number; rotation?: number }): {
    transform: number[];
    width: number;
    height: number;
    convertToViewportPoint(x: number, y: number): number[];
  };
  getTextContent(): Promise<{ items: { str?: string; transform?: number[]; width?: number }[] }>;
}

let pdfjs: PdfJs;
let readFileSync: (path: string) => Uint8Array;
const docs = new Map<string, Doc>();
async function open(name: string): Promise<Doc> {
  const have = docs.get(name);
  if (have) return have;
  const data = new Uint8Array(readFileSync(`${RECORDED}${name}`));
  const doc = (await pdfjs.getDocument({ data, useSystemFonts: false }).promise) as unknown as Doc;
  docs.set(name, doc);
  return doc;
}

beforeAll(async () => {
  pdfjs = await import("pdfjs-dist/legacy/build/pdf.mjs");
  // Vitest runs in Node: the recorded PDFs are read from the repository (the app's types have no Node).
  const fs = "node:fs";
  ({ readFileSync } = (await import(/* @vite-ignore */ fs)) as { readFileSync: (path: string) => Uint8Array });
});
afterAll(async () => {
  for (const d of docs.values()) await d.loadingTask.destroy();
});

/** PDF.js's viewport transform of a page as the viewer shows it: zoom, its /Rotate plus a viewer rotation. */
const viewportOf = (page: PdfJsPage, scale: number, rotation: number) =>
  page.getViewport({ scale, rotation: (page.rotate + rotation) % 360 });

const recordings = async () => (await recordedIndex()).recordings.filter((r) => r.mainDocument !== "alternatives.tex");

describe("the recorded page boxes are what PDF.js shows", () => {
  it("CropBox = page.view and /Rotate = page.rotate for main, cropped and rotated", async () => {
    const seen: string[] = [];
    for (const rec of await recordings()) {
      const doc = await open(rec.pdf);
      expect(doc.numPages).toBe(rec.pageBoxes.length);
      for (const [i, boxes] of rec.pageBoxes.entries()) {
        const page = await doc.getPage(i + 1);
        expect(page.view.map((v) => Math.round(v * 1000) / 1000)).toEqual(boxes.crop);
        expect(page.rotate).toBe(boxes.rotate);
        expect(page.userUnit).toBe(1);
      }
      seen.push(rec.mainDocument);
    }
    expect(seen).toEqual(["main.tex", "cropped.tex", "rotated.tex"]);
    const cropped = (await recordings()).find((r) => r.mainDocument === "cropped.tex")?.pageBoxes[0];
    // The 40 pt and 42 pt offsets from the MediaBox the spike found (M0-04 finding 2).
    expect(cropped?.crop[0]).toBe(40);
    expect((cropped?.media[3] ?? 0) - (cropped?.crop[3] ?? 0)).toBeCloseTo(41.89, 2);
  });
});

describe("round trips", () => {
  it("css → SyncTeX → css within 0.01 pt at zoom 25–400 % and rotation 0/90/180/270", async () => {
    let cases = 0;
    for (const rec of await recordings()) {
      const doc = await open(rec.pdf);
      for (const [i, boxes] of rec.pageBoxes.entries()) {
        const page = await doc.getPage(i + 1);
        for (const scale of ZOOMS) {
          for (const rotation of ROTATIONS) {
            const vp = viewportOf(page, scale, rotation);
            const m = vp.transform as unknown as Matrix;
            for (const fx of [0, 0.1, 0.5, 0.93, 1]) {
              for (const fy of [0, 0.27, 0.5, 1]) {
                const css = { x: fx * vp.width, y: fy * vp.height };
                const st = cssToSyncTex(m, boxes, css);
                const back = syncTexToCss(m, boxes, st);
                // Points: CSS pixels divided by the zoom.
                expect(Math.abs(back.x - css.x) / scale).toBeLessThan(0.01);
                expect(Math.abs(back.y - css.y) / scale).toBeLessThan(0.01);
                cases++;
              }
            }
          }
        }
      }
    }
    expect(cases).toBe(4 * 5 * 4 * 5 * 4); // 4 pages × 5 zooms × 4 rotations × 20 points
  });

  it("SyncTeX → css → SyncTeX within 0.01 pt (the recorded markers' line boxes)", async () => {
    for (const rec of await recordings()) {
      const doc = await open(rec.pdf);
      for (const q of rec.queries) {
        for (const box of syncTexViewBoxes(await recordedOutput(q.view))) {
          const boxes = rec.pageBoxes[box.page - 1] as PageBoxes;
          const page = await doc.getPage(box.page);
          for (const scale of ZOOMS)
            for (const rotation of ROTATIONS) {
              const m = viewportOf(page, scale, rotation).transform as unknown as Matrix;
              const c = boxCentre(box);
              const back = cssToSyncTex(m, boxes, syncTexToCss(m, boxes, c));
              expect(Math.abs(back.x - c.x)).toBeLessThan(0.01);
              expect(Math.abs(back.y - c.y)).toBeLessThan(0.01);
            }
        }
      }
    }
  });
});

describe("the recorded SyncTeX boxes land on the marker words PDF.js extracts", () => {
  it("each marker's baseline is its box's bottom (within 2.5 pt) and the word starts inside the box", async () => {
    for (const rec of await recordings()) {
      const doc = await open(rec.pdf);
      for (const q of rec.queries) {
        const box = syncTexViewBoxes(await recordedOutput(q.view))[0];
        if (!box) throw new Error(`no box for ${q.marker}`);
        const page = await doc.getPage(box.page);
        const item = (await page.getTextContent()).items.find((it) => it.str?.includes(q.marker));
        if (!item?.transform) throw new Error(`no text for ${q.marker}`);
        // The text item's origin is on the baseline, in PDF user space; SyncTeX's baseline is v = y + H.
        const at = pdfToSyncTex(rec.pageBoxes[box.page - 1] as PageBoxes, {
          x: item.transform[4] ?? 0,
          y: item.transform[5] ?? 0,
        });
        // Measured: 0 to 1.94 pt, the same on the cropped and the rotated page (a transform that took
        // the CropBox for the MediaBox would be 40+ pt off; the TRD tolerance is 10 pt).
        expect(Math.abs(at.y - (box.y + box.height)), `${rec.mainDocument} ${q.marker}`).toBeLessThan(2.5);
        expect(at.x, `${rec.mainDocument} ${q.marker}`).toBeGreaterThanOrEqual(box.x - 1);
        expect(at.x, `${rec.mainDocument} ${q.marker}`).toBeLessThanOrEqual(box.x + box.width);
      }
    }
  });
});

/** A one-page PDF with the given boxes and the word "MARK" drawn at (100, 700) in user space. */
function shiftedPdf(media: number[], crop: number[]): Uint8Array {
  const content = "BT /F1 12 Tf 100 700 Td (MARK) Tj ET";
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    `<< /Type /Page /Parent 2 0 R /MediaBox [${media.join(" ")}] /CropBox [${crop.join(" ")}] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>`,
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    `<< /Length ${content.length} >>\nstream\n${content}\nendstream`,
  ];
  let out = "%PDF-1.4\n";
  const offsets: number[] = [];
  objects.forEach((o, i) => {
    offsets.push(out.length);
    out += `${i + 1} 0 obj\n${o}\nendobj\n`;
  });
  const xref = out.length;
  out += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const o of offsets) out += `${String(o).padStart(10, "0")} 00000 n \n`;
  out += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return new TextEncoder().encode(out);
}

describe("a MediaBox that does not start at the origin, through PDF.js", () => {
  it("SyncTeX → css lands where PDF.js puts the text, at every zoom and rotation", async () => {
    const boxes: PageBoxes = { media: [10, 100, 622, 892], crop: [50, 150, 560, 850], rotate: 0 };
    const doc = (await pdfjs.getDocument({ data: shiftedPdf([...boxes.media], [...boxes.crop]), useSystemFonts: false })
      .promise) as unknown as Doc;
    try {
      const page = await doc.getPage(1);
      expect(page.view).toEqual([...boxes.crop]);
      const item = (await page.getTextContent()).items.find((i) => i.str === "MARK");
      expect(item?.transform?.slice(4)).toEqual([100, 700]);
      // SyncTeX: from the MediaBox's top-left (10, 892), y down.
      const st = pdfToSyncTex(boxes, { x: 100, y: 700 });
      expect(st).toEqual({ x: 90, y: 192 });
      for (const scale of ZOOMS)
        for (const rotation of ROTATIONS) {
          const vp = page.getViewport({ scale, rotation });
          const css = syncTexToCss(vp.transform as unknown as Matrix, boxes, st);
          const [ex = 0, ey = 0] = vp.convertToViewportPoint(100, 700);
          expect(Math.abs(css.x - ex)).toBeLessThan(1e-6);
          expect(Math.abs(css.y - ey)).toBeLessThan(1e-6);
          const back = cssToSyncTex(vp.transform as unknown as Matrix, boxes, css);
          expect(Math.abs(back.x - 90) + Math.abs(back.y - 192)).toBeLessThan(0.01);
        }
    } finally {
      await doc.loadingTask.destroy();
    }
  });
});

describe("pure transform rules", () => {
  const letter: PageBoxes = { media: [0, 0, 612, 792], crop: [0, 0, 612, 792], rotate: 0 };

  it("uses the MediaBox's own top edge, never `y = height − y` of the shown page", () => {
    // A MediaBox that doesn't start at the origin, and a CropBox inside it.
    const shifted: PageBoxes = { media: [10, 100, 622, 892], crop: [50, 150, 560, 850], rotate: 0 };
    expect(syncTexToPdf(shifted, { x: 0, y: 0 })).toEqual({ x: 10, y: 892 });
    expect(syncTexToPdf(shifted, { x: 72, y: 72 })).toEqual({ x: 82, y: 820 });
    expect(pdfToSyncTex(shifted, { x: 82, y: 820 })).toEqual({ x: 72, y: 72 });
  });

  it("a box is its four corners' axis-aligned rectangle (a sideways page swaps width and height)", () => {
    const box = { x: 72, y: 100, width: 450, height: 8 };
    // Upright at 100 %: y down from the top, as PDF.js's viewport [1, 0, 0, -1, 0, 792].
    const upright: Matrix = [1, 0, 0, -1, 0, 792];
    const r0 = syncBoxToCss(upright, letter, box);
    expect(r0).toEqual({ left: 72, top: 100, width: 450, height: 8 });
    // Rotated 90° at 200 % ([0, 2, 2, 0, 0, 0] for a page at the origin, PDF.js's convention).
    const sideways: Matrix = [0, 2, 2, 0, 0, 0];
    const r90 = syncBoxToCss(sideways, letter, box);
    expect(r90.width).toBeCloseTo(16, 9);
    expect(r90.height).toBeCloseTo(900, 9);
    expect(r90.left).toBeCloseTo(2 * (792 - 108), 9);
    expect(r90.top).toBeCloseTo(144, 9);
  });

  it("invert undoes apply and refuses a singular transform", () => {
    const m: Matrix = [0, -1.5, -1.5, 0, 1263, 893];
    const p = { x: 123.4, y: 567.8 };
    const back = apply(invert(m), apply(m, p));
    expect(back.x).toBeCloseTo(p.x, 9);
    expect(back.y).toBeCloseTo(p.y, 9);
    expect(() => invert([0, 0, 0, 0, 1, 1])).toThrow();
  });

  it("outside the CropBox: by the box's centre, in PDF user space", async () => {
    const cropped = (await recordings()).find((r) => r.mainDocument === "cropped.tex");
    const crop = cropped?.pageBoxes[0] as PageBoxes;
    const a = syncTexViewBoxes(await recordedOutput("cropped-view-MARKCROPA.txt"))[0];
    if (!a) throw new Error("no MARKCROPA box");
    expect(outsideCrop(crop, a)).toBe(false);
    // M0-04's first crop: [40 80 520 760] puts the first line above the visible area (finding 5).
    const tight: PageBoxes = { ...crop, crop: [40, 80, 520, 760] };
    expect(outsideCrop(tight, a)).toBe(true);
    // Left of the crop, right of it, below it.
    expect(outsideCrop(crop, { x: 0, y: 400, width: 30, height: 8 })).toBe(true);
    expect(outsideCrop(crop, { x: 540, y: 400, width: 40, height: 8 })).toBe(true);
    expect(outsideCrop(crop, { x: 100, y: 800, width: 100, height: 8 })).toBe(true);
    // A centre exactly on the edge is inside.
    expect(outsideCrop(crop, { x: 30, y: 400, width: 20, height: 8 })).toBe(false);
  });

  it("the /UserUnit guard: only 1 (or absent) allows sync", () => {
    expect(unitSupported(undefined)).toBe(true);
    expect(unitSupported(1)).toBe(true);
    expect(unitSupported(2)).toBe(false);
    expect(unitSupported(0.5)).toBe(false);
  });

  it("the device pixel ratio is not a parameter: results don't change with it", async () => {
    const rec = (await recordings()).find((r) => r.mainDocument === "rotated.tex");
    if (!rec) throw new Error("no rotated recording");
    const page = await (await open(rec.pdf)).getPage(1);
    const m = viewportOf(page, 2, 90).transform as unknown as Matrix;
    const boxes = rec.pageBoxes[0] as PageBoxes;
    const box = { x: 72, y: 100, width: 450, height: 8 };
    const before = [syncBoxToCss(m, boxes, box), cssToSyncTex(m, boxes, { x: 300, y: 400 })];
    const saved = window.devicePixelRatio;
    Object.defineProperty(window, "devicePixelRatio", { value: 2, configurable: true });
    try {
      expect([syncBoxToCss(m, boxes, box), cssToSyncTex(m, boxes, { x: 300, y: 400 })]).toEqual(before);
    } finally {
      Object.defineProperty(window, "devicePixelRatio", { value: saved, configurable: true });
    }
    // The signatures: a viewport transform, the page boxes and a point or box; nothing else.
    expect([syncTexToCss.length, cssToSyncTex.length, syncBoxToCss.length]).toEqual([3, 3, 3]);
  });
});
