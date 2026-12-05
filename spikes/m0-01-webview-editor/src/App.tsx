import { useEffect, useMemo, useRef, useState } from "react";
import type { EditorView } from "@codemirror/view";
import { Editor } from "./Editor";
import { fixtures } from "./fixtures";
import { createState } from "./editor/setup";
import { decode } from "./editor/eol";
import type { ThemeName } from "./editor/theme";
import { runSelfTest, type TestResult } from "./selftest";
import { autorunRequested, reportSelfTest, webviewInfo, type WebviewInfo } from "./tauri";

type ThemePref = "system" | ThemeName;

let autorunStarted = false;

const MANUAL_CHECKS = [
  "Dead key: Option+E then E types é",
  "Option+N then N types ñ; ¿ and ¡ via Option+Shift+/ and Option+1",
  "Emoji picker (Ctrl+Cmd+Space) inserts 👩‍🔬",
  "IME composition (e.g. Japanese Romaji) commits correctly; one undo removes it",
  "Arrows move over 👩‍🔬 and 🇲🇽 as one character; Backspace deletes the whole cluster",
  "Cmd+Z / Cmd+Shift+Z undo and redo",
  "Cmd+F search, replace all, then Cmd+Z restores everything",
  "Theme Light/Dark switch; System follows a macOS appearance change",
  "Copy Unicode text to another app and paste it back unchanged",
  "Trackpad scroll and text selection feel native (no lag, no jumps)",
];

function useSystemDark() {
  const mq = useMemo(() => matchMedia("(prefers-color-scheme: dark)"), []);
  const [dark, setDark] = useState(mq.matches);
  useEffect(() => {
    const on = (e: MediaQueryListEvent) => setDark(e.matches);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [mq]);
  return dark;
}

export function App() {
  const [fixtureId, setFixtureId] = useState(fixtures[0]!.id);
  const [themePref, setThemePref] = useState<ThemePref>("system");
  const systemDark = useSystemDark();
  const theme: ThemeName = themePref === "system" ? (systemDark ? "dark" : "light") : themePref;
  const [info, setInfo] = useState<WebviewInfo | null>(null);
  const [status, setStatus] = useState("");
  const [results, setResults] = useState<TestResult[] | null>(null);
  const [running, setRunning] = useState(false);
  const [checked, setChecked] = useState<boolean[]>(() => MANUAL_CHECKS.map(() => false));
  const viewRef = useRef<EditorView | null>(null);
  const testHost = useRef<HTMLDivElement>(null);

  const fixture = fixtures.find((f) => f.id === fixtureId)!;
  const decoded = useMemo(() => decode(fixture.raw), [fixture]);
  // Theme is applied through a compartment after creation, so it is not a dependency.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const editorState = useMemo(() => createState(decoded.text, { kind: fixture.kind, eol: decoded.eol, theme }), [decoded, fixture.kind]);

  useEffect(() => { document.documentElement.dataset.theme = theme; }, [theme]);

  const run = async () => {
    if (!testHost.current) return;
    setRunning(true);
    const res = await runSelfTest(testHost.current);
    setResults(res);
    setRunning(false);
    const env = { userAgent: navigator.userAgent, devicePixelRatio, ...(await webviewInfo()) };
    await reportSelfTest({ timestamp: new Date().toISOString(), env, results: res });
    viewRef.current?.focus();
  };

  useEffect(() => {
    void webviewInfo().then(setInfo);
    // StrictMode mounts effects twice in dev; run the autorun only once.
    void autorunRequested().then((yes) => { if (yes && !autorunStarted) { autorunStarted = true; void run(); } });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const onUpdate = (v: EditorView) => {
    const head = v.state.selection.main.head;
    const line = v.state.doc.lineAt(head);
    setStatus(`Ln ${line.number}, Col ${head - line.from + 1} · ${v.state.doc.lines} lines · ${decoded.eol}${decoded.bom ? " · BOM" : ""} · UTF-8`);
  };

  const passed = results?.filter((r) => r.pass).length ?? 0;

  return (
    <div className="app">
      <header className="toolbar">
        <strong>M0-01 spike</strong>
        <label>File{" "}
          <select value={fixtureId} onChange={(e) => setFixtureId(e.target.value)}>
            {fixtures.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
          </select>
        </label>
        <label>Theme{" "}
          <select value={themePref} onChange={(e) => setThemePref(e.target.value as ThemePref)}>
            <option value="system">System</option><option value="light">Light</option><option value="dark">Dark</option>
          </select>
        </label>
        <button onClick={() => void run()} disabled={running}>{running ? "Running…" : "Run self-test"}</button>
        <span className="spacer" />
        <span className="muted">{info ? `Tauri ${info.tauriVersion} · WebView ${info.webviewVersion ?? "?"} · ${info.os}/${info.arch}` : "browser (no Tauri)"}</span>
      </header>
      <main className="main">
        <section className="editor-pane">
          <Editor state={editorState} theme={theme} onView={(v) => { viewRef.current = v; }} onUpdate={onUpdate} />
        </section>
        <aside className="side">
          <h2>Self-test {results && <span className={passed === results.length ? "ok" : "bad"}>{passed}/{results.length}</span>}</h2>
          {results ? (
            <ul className="results">
              {results.map((r) => (
                <li key={r.id}><span className={r.pass ? "ok" : "bad"}>{r.pass ? "PASS" : "FAIL"}</span> <code>{r.id}</code><div className="muted">{r.detail}</div></li>
              ))}
            </ul>
          ) : <p className="muted">Not run yet.</p>}
          <h2>Manual checks</h2>
          <ul className="checks">
            {MANUAL_CHECKS.map((c, i) => (
              <li key={c}><label><input type="checkbox" checked={checked[i]} onChange={() => setChecked((s) => s.map((x, j) => (j === i ? !x : x)))} /> {c}</label></li>
            ))}
          </ul>
          <div ref={testHost} className="test-host" aria-hidden="true" />
        </aside>
      </main>
      <footer className="statusbar">{fixture.id} · {status}</footer>
    </div>
  );
}
