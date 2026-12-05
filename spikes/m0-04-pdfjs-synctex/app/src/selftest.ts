// In-WebView self-test: geometry matrix, freshness blocking and the byte
// transport benchmark. Results are printed by the backend as SELFTEST_REPORT.
import { RenderingCancelledException, type PDFDocumentProxy } from "pdfjs-dist";
import { CSS_PER_PT, cssToSynctex, synctexBoxToCss, viewportFor, type PageBoxes } from "./geometry";
import { openPdf, renderPage, spanRect, type Rendered, type Transport } from "./pdf";
import { forward, inverse, log, transportCounters, writeProjectFile, type Prepared } from "./tauri";

export interface TestResult { id: string; pass: boolean; detail: string }

const ZOOMS = [0.5, 1, 2];
const ROTATIONS = [0, 90, 180, 270];
const DPRS = [1, 2];
const TOLERANCE_PT = 10;

const median = (xs: number[]) => [...xs].sort((a, b) => a - b)[Math.floor(xs.length / 2)]!;

function inkPixels(r: Rendered, rect: { left: number; top: number; width: number; height: number }): number {
  const ctx = r.canvas.getContext("2d")!;
  const x = Math.max(0, Math.floor(rect.left * r.dpr)), y = Math.max(0, Math.floor(rect.top * r.dpr));
  const w = Math.min(r.canvas.width - x, Math.ceil(rect.width * r.dpr)), h = Math.min(r.canvas.height - y, Math.ceil(rect.height * r.dpr));
  if (w <= 0 || h <= 0) return 0;
  const d = ctx.getImageData(x, y, w, h).data;
  let n = 0;
  for (let i = 0; i < d.length; i += 4) if (d[i]! + d[i + 1]! + d[i + 2]! < 300 && d[i + 3]! > 0) n++;
  return n;
}

interface CaseResult { key: string; errPt: number; ink: number; inverseOk: boolean; detail: string }

async function geometryCase(doc: PDFDocumentProxy, boxes: PageBoxes[], host: HTMLElement, p: Prepared, artifact: string,
  marker: { file: string; marker: string; line: number }, zoom: number, rot: number, dpr: number, cache: Map<string, Rendered>): Promise<CaseResult> {
  const fwd = await forward(artifact, marker.file, marker.line, 0, p.sources[marker.file]!);
  const hit = fwd.hits[0];
  const key = `${artifact}/${marker.marker} z${zoom} r${rot} dpr${dpr}`;
  if (fwd.freshness !== "fresh" || !hit) return { key, errPt: Infinity, ink: 0, inverseOk: false, detail: `forward ${fwd.freshness} hits=${fwd.hits.length}` };
  const ck = `${artifact}/${hit.page}/${zoom}/${rot}/${dpr}`;
  let r = cache.get(ck);
  if (!r) {
    for (const old of cache.values()) old.el.remove();
    cache.clear();
    r = await renderPage(await doc.getPage(hit.page), host, zoom, rot, dpr);
    cache.set(ck, r);
  }
  const b = boxes[hit.page - 1]!;
  const span = spanRect(r, marker.marker);
  if (!span) return { key, errPt: Infinity, ink: 0, inverseOk: false, detail: "marker span not found" };
  const box = synctexBoxToCss(b, r.vp, hit.h, hit.v, hit.w, hit.height);
  const pt = zoom * CSS_PER_PT;
  const horizontal = (b.rotate + rot) % 180 === 0;
  // Across the line: distance between centres. Along the line: how far the marker sticks out of the box.
  const [sc, bc] = horizontal ? [span.top + span.height / 2, box.top + box.height / 2] : [span.left + span.width / 2, box.left + box.width / 2];
  const across = Math.abs(sc - bc) / pt;
  const [s0, s1, b0, b1] = horizontal ? [span.left, span.right, box.left, box.left + box.width] : [span.top, span.bottom, box.top, box.top + box.height];
  const along = Math.max(0, b0 - s0, s1 - b1) / pt;
  const errPt = Math.max(across, along);
  const ink = inkPixels(r, box);
  // Inverse: click the centre of the marker word.
  const [sx, sy] = cssToSynctex(b, r.vp, span.left + span.width / 2, span.top + span.height / 2);
  const inv = await inverse(artifact, hit.page, sx, sy, p.sources);
  const inverseOk = inv.freshness === "fresh" && inv.file === marker.file && inv.line !== null && Math.abs(inv.line - marker.line) <= 1;
  return { key, errPt, ink, inverseOk, detail: `across=${across.toFixed(2)}pt along=${along.toFixed(2)}pt ink=${ink} inverse=${inv.file}:${inv.line}` };
}

async function geometry(p: Prepared, host: HTMLElement): Promise<TestResult[]> {
  const out: TestResult[] = [];
  for (const art of p.artifacts.filter((a) => a.main)) {
    const doc = await openPdf(art.id, art.size, "ipc-whole");
    // PDF.js's view must be the CropBox the backend read.
    const views: string[] = [];
    let viewsOk = true;
    for (let i = 1; i <= doc.numPages; i++) {
      const page = await doc.getPage(i);
      const crop = art.boxes[i - 1]!.crop;
      const ok = page.view.every((v, k) => Math.abs(v - crop[k]!) < 0.01) && page.rotate === art.boxes[i - 1]!.rotate;
      viewsOk &&= ok;
      views.push(`p${i} view=[${page.view.map((v) => v.toFixed(1))}] rotate=${page.rotate}`);
    }
    out.push({ id: `boxes-${art.id}`, pass: viewsOk, detail: views.join("; ") });

    const cases: CaseResult[] = [];
    const cache = new Map<string, Rendered>();
    for (const zoom of ZOOMS) for (const rot of ROTATIONS) for (const dpr of DPRS)
      for (const m of p.markers.filter((m) => m.artifact === art.id)) cases.push(await geometryCase(doc, art.boxes, host, p, art.id, m, zoom, rot, dpr, cache));
    for (const r of cache.values()) r.el.remove();
    await doc.loadingTask.destroy();
    const worst = cases.reduce((a, b) => (b.errPt > a.errPt ? b : a));
    const failedFwd = cases.filter((c) => !(c.errPt <= TOLERANCE_PT) || c.ink === 0);
    const failedInv = cases.filter((c) => !c.inverseOk);
    for (const c of [...failedFwd, ...failedInv].slice(0, 6)) log(`geometry-fail ${c.key}: ${c.detail}`);
    const byCombo = new Map<string, number>();
    for (const c of new Set([...failedFwd, ...failedInv])) { const k = c.key.split(" ").slice(1).join(" "); byCombo.set(k, (byCombo.get(k) ?? 0) + 1); }
    if (byCombo.size) log(`geometry-fail-combos ${art.id}: ${[...byCombo].map(([k, n]) => `${k}×${n}`).join(", ")}`);
    out.push({ id: `forward-${art.id}`, pass: failedFwd.length === 0,
      detail: `${cases.length - failedFwd.length}/${cases.length} within ${TOLERANCE_PT} pt with ink under the box; max error ${worst.errPt.toFixed(2)} pt (${worst.key})` });
    out.push({ id: `inverse-${art.id}`, pass: failedInv.length === 0, detail: `${cases.length - failedInv.length}/${cases.length} jump to the marker line (±1)` });
  }
  return out;
}

async function freshnessTests(p: Prepared): Promise<TestResult[]> {
  const out: TestResult[] = [];
  const gamma = p.markers.find((m) => m.marker === "MARKGAMMA")!;
  const src = p.sources[gamma.file]!;
  const edited = src.replace("lives in", "now lives in");

  let f = await forward("main", gamma.file, gamma.line, 0, edited);
  out.push({ id: "forward-blocked-buffer-modified", pass: f.freshness === "bufferModified" && f.hits.length === 0, detail: `freshness=${f.freshness} hits=${f.hits.length}` });

  // A point on MARKGAMMA's line (from a fresh forward search).
  const ok = await forward("main", gamma.file, gamma.line, 0, src);
  const h = ok.hits[0]!;
  let i = await inverse("main", h.page, h.x, h.y, { ...p.sources, [gamma.file]: edited });
  out.push({ id: "inverse-blocked-buffer-modified", pass: i.freshness === "bufferModified" && i.file === null, detail: `freshness=${i.freshness} file=${i.file}` });

  await writeProjectFile(gamma.file, edited);
  try {
    f = await forward("main", gamma.file, gamma.line, 0, edited);
    i = await inverse("main", h.page, h.x, h.y, { ...p.sources, [gamma.file]: edited });
    out.push({ id: "blocked-when-stale-on-disk", pass: f.freshness === "diskChanged" && f.hits.length === 0 && i.freshness === "diskChanged" && i.file === null,
      detail: `forward=${f.freshness} inverse=${i.freshness} (buffer equals disk, disk differs from manifest)` });
  } finally {
    await writeProjectFile(gamma.file, src);
  }
  f = await forward("main", gamma.file, gamma.line, 0, src);
  i = await inverse("main", h.page, h.x, h.y, p.sources);
  out.push({ id: "allowed-again-after-revert", pass: f.freshness === "fresh" && f.hits.length > 0 && i.file === gamma.file, detail: `forward=${f.freshness} inverse=${i.file}:${i.line}` });

  return out;
}

async function benchmark(p: Prepared, host: HTMLElement): Promise<TestResult[]> {
  const out: TestResult[] = [];
  const transports: Transport[] = ["ipc-whole", "protocol-range", "ipc-range"];
  const rows: string[] = [];
  for (const art of p.artifacts.filter((a) => a.id === "main" || a.id.startsWith("bench-"))) {
    for (const t of transports) {
      const firstPage: number[] = [];
      const lastPage: number[] = [];
      let bytes = 0, requests = 0, error = "";
      for (let rep = 0; rep < 3; rep++) {
        try {
          await transportCounters(true);
          const t0 = performance.now();
          const doc = await openPdf(art.id, art.size, t);
          const r1 = await renderPage(await doc.getPage(1), host, 1, 0, 2, false);
          firstPage.push(performance.now() - t0);
          const [n, b] = await transportCounters(false);
          const t1 = performance.now();
          const rN = await renderPage(await doc.getPage(doc.numPages), host, 1, 0, 2, false);
          lastPage.push(performance.now() - t1);
          r1.el.remove();
          rN.el.remove();
          await doc.loadingTask.destroy();
          [requests, bytes] = t === "ipc-whole" ? [1, art.size] : [n, b];
        } catch (e) {
          error = String(e);
          break;
        }
      }
      const mb = (x: number) => (x / 1048576).toFixed(1);
      const row = error
        ? `${art.id} ${t}: ERROR ${error}`
        : `${art.id} (${mb(art.size)} MB) ${t}: open+page1 p50=${median(firstPage).toFixed(0)} ms, last page +${median(lastPage).toFixed(0)} ms, before page 1: ${requests} req / ${mb(bytes)} MB`;
      rows.push(row);
      log(`bench ${row}`);
      out.push({ id: `bench-${art.id}-${t}`, pass: !error, detail: row });
    }
  }
  return out;
}

/** Viewer behaviour on a large PDF: render only a ±2 page window, fetch only its bytes, cancel stale renders. */
async function lazyRendering(p: Prepared, host: HTMLElement): Promise<TestResult[]> {
  const art = p.artifacts.find((a) => a.id === "bench-90mb")!;
  await transportCounters(true);
  const doc = await openPdf(art.id, art.size, "ipc-range");
  const windowAround = async (center: number) => {
    const els = [];
    for (let n = Math.max(1, center - 2); n <= Math.min(doc.numPages, center + 2); n++) els.push(await renderPage(await doc.getPage(n), host, 1, 0, 1, false));
    els.forEach((r) => r.el.remove());
    return els.length;
  };
  const a = await windowAround(1);
  const [, bytes1] = await transportCounters(false);
  const b = await windowAround(20);
  const [, bytes2] = await transportCounters(false);
  const mb = (x: number) => (x / 1048576).toFixed(1);
  const out: TestResult[] = [{ id: "lazy-window-fetches-only-visible-pages", pass: bytes1 < art.size * 0.25 && bytes2 < art.size * 0.5,
    detail: `${doc.numPages} pages, ${mb(art.size)} MB: window around p1 (${a} pages) read ${mb(bytes1)} MB; after jumping to p20 (${b} pages) ${mb(bytes2)} MB total` }];
  // Cancelling a render that is in flight (zoom or scroll changed) rejects with RenderingCancelledException.
  const page = await doc.getPage(25);
  const vp = viewportFor(page, 2, 0);
  const canvas = document.createElement("canvas");
  canvas.width = vp.width; canvas.height = vp.height;
  const task = page.render({ canvas, viewport: vp });
  task.cancel();
  let outcome = "completed";
  try { await task.promise; } catch (e) { outcome = e instanceof RenderingCancelledException ? "RenderingCancelledException" : String(e); }
  out.push({ id: "render-cancel", pass: outcome === "RenderingCancelledException", detail: outcome });
  await doc.loadingTask.destroy();
  return out;
}

export async function runSelftest(p: Prepared): Promise<TestResult[]> {
  const host = document.createElement("div");
  host.className = "test-host";
  document.body.append(host);
  const results: TestResult[] = [];
  const t0 = performance.now();
  try {
    results.push({ id: "worker-local", pass: !/^https?:\/\/(?!localhost|tauri\.localhost)/.test(new URL((await import("pdfjs-dist")).GlobalWorkerOptions.workerSrc, location.href).href),
      detail: (await import("pdfjs-dist")).GlobalWorkerOptions.workerSrc });
    results.push(...(await geometry(p, host)));
    results.push(...(await freshnessTests(p)));
    results.push(...(await lazyRendering(p, host)));
    results.push(...(await benchmark(p, host)));
  } catch (e) {
    results.push({ id: "selftest-crashed", pass: false, detail: String(e instanceof Error ? e.stack ?? e.message : e) });
  } finally {
    host.remove();
  }
  log(`selftest finished in ${(performance.now() - t0).toFixed(0)} ms`);
  return results;
}
