// What a mock Build "compiles" (M4-04): a fake latexmk transcript streamed in
// pieces while it runs, and the Build diagnostics a real log would give for
// the mock Project's text. Plays the backend for Vitest, Playwright and the
// plain-browser dev mode; real parsing is tested in Rust (domain::logparse).
import type { BuildDiagnostics } from "./generated/BuildDiagnostics";
import type { Diagnostic } from "./generated/Diagnostic";
import type { LogChunk } from "./generated/LogChunk";
import type { LogCursor } from "./generated/LogCursor";

/** The next mock Build fails this way before latexmk runs (a missing tool…); tests set it. */
export const mockBuildFailure: { next: { errorCode: string; failedTool: string | null } | null } = { next: null };

export interface MockCompile {
  result: "succeeded" | "failed";
  errorCode: string | null;
  failedTool: string | null;
  diagnostics: BuildDiagnostics;
  /** The transcript: stdout and stderr, written in `pieces` steps while it runs. */
  stdout: string;
  stderr: string;
}

const bytes = (s: string) => new TextEncoder().encode(s).length;

/**
 * Compiles the mock Project from `main`: `\input{x}` follows files; a line with
 * an undefined macro (`\noExiste…`, `\thisMacroDoesNotExist`) is an error at
 * that file and line (`-file-line-error`, located); a missing input is an
 * unlocated error; `\cite{k}` without a `refs.bib` entry is a warning.
 */
export function mockCompile(
  buildId: string,
  main: string,
  files: Map<string, string>,
  hashOf: (text: string) => string,
): MockCompile {
  const failure = mockBuildFailure.next;
  mockBuildFailure.next = null;
  const diagnostics: Diagnostic[] = [];
  const out: string[] = [
    "Latexmk: This is Latexmk, John Collins, Version 4.88 (mock)",
    "Running 'pdflatex -synctex=1 -interaction=nonstopmode -file-line-error -halt-on-error'",
    "This is pdfTeX, Version 3.141592653-2.6-1.40.29 (TeX Live 2026) (mock)",
  ];
  const err: string[] = [];
  const dir = main.includes("/") ? main.slice(0, main.lastIndexOf("/") + 1) : "";
  const bib = files.get("refs.bib") ?? "";
  let failed = false;
  const add = (d: Omit<Diagnostic, "id" | "source" | "buildId" | "stale">) =>
    diagnostics.push({ ...d, id: `build-${buildId}-${diagnostics.length}`, source: "build", buildId, stale: false });
  const visit = (path: string, depth: number) => {
    if (failed || depth > 8) return;
    out.push(`(./${path.slice(dir.length)}`);
    const lines = (files.get(path) ?? "").split("\n");
    for (const [i, line] of lines.entries()) {
      if (failed) return;
      const undefinedMacro = /\\(noExiste\w*|thisMacroDoesNotExist)/.exec(line);
      if (undefinedMacro) {
        out.push(`./${path.slice(dir.length)}:${i + 1}: Undefined control sequence.`, `l.${i + 1} ${line.trim()}`);
        add({
          severity: "error",
          message: `Undefined control sequence.\nl.${i + 1} ${line.slice(0, undefinedMacro.index + undefinedMacro[0].length).trim()}`,
          location: { path, range: { start: { line: i, character: 0 }, end: { line: i, character: 0 } } },
          accuracy: "exact",
        });
        failed = true;
        return;
      }
      for (const m of line.matchAll(/\\cite\{([^}]*)\}/g)) {
        const key = m[1] ?? "";
        if (!bib.includes(`{${key},`)) {
          const message = `LaTeX Warning: Citation \`${key}' on page 1 undefined on input line ${i + 1}.`;
          out.push(message);
          add({
            severity: "warning",
            message,
            location: { path, range: { start: { line: i, character: 0 }, end: { line: i, character: 0 } } },
            accuracy: "approximate",
          });
        }
      }
      const input = /\\(?:input|include)\{([^}]*)\}/.exec(line);
      if (input) {
        const ref = (input[1] ?? "").endsWith(".tex") ? (input[1] ?? "") : `${input[1]}.tex`;
        const target = dir + ref;
        if (!files.has(target)) {
          out.push(`! LaTeX Error: File \`${ref}' not found.`, `./${path.slice(dir.length)}:${i + 1}: Emergency stop.`);
          add({ severity: "error", message: `LaTeX Error: File \`${ref}' not found.\nl.${i + 1} ${line.trim()}` });
          failed = true;
          return;
        }
        visit(target, depth + 1);
      }
    }
    out.push(")");
  };
  if (!failure) visit(main, 0);
  if (failed || failure) err.push("Latexmk: Errors, so I did not complete making targets");
  out.push(failed ? "Latexmk: Errors, so I did not complete making targets" : "Output written on main.pdf (1 page).");
  const compiled = [...new Set(diagnostics.flatMap((d) => (d.location ? [d.location.path] : [])))].map((path) => ({
    path,
    sha256: hashOf(files.get(path) ?? ""),
  }));
  const errorCode = failure ? failure.errorCode : failed ? "TOOL_FAILED" : null;
  const failedTool = failure ? failure.failedTool : null;
  const result = failure || failed ? "failed" : "succeeded";
  return {
    result,
    errorCode,
    failedTool,
    diagnostics: {
      buildId,
      status: result,
      errorCode,
      failedTool,
      diagnostics: failure ? [] : diagnostics,
      compiled: failure ? [] : compiled,
    },
    stdout: failure ? "" : `${out.join("\n")}\n`,
    stderr: failure ? "" : err.map((l) => `${l}\n`).join(""),
  };
}

/** A mock Build's log: written in steps while it runs, then finished. */
export interface MockLog {
  stdout: string;
  stderr: string;
  /** How much of each stream has been "written" so far (characters). */
  written: { stdout: number; stderr: number };
  finished: boolean;
  /** Called when more is written. */
  listeners: Set<() => void>;
}

export function mockLog(): MockLog {
  return { stdout: "", stderr: "", written: { stdout: 0, stderr: 0 }, finished: false, listeners: new Set() };
}

/** Writes the next of `steps` pieces of the transcript (all of it at the last step). */
export function writeStep(log: MockLog, step: number, steps: number) {
  const part = (s: string) => (step >= steps ? s.length : Math.floor((s.length * step) / steps));
  log.written = { stdout: part(log.stdout), stderr: part(log.stderr) };
  for (const f of log.listeners) f();
}

/**
 * Streams `log` from `cursor` (bytes per stream, like the backend) to `post`,
 * following it until it is finished. Returns a function that stops following.
 */
export function followLog(log: MockLog, cursor: LogCursor | undefined, post: (c: LogChunk) => void): () => void {
  const sent = { stdout: cursor?.stdout ?? 0, stderr: cursor?.stderr ?? 0 };
  const flush = () => {
    for (const stream of ["stdout", "stderr"] as const) {
      const text = log[stream].slice(0, log.written[stream]);
      // Byte offset → character offset (mock text is small).
      let chars = 0;
      while (chars < text.length && bytes(text.slice(0, chars)) < sent[stream]) chars += 1;
      const rest = text.slice(chars);
      if (rest) {
        const end = sent[stream] + bytes(rest);
        post({ stream, offset: sent[stream], end, text: rest, truncated: false });
        sent[stream] = end;
      }
    }
    if (log.finished) stop();
  };
  const stop = () => log.listeners.delete(flush);
  log.listeners.add(flush);
  queueMicrotask(flush);
  return stop;
}
