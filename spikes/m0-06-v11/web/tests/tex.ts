/** Test helper: compile a standalone .tex with the real pdflatex (fixed argv, no shell-escape). */
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";

const CANDIDATES = ["/Library/TeX/texbin/pdflatex", "/usr/local/texlive/2026/bin/universal-darwin/pdflatex", "/usr/bin/pdflatex"];

export function findPdflatex(): string | undefined {
  for (const dir of (process.env.PATH ?? "").split(delimiter)) {
    const p = join(dir, "pdflatex");
    if (dir && existsSync(p)) return p;
  }
  return CANDIDATES.find((p) => existsSync(p));
}

export function findGhostscript(): string | undefined {
  return ["/opt/homebrew/bin/gs", "/usr/local/bin/gs", "/usr/bin/gs"].find((p) => existsSync(p));
}

export interface CompileResult {
  ok: boolean;
  status: number | null;
  log: string;
  dir: string;
  /** Text extracted with Ghostscript txtwrite (undefined when gs is not installed). */
  text?: string;
}

export function compile(source: string, name = "doc"): CompileResult {
  const pdflatex = findPdflatex();
  if (!pdflatex) throw new Error("pdflatex not found");
  const dir = mkdtempSync(join(tmpdir(), "m0-06-tex-"));
  writeFileSync(join(dir, `${name}.tex`), source);
  const r = spawnSync(
    pdflatex,
    ["-no-shell-escape", "-interaction=nonstopmode", "-halt-on-error", "-file-line-error", `${name}.tex`],
    {
      cwd: dir,
      // Cleared environment as in the product runner (TRD §9); openout_any=p confines writes.
      env: { PATH: `${dirname(pdflatex)}:/usr/bin:/bin`, HOME: dir, openout_any: "p" },
      encoding: "utf8",
      timeout: 60_000,
    },
  );
  const logPath = join(dir, `${name}.log`);
  const log = existsSync(logPath) ? readFileSync(logPath, "latin1") : `${r.stdout}\n${r.stderr}`;
  const pdf = join(dir, `${name}.pdf`);
  const ok = r.status === 0 && existsSync(pdf);
  let text: string | undefined;
  const gs = findGhostscript();
  if (ok && gs) {
    const t = spawnSync(gs, ["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=txtwrite", "-sOutputFile=-", pdf], {
      encoding: "utf8",
    });
    text = t.stdout;
  }
  return { ok, status: r.status, log, dir, text };
}

/** First TeX error line(s) from a log, for assertion messages. */
export function firstError(log: string): string {
  const i = log.search(/^(!|.*:\d+: )/m);
  return i < 0 ? "" : log.slice(i, i + 600);
}
