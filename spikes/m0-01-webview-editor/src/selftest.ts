import { EditorState, EditorSelection } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { isolateHistory, undo, redo, cursorCharRight, deleteCharBackward } from "@codemirror/commands";
import { SearchQuery, setSearchQuery, replaceAll } from "@codemirror/search";
import { forceParsing } from "@codemirror/language";
import { createState, setTheme, pageStyleNonce } from "./editor/setup";
import { decode, serialize, detectEol } from "./editor/eol";
import { fixtures } from "./fixtures";
import { log } from "./tauri";

export interface TestResult { id: string; pass: boolean; detail: string }

// rAF never fires while the window is hidden/occluded; fall back to a timeout.
const frame = () => new Promise<void>((r) => {
  const t = setTimeout(r, 250);
  requestAnimationFrame(() => { clearTimeout(t); r(); });
});
const fixture = (id: string) => {
  const f = fixtures.find((x) => x.id === id);
  if (!f) throw new Error(`missing fixture ${id}`);
  return f;
};

function mount(host: HTMLElement, state: EditorState) {
  host.replaceChildren();
  return new EditorView({ state, parent: host });
}

type Test = (host: HTMLElement) => Promise<TestResult> | TestResult;

const tests: Record<string, Test> = {
  "eol-roundtrip-lf": () => {
    const f = fixture("minimal/main.tex"), d = decode(f.raw);
    const s = createState(d.text, { kind: "tex", eol: d.eol, theme: "light" });
    const out = serialize(s, d);
    return { id: "", pass: out === f.raw && d.eol === "LF", detail: `eol=${d.eol} bytesEqual=${out === f.raw}` };
  },
  "eol-roundtrip-crlf": () => {
    const f = fixture("unicode/main.tex"), d = decode(f.raw);
    const s = createState(d.text, { kind: "tex", eol: d.eol, theme: "light" });
    const out = serialize(s, d);
    const noStrayCR = !s.doc.toString().includes("\r");
    return {
      id: "", pass: out === f.raw && d.eol === "CRLF" && noStrayCR,
      detail: `eol=${d.eol} lines=${s.doc.lines} bytesEqual=${out === f.raw} noStrayCR=${noStrayCR}`,
    };
  },
  "eol-mixed-detected": () => {
    const eol = detectEol("a\r\nb\nc\r\n");
    return { id: "", pass: eol === "MIXED", detail: `eol=${eol} (save must warn: normalized)` };
  },
  "bom-preserved": () => {
    const raw = "\uFEFF\\documentclass{article}\n";
    const d = decode(raw);
    const out = serialize(createState(d.text, { kind: "tex", eol: d.eol, theme: "light" }), d);
    return { id: "", pass: d.bom && out === raw, detail: `bom=${d.bom} bytesEqual=${out === raw}` };
  },
  "unicode-insert": (host) => {
    const view = mount(host, createState("", { kind: "tex", eol: "LF", theme: "light" }));
    const sample = "áéíóú ñ ü ¿¡ — e\u0301 😀 👩‍🔬 🇲🇽 𝔸 日本語 αβγ “q” «a»";
    view.dispatch({ changes: { from: 0, insert: sample }, userEvent: "input.type" });
    const ok = view.state.sliceDoc() === sample;
    view.destroy();
    return { id: "", pass: ok, detail: `utf16Length=${sample.length} roundtrip=${ok}` };
  },
  "grapheme-cursor-and-backspace": (host) => {
    const doc = "a👩‍🔬b🇲🇽ce\u0301d";
    const view = mount(host, createState(doc, { kind: "tex", eol: "LF", theme: "light" }));
    const steps: number[] = [];
    view.dispatch({ selection: EditorSelection.cursor(0) });
    for (let i = 0; i < 6; i++) { cursorCharRight(view); steps.push(view.state.selection.main.head); }
    // expected: a | 👩‍🔬 (5) | b | 🇲🇽 (4) | c | é (2)
    const expected = [1, 6, 7, 11, 12, 14];
    view.dispatch({ selection: EditorSelection.cursor(6) });
    deleteCharBackward(view);
    const afterBackspace = view.state.sliceDoc();
    view.destroy();
    const pass = JSON.stringify(steps) === JSON.stringify(expected) && afterBackspace === "ab🇲🇽ce\u0301d";
    return { id: "", pass, detail: `steps=${steps.join(",")} expected=${expected.join(",")} backspaceRemovesCluster=${afterBackspace === "ab🇲🇽ce\u0301d"}` };
  },
  "undo-redo": (host) => {
    const view = mount(host, createState("x", { kind: "tex", eol: "LF", theme: "light" }));
    for (const s of ["1", "2", "3"]) {
      view.dispatch({ changes: { from: view.state.doc.length, insert: s }, annotations: isolateHistory.of("full"), userEvent: "input.type" });
    }
    const full = view.state.sliceDoc();
    undo(view); undo(view); undo(view);
    const undone = view.state.sliceDoc();
    redo(view); redo(view); redo(view);
    const redone = view.state.sliceDoc();
    view.destroy();
    return { id: "", pass: full === "x123" && undone === "x" && redone === "x123", detail: `full=${full} undone=${undone} redone=${redone}` };
  },
  "replace-all-reversible": (host) => {
    const src = "\\foo{a} \\foo{b}\n\\foo{c}";
    const view = mount(host, createState(src, { kind: "tex", eol: "LF", theme: "light" }));
    view.dispatch({ effects: setSearchQuery.of(new SearchQuery({ search: "\\foo", replace: "\\bar", literal: true })) });
    replaceAll(view);
    const replaced = view.state.sliceDoc();
    undo(view);
    const restored = view.state.sliceDoc();
    view.destroy();
    return { id: "", pass: replaced === "\\bar{a} \\bar{b}\n\\bar{c}" && restored === src, detail: `literal=true replacedOk=${replaced === "\\bar{a} \\bar{b}\n\\bar{c}"} restored=${restored === src} (non-literal mode treats backslashes as escapes)` };
  },
  "highlighting-tokens": async (host) => {
    const results: string[] = [];
    let pass = true;
    for (const id of ["minimal/main.tex", "unicode/refs.bib"]) {
      const f = fixture(id), d = decode(f.raw);
      const view = mount(host, createState(d.text, { kind: f.kind, eol: d.eol, theme: "light" }));
      forceParsing(view, view.state.doc.length, 500);
      await frame();
      const spans = view.contentDOM.querySelectorAll(".cm-line span[class]").length;
      results.push(`${id}:${spans}`);
      pass &&= spans > 5;
      view.destroy();
    }
    return { id: "", pass, detail: `styledSpans ${results.join(" ")}` };
  },
  "selection-visible": async (host) => {
    // Select within one line and across lines, then check every drawn
    // selection box: nothing opaque may be painted on top of it.
    const out: string[] = [];
    let pass = true;
    const cases: [string, number, number][] = [["single-line", 2, 12], ["multi-line", 2, 30]];
    for (const theme of ["light", "dark"] as const) {
      for (const [name, from, to] of cases) {
        const view = mount(host, createState("first line of text\nsecond line of text\nthird", { kind: "tex", eol: "LF", theme }));
        view.focus();
        view.dispatch({ selection: EditorSelection.range(from, to) });
        await frame(); await frame();
        const boxes = [...view.dom.querySelectorAll<HTMLElement>(".cm-selectionBackground")];
        const hidden: string[] = [];
        for (const box of boxes) {
          const r = box.getBoundingClientRect();
          const stack = document.elementsFromPoint(r.left + Math.min(4, r.width / 2), r.top + r.height / 2);
          const idx = stack.indexOf(box);
          const covering = stack.slice(0, idx < 0 ? stack.length : idx)
            .map((el) => ({ el, bg: getComputedStyle(el).backgroundColor }))
            .filter(({ bg }) => !/rgba\(\d+, \d+, \d+, 0(\.0+)?\)/.test(bg) && bg !== "transparent" && !bg.startsWith("rgba"));
          if (idx < 0 || covering.length) hidden.push(covering.map(({ el, bg }) => `${(el as HTMLElement).className || el.tagName}=${bg}`).join("+") || "not-in-stack");
        }
        const sel = boxes[0] ? getComputedStyle(boxes[0]).backgroundColor : "none";
        out.push(`${theme}/${name}: boxes=${boxes.length} selBg=${sel} hiddenBy=[${hidden.join(" ; ")}]`);
        pass &&= boxes.length > 0 && hidden.length === 0;
        view.destroy();
      }
    }
    return { id: "", pass, detail: out.join(" | ") };
  },
  "theme-switch": async (host) => {
    const view = mount(host, createState("x", { kind: "tex", eol: "LF", theme: "light" }));
    await frame();
    const light = getComputedStyle(view.dom).backgroundColor;
    setTheme(view, "dark");
    await frame();
    const dark = getComputedStyle(view.dom).backgroundColor;
    view.destroy();
    return { id: "", pass: light !== dark && light !== "" && dark !== "", detail: `light=${light} dark=${dark}` };
  },
  "styles-under-csp": async (host) => {
    // CodeMirror injects its base styles at runtime; under a strict CSP they
    // must still apply. Also probe whether an inline <style> is blocked.
    const view = mount(host, createState("x", { kind: "tex", eol: "LF", theme: "light" }));
    await frame();
    const display = getComputedStyle(view.dom).display;
    const probe = document.createElement("style");
    probe.textContent = "#csp-probe{width:123px}";
    document.head.append(probe);
    const el = document.createElement("div"); el.id = "csp-probe"; document.body.append(el);
    await frame();
    const inlineStyleApplied = getComputedStyle(el).width === "123px";
    probe.remove(); el.remove(); view.destroy();
    return { id: "", pass: display === "flex", detail: `cmDisplay=${display} styleNonce=${pageStyleNonce() ? "present" : "absent"} inlineStyleTagApplied=${inlineStyleApplied} (false ⇒ CSP enforced)` };
  },
  "typing-latency-5000-lines": async (host) => {
    if (document.visibilityState !== "visible") {
      return { id: "", pass: false, detail: "SKIPPED: window not visible (rAF paused); rerun with the window in front" };
    }
    const body = fixture("minimal/main.tex").raw;
    const lines: string[] = [];
    while (lines.length < 5000) lines.push(...body.split("\n"));
    const doc = lines.slice(0, 5000).join("\n");
    host.style.height = "400px";
    const view = mount(host, createState(doc, { kind: "tex", eol: "LF", theme: "light" }));
    const mid = view.state.doc.line(2500).from;
    view.dispatch({ selection: EditorSelection.cursor(mid), scrollIntoView: true });
    view.focus();
    await frame(); await frame();
    const samples: number[] = [];
    for (let i = 0; i < 200; i++) {
      const t0 = performance.now();
      const pos = view.state.selection.main.head;
      view.dispatch({ changes: { from: pos, insert: "a" }, selection: EditorSelection.cursor(pos + 1), userEvent: "input.type" });
      await frame();
      samples.push(performance.now() - t0);
    }
    view.destroy();
    host.style.height = "";
    samples.sort((a, b) => a - b);
    const q = (p: number) => samples[Math.min(samples.length - 1, Math.floor(p * samples.length))] ?? NaN;
    const p95 = q(0.95);
    return {
      id: "", pass: p95 <= 50,
      detail: `n=200 p50=${q(0.5).toFixed(1)}ms p95=${p95.toFixed(1)}ms max=${(samples.at(-1) ?? NaN).toFixed(1)}ms (dispatch→next frame; target NFR-01 p95≤50ms)`,
    };
  },
};

export async function runSelfTest(host: HTMLElement): Promise<TestResult[]> {
  const out: TestResult[] = [];
  for (const [id, test] of Object.entries(tests)) {
    log(`test start ${id} visibility=${document.visibilityState}`);
    try {
      const r = await test(host);
      out.push({ ...r, id });
    } catch (e) {
      out.push({ id, pass: false, detail: `threw: ${e instanceof Error ? e.message : String(e)}` });
    }
  }
  host.replaceChildren();
  return out;
}
