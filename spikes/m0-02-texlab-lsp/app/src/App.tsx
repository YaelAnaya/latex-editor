import { useEffect, useRef, useState } from "react";
import { EditorView } from "@codemirror/view";
import type { LSPClient } from "@codemirror/lsp-client";
import { createState } from "./editor/setup";
import { decode } from "./editor/eol";
import { createClient, SpikeWorkspace } from "./lsp";
import { autorunRequested, log, projectInfo, readFile, reportSelfTest, type ProjectInfo } from "./tauri";
import { runSelfTest, type TestResult } from "./selftest";

let autorunStarted = false;

export function App() {
  const [project, setProject] = useState<ProjectInfo | null>(null);
  const [client, setClient] = useState<LSPClient | null>(null);
  const [uri, setUri] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [results, setResults] = useState<TestResult[] | null>(null);
  const [running, setRunning] = useState(false);
  const host = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const waiters = useRef<((v: EditorView) => void)[]>([]);
  const uriRef = useRef<string | null>(null);

  // Load a file into the single editor; resolves with the new view.
  const openUri = (target: string) =>
    new Promise<EditorView>((resolve) => {
      log(`openUri ${target.split('/').pop()} current=${uriRef.current?.split('/').pop()} hasView=${!!viewRef.current}`);
      waiters.current.push(resolve);
      // Same file: bump the reload counter to force a fresh load from disk.
      if (uriRef.current === target) setReload((n) => n + 1);
      else setUri(target);
    });

  useEffect(() => {
    SpikeWorkspace.display = (target) => openUri(target);
    (async () => {
      try {
        const p = await projectInfo();
        setProject(p);
        const c = await createClient(p.rootUri);
        setClient(c);
        setUri(`${p.rootUri}chapters/intro.tex`);
      } catch (e) {
        setError(String(e));
        log(`startup failed: ${String(e)}`);
      }
    })();
  }, []);

  useEffect(() => {
    uriRef.current = uri;
    if (!uri || !client || !host.current) return;
    let cancelled = false;
    let view: EditorView | null = null;
    log(`load effect ${uri.split('/').pop()}`);
    (async () => {
      const raw = await readFile(uri).catch((e) => { log(`readFile failed: ${String(e)}`); throw e; });
      log(`loaded ${uri.split('/').pop()} cancelled=${cancelled}`);
      if (cancelled || !host.current) return;
      const d = decode(raw);
      const kind = uri.endsWith(".bib") ? "bib" : "tex";
      const state = createState(d.text, {
        kind, eol: d.eol, theme: "light",
        extra: [client.plugin(uri, kind === "bib" ? "bibtex" : "latex")],
      });
      host.current.replaceChildren();
      view = new EditorView({ state, parent: host.current });
      viewRef.current = view;
      view.focus();
      log(`view ready, resolving ${waiters.current.length} waiter(s)`);
      for (const w of waiters.current.splice(0)) w(view);
    })();
    return () => { cancelled = true; view?.destroy(); if (viewRef.current === view) viewRef.current = null; };
  }, [uri, client, reload]);

  const run = async () => {
    if (!client || !project) return;
    setRunning(true);
    const res = await runSelfTest({ client, rootUri: project.rootUri, openUri, currentUri: () => uriRef.current, view: () => viewRef.current });
    setResults(res);
    setRunning(false);
    await reportSelfTest({ timestamp: new Date().toISOString(), userAgent: navigator.userAgent, results: res });
  };

  useEffect(() => {
    if (!client || autorunStarted) return;
    void autorunRequested().then((yes) => { if (yes && !autorunStarted) { autorunStarted = true; void run(); } });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client]);

  const rel = (u: string | null) => (u && project ? u.slice(project.rootUri.length) : "");
  const passed = results?.filter((r) => r.pass).length ?? 0;

  return (
    <div className="app">
      <header className="toolbar">
        <strong>M0-02 spike</strong>
        <span className="muted">{client ? "TexLab ready (restricted)" : error ?? "Starting TexLab…"}</span>
        <span className="spacer" />
        <button onClick={() => void run()} disabled={!client || running}>{running ? "Running…" : "Run self-test"}</button>
      </header>
      <main className="main">
        <section className="editor-pane"><div ref={host} className="editor-host" /></section>
        <aside className="side">
          <h2>Files</h2>
          <ul className="results">
            {project?.files.map((f) => (
              <li key={f}><button className="link" onClick={() => void openUri(project.rootUri + f)}>{f === rel(uri) ? <strong>{f}</strong> : f}</button></li>
            ))}
          </ul>
          <h2>Self-test {results && <span className={passed === results.length ? "ok" : "bad"}>{passed}/{results.length}</span>}</h2>
          {results ? (
            <ul className="results">
              {results.map((r) => (
                <li key={r.id}><span className={r.pass ? "ok" : "bad"}>{r.pass ? "PASS" : "FAIL"}</span> <code>{r.id}</code><div className="muted">{r.detail}</div></li>
              ))}
            </ul>
          ) : <p className="muted">Try: Ctrl+Space for completion, hover a citation, F12 on \ref, Shift+F12 on \label.</p>}
        </aside>
      </main>
      <footer className="statusbar">{rel(uri)}</footer>
    </div>
  );
}
