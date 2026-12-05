import { useEffect, useRef, useState } from "react";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { cssToSynctex, synctexBoxToCss } from "./geometry";
import { openPdf, renderPage, type Rendered } from "./pdf";
import { runSelftest, type TestResult } from "./selftest";
import { autorunRequested, forward, inverse, log, prepare, reportSelftest, type Prepared } from "./tauri";

const errMsg = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function App() {
  const [prep, setPrep] = useState<Prepared | null>(null);
  const [status, setStatus] = useState("Building the synctex-geometry fixture…");
  const [artifact, setArtifact] = useState("main");
  const [zoom, setZoom] = useState(1);
  const [rotation, setRotation] = useState(0);
  const [results, setResults] = useState<TestResult[]>([]);
  const [running, setRunning] = useState(false);
  const viewer = useRef<HTMLDivElement>(null);
  const pages = useRef<Rendered[]>([]);
  const doc = useRef<PDFDocumentProxy | null>(null);

  useEffect(() => {
    prepare().then(async (p) => {
      setPrep(p);
      setStatus(`Ready: ${p.artifacts.length} artifacts, ${p.markers.length} markers. Alt+Click the PDF for inverse search.`);
      if (await autorunRequested()) void selftest(p);
    }, (e) => setStatus(`prepare failed: ${errMsg(e)}`));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Render the selected artifact.
  useEffect(() => {
    const host = viewer.current;
    const info = prep?.artifacts.find((a) => a.id === artifact);
    if (!host || !info) return;
    let cancelled = false;
    (async () => {
      host.replaceChildren();
      pages.current = [];
      await doc.current?.loadingTask.destroy();
      doc.current = await openPdf(info.id, info.size, "ipc-whole");
      for (let i = 1; i <= doc.current.numPages && !cancelled; i++) {
        pages.current.push(await renderPage(await doc.current.getPage(i), host, zoom, rotation, devicePixelRatio));
      }
    })().catch((e) => setStatus(`render failed: ${errMsg(e)}`));
    return () => { cancelled = true; };
  }, [prep, artifact, zoom, rotation]);

  function highlight(r: Rendered, rect: { left: number; top: number; width: number; height: number }) {
    for (const p of pages.current) p.el.querySelectorAll(".sync-hl").forEach((n) => n.remove());
    const d = document.createElement("div");
    d.className = "sync-hl";
    Object.assign(d.style, { left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, height: `${rect.height}px` });
    r.el.append(d);
    d.scrollIntoView({ block: "center" });
  }

  async function forwardTo(file: string, line: number) {
    if (!prep) return;
    const info = prep.artifacts.find((a) => a.id === artifact)!;
    const res = await forward(artifact, file, line, 0, prep.sources[file] ?? null);
    const hit = res.hits[0];
    if (res.freshness !== "fresh" || !hit) return setStatus(`Forward search blocked: ${res.freshness}`);
    const r = pages.current[hit.page - 1];
    if (!r) return;
    highlight(r, synctexBoxToCss(info.boxes[hit.page - 1]!, r.vp, hit.h, hit.v, hit.w, hit.height));
    setStatus(`${file}:${line} → page ${hit.page} (${res.hits.length} result(s))`);
  }

  async function onClick(e: React.MouseEvent) {
    if (!e.altKey || !prep) return;
    const r = pages.current.find((p) => p.el.contains(e.target as Node));
    if (!r) return;
    const box = r.el.getBoundingClientRect();
    const info = prep.artifacts.find((a) => a.id === artifact)!;
    const page = Number(r.el.dataset.page);
    const [x, y] = cssToSynctex(info.boxes[page - 1]!, r.vp, e.clientX - box.left, e.clientY - box.top);
    const res = await inverse(artifact, page, x, y, prep.sources);
    setStatus(res.file ? `Inverse search → ${res.file}:${res.line}` : `Inverse search: no project location (${res.freshness ?? "no match"})`);
  }

  async function selftest(p = prep) {
    if (!p) return;
    setRunning(true);
    setStatus("Running self-test…");
    const r = await runSelftest(p);
    setResults(r);
    setRunning(false);
    const passed = r.filter((x) => x.pass).length;
    setStatus(`Self-test: ${passed}/${r.length} passed`);
    const report = JSON.stringify({ userAgent: navigator.userAgent, devicePixelRatio, passed, total: r.length, results: r });
    log(`selftest ${passed}/${r.length}`);
    await reportSelftest(report);
  }

  const markers = prep?.markers.filter((m) => m.artifact === artifact) ?? [];
  return (
    <div className="app">
      <div className="toolbar">
        <strong>M0-04</strong>
        <label>Artifact{" "}
          <select value={artifact} onChange={(e) => setArtifact(e.target.value)}>
            {prep?.artifacts.filter((a) => a.main).map((a) => <option key={a.id} value={a.id}>{a.main}</option>)}
          </select>
        </label>
        <label>Zoom{" "}
          <select value={zoom} onChange={(e) => setZoom(Number(e.target.value))}>
            {[0.5, 1, 2].map((z) => <option key={z} value={z}>{z * 100}%</option>)}
          </select>
        </label>
        <label>Rotation{" "}
          <select value={rotation} onChange={(e) => setRotation(Number(e.target.value))}>
            {[0, 90, 180, 270].map((r) => <option key={r} value={r}>{r}°</option>)}
          </select>
        </label>
        <span className="spacer" />
        <button disabled={!prep || running} onClick={() => void selftest()}>Run self-test</button>
      </div>
      <div className="main">
        <div className="viewer" ref={viewer} onClick={(e) => void onClick(e)} />
        <aside className="side">
          <h2>Forward search</h2>
          <ul className="checks">
            {markers.map((m) => (
              <li key={m.marker}><button className="link" onClick={() => void forwardTo(m.file, m.line)}>{m.file}:{m.line} ({m.marker})</button></li>
            ))}
          </ul>
          <h2>Self-test</h2>
          <ul className="checks">
            {results.map((r) => (
              <li key={r.id}><span className={r.pass ? "ok" : "bad"}>{r.pass ? "pass" : "FAIL"}</span> {r.id}<div className="muted">{r.detail}</div></li>
            ))}
          </ul>
        </aside>
      </div>
      <div className="statusbar">{status}</div>
    </div>
  );
}
