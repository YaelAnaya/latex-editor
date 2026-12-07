// M5-03 in the mock backend: `sync_forward`, `sync_inverse` and
// `artifact_page_boxes`, answered like the backend (open Workspace, unknown
// Artifact, no SyncTeX file, the per-file stale guard against what the
// Artifact compiled, at most 16 results) from the real `synctex` output
// recorded in tests/fixtures/synctex-geometry/recorded (see its README).
// Coordinates are SyncTeX's: points from the MediaBox's top-left, y down.
// Never used inside Tauri; the recordings load lazily, on first use.

import type { AppError } from "./generated/AppError";
import type { PageBoxes } from "./generated/PageBoxes";
import type { SyncBox } from "./generated/SyncBox";
import type { SyncLocation } from "./generated/SyncLocation";
import type { MockArtifact } from "./mock-artifacts";
import type { Handlers } from "./mock-bridge";

/** What an e2e or unit test sets on `globalThis.__LATEX_EDITOR_MOCK_SYNCTEX__`. */
export interface MockSyncTexOptions {
  /**
   * Answer from the recorded CLI output for an Artifact whose Main Document
   * has a recording (`main.tex`, `cropped.tex`, `rotated.tex`,
   * `alternatives.tex`); the test injects the recorded PDF's bytes through
   * `__LATEX_EDITOR_MOCK_PDF__`. Without it, forward and inverse find nothing
   * and the page boxes are the mock PDF's single Letter page.
   */
  recorded?: boolean;
  /**
   * A failure as the backend reports it: the Artifact has no SyncTeX file
   * (`SYNC_UNAVAILABLE`), `synctex` is missing (`TOOL_MISSING`), or the CLI
   * did not answer in time (`TIMEOUT`).
   */
  fail?: "noSyncTex" | "toolMissing" | "timeout";
}

/** The most results one search returns (the backend's cap). */
export const MAX_SYNC_RESULTS = 16;

const options = (): MockSyncTexOptions =>
  (globalThis as { __LATEX_EDITOR_MOCK_SYNCTEX__?: MockSyncTexOptions }).__LATEX_EDITOR_MOCK_SYNCTEX__ ?? {};

/** Set by e2e tests to observe the SyncTeX calls made. */
const probe = () =>
  (globalThis as { __LATEX_EDITOR_MOCK_SYNC_CALLS__?: { command: string; input: unknown }[] })
    .__LATEX_EDITOR_MOCK_SYNC_CALLS__;

// ---- The CLI's output format (mirrors crates/domain/src/synctex.rs) --------

type SyncRecord = Map<string, string>;

/** `key:value` records inside "SyncTeX result begin/end"; a record starts at `Output:` or a repeated key. */
export function syncTexRecords(out: string): SyncRecord[] {
  const recs: SyncRecord[] = [];
  let inside = false;
  for (const line of out.split(/\r?\n/)) {
    if (line === "SyncTeX result begin") inside = true;
    else if (line === "SyncTeX result end") inside = false;
    else if (inside) {
      const i = line.indexOf(":");
      if (i < 0) continue;
      const key = line.slice(0, i);
      const last = recs.at(-1);
      if (key === "Output" || !last || last.has(key)) recs.push(new Map());
      recs.at(-1)?.set(key, line.slice(i + 1));
    }
  }
  return recs;
}

const num = (r: SyncRecord, k: string): number | null => {
  const v = r.get(k)?.trim();
  if (v === undefined || v === "") return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
};
const positive = (r: SyncRecord, k: string): number | null => {
  const n = num(r, k);
  return n !== null && Number.isInteger(n) && n >= 1 ? n : null;
};

/** `synctex view` output → line boxes (left `h`, top `v - H`), CLI order, duplicates removed, capped. */
export function syncTexViewBoxes(out: string): SyncBox[] {
  const boxes: SyncBox[] = [];
  const seen = new Set<string>();
  for (const r of syncTexRecords(out)) {
    const page = positive(r, "Page");
    const [h, v, w, hh] = [num(r, "h"), num(r, "v"), num(r, "W"), num(r, "H")];
    if (page === null || h === null || v === null || w === null || hh === null) continue;
    if (num(r, "x") === null || num(r, "y") === null) continue;
    const height = Math.max(hh, 0);
    const b: SyncBox =
      w < 0 ? { page, x: h + w, y: v - height, width: -w, height } : { page, x: h, y: v - height, width: w, height };
    const key = `${b.page}:${b.x}:${b.y}:${b.width}:${b.height}`;
    if (seen.has(key)) continue;
    seen.add(key);
    boxes.push(b);
    if (boxes.length === MAX_SYNC_RESULTS) break;
  }
  return boxes;
}

/** `synctex edit` output → (input as TeX named it, line, column or null). */
export function syncTexEditRecords(out: string): { input: string; line: number; column: number | null }[] {
  return syncTexRecords(out).flatMap((r) => {
    const input = r.get("Input");
    const line = positive(r, "Line");
    return input && line !== null ? [{ input, line, column: positive(r, "Column") }] : [];
  });
}

/** Resolves `.`/`..` in an absolute path; null if not absolute or above `/`. */
function normalizeAbsolute(p: string): string | null {
  if (!p.startsWith("/")) return null;
  const parts: string[] = [];
  for (const c of p.split("/")) {
    if (c === "" || c === ".") continue;
    if (c === "..") {
      if (parts.pop() === undefined) return null;
    } else parts.push(c);
  }
  return `/${parts.join("/")}`;
}

/** A SyncTeX `Input:` name → the manifest's Project path (exact, else a unique NFD match), or null. */
export function mapSyncTexInput(input: string, root: string, manifest: Iterable<string>): string | null {
  const norm = normalizeAbsolute(input);
  const base = normalizeAbsolute(root);
  if (!norm || !base || !norm.startsWith(`${base}/`)) return null;
  const rel = norm.slice(base.length + 1);
  const entries = [...manifest];
  if (entries.includes(rel)) return rel;
  const same = entries.filter((e) => e.normalize("NFD") === rel.normalize("NFD"));
  return same.length === 1 ? (same[0] ?? null) : null;
}

// ---- Recordings -------------------------------------------------------------

interface RecordedQuery {
  marker: string;
  path: string;
  line: number;
  view: string;
  edit: string;
  editAt: { page: number; x: number; y: number };
}
interface Recording {
  mainDocument: string;
  pdf: string;
  synctex: string;
  snapshotRoot: string;
  pageBoxes: PageBoxes[];
  queries: RecordedQuery[];
  /** Lines that are not typeset (preamble, blank, comment, past the end) and the CLI's answer. */
  probes?: { kind: string; path: string; line: number; view: string }[];
}
type RecordedIndex = { recordings: Recording[] };

const RECORDED_DIR = "../../../../tests/fixtures/synctex-geometry/recorded/";
const OUTPUTS = import.meta.glob<string>("../../../../tests/fixtures/synctex-geometry/recorded/*.txt", {
  query: "?raw",
  import: "default",
});
const INDEX = import.meta.glob<RecordedIndex>("../../../../tests/fixtures/synctex-geometry/recorded/index.json", {
  import: "default",
});

let loadedIndex: Promise<RecordedIndex> | null = null;
/** The recordings' index (`index.json`). */
export function recordedIndex(): Promise<RecordedIndex> {
  if (!loadedIndex) {
    const load = INDEX[`${RECORDED_DIR}index.json`];
    loadedIndex = load ? load() : Promise.resolve({ recordings: [] });
  }
  return loadedIndex;
}
/** One recorded output file, by name. */
export async function recordedOutput(name: string): Promise<string> {
  const load = OUTPUTS[`${RECORDED_DIR}${name}`];
  if (!load) throw new Error(`no recorded output ${name}`);
  return load();
}
async function recordingFor(a: MockArtifact): Promise<Recording | null> {
  if (!options().recorded) return null;
  return (await recordedIndex()).recordings.find((r) => r.mainDocument === a.mainDocument) ?? null;
}

// ---- Handlers ---------------------------------------------------------------

export interface MockSyncHost {
  /** The open Project, if any. */
  open(): string | null;
  /** The text of a Project file now (undefined: no such file). */
  text(path: string): string | undefined;
  /** An Artifact of the Project. */
  artifact(projectId: string, artifactId: string): MockArtifact | undefined;
}

const err = (code: AppError["code"], messageKey: string, details?: AppError["details"]): AppError =>
  details ? { code, messageKey, retryable: false, details } : { code, messageKey, retryable: false };
const invalid = (field: string) => err("INVALID_ARGUMENT", "error.invalidArgument", { field });
/** US Letter, the mock PDF's page (`mockPdf`). */
const LETTER: PageBoxes = { media: [0, 0, 612, 792], crop: [0, 0, 612, 792], rotate: 0 };

export function createMockSync(host: MockSyncHost) {
  const needOpen = (projectId: string) => {
    if (host.open() !== projectId) throw err("PROJECT_BUSY", "error.projectNotOpen");
  };
  /** The Artifact of the open Workspace (`NOT_FOUND` like the other `artifact_*` commands). */
  const artifactOf = (projectId: string, artifactId: string): MockArtifact => {
    const a = host.artifact(projectId, artifactId);
    if (!a) throw err("NOT_FOUND", "artifact.notFound", { what: "artifact" });
    return a;
  };
  /** SyncTeX file and tool, as the backend checks them before running the CLI. */
  const ready = (a: MockArtifact) => {
    if (!a.hasSyncTex || options().fail === "noSyncTex") throw err("SYNC_UNAVAILABLE", "sync.noFile");
    if (options().fail === "toolMissing") throw err("TOOL_MISSING", "sync.toolMissing", { tool: "synctex" });
  };
  const run = () => {
    if (options().fail === "timeout")
      throw { ...err("TIMEOUT", "sync.timeout", { tool: "synctex" }), retryable: true } satisfies AppError;
  };
  /** The per-file stale guard: the file now against the text the Artifact compiled. */
  const stale = (a: MockArtifact, path: string): AppError | null => {
    const compiled = a.manifest.get(path);
    if (compiled === undefined) return err("STALE_VERSION", "sync.notInBuild", { path, reason: "notInBuild" });
    const now = host.text(path);
    if (now === undefined) return err("STALE_VERSION", "sync.stale", { path, reason: "deleted" });
    return now === compiled ? null : err("STALE_VERSION", "sync.stale", { path, reason: "diskChanged" });
  };
  const validPath = (p: string) =>
    p.length > 0 &&
    !p.startsWith("/") &&
    !p.includes("\\") &&
    !p.split("/").some((c) => c === "" || c === "." || c === "..");
  const index = (n: number) => Number.isInteger(n) && n >= 1 && n <= 10_000_000;
  const coordinate = (v: number) => Number.isFinite(v) && Math.abs(v) <= 1_000_000;

  const handlers: Pick<Handlers, "sync_forward" | "sync_inverse" | "artifact_page_boxes"> = {
    sync_forward: async ({ input }) => {
      probe()?.push({ command: "sync_forward", input });
      needOpen(input.projectId);
      if (!index(input.line)) throw invalid("line");
      if (!validPath(input.path)) throw invalid("path");
      const a = artifactOf(input.projectId, input.artifactId);
      ready(a);
      const refused = stale(a, input.path);
      if (refused) throw refused;
      // Past the file's last line: nothing (SyncTeX would answer the document's last lines).
      if (input.line > (host.text(input.path) ?? "").split("\n").length) return [];
      run();
      const rec = await recordingFor(a);
      // A typeset marker line, or a line SyncTeX answers with its nearest record.
      const view =
        rec?.queries.find((q) => q.path === input.path && q.line === input.line)?.view ??
        rec?.probes?.find((p) => p.path === input.path && p.line === input.line)?.view;
      return view ? syncTexViewBoxes(await recordedOutput(view)) : [];
    },
    sync_inverse: async ({ input }) => {
      probe()?.push({ command: "sync_inverse", input });
      needOpen(input.projectId);
      if (!index(input.page)) throw invalid("page");
      if (!coordinate(input.x)) throw invalid("x");
      if (!coordinate(input.y)) throw invalid("y");
      const a = artifactOf(input.projectId, input.artifactId);
      ready(a);
      run();
      const rec = await recordingFor(a);
      if (!rec) return [];
      // The recorded query whose line box holds the point answers with its recorded `edit`.
      let hit: RecordedQuery | undefined;
      for (const q of rec.queries) {
        const boxes = syncTexViewBoxes(await recordedOutput(q.view));
        const inside = boxes.some(
          (b) =>
            b.page === input.page &&
            input.x >= b.x &&
            input.x <= b.x + b.width &&
            input.y >= b.y - 1 &&
            input.y <= b.y + b.height + 1,
        );
        if (inside) {
          hit = q;
          break;
        }
      }
      if (!hit) return [];
      const found: SyncLocation[] = [];
      for (const r of syncTexEditRecords(await recordedOutput(hit.edit))) {
        const path = mapSyncTexInput(r.input, rec.snapshotRoot, a.manifest.keys());
        if (path && !found.some((l) => l.path === path && l.line === r.line))
          found.push({ path, line: r.line, column: r.column });
        if (found.length === MAX_SYNC_RESULTS) break;
      }
      // The best location must be unchanged on disk; alternatives in changed files are dropped.
      const first = found[0];
      const refused = first ? stale(a, first.path) : null;
      if (refused) throw refused;
      return found.filter((l, i) => i === 0 || stale(a, l.path) === null);
    },
    artifact_page_boxes: async ({ input }) => {
      probe()?.push({ command: "artifact_page_boxes", input });
      needOpen(input.projectId);
      const a = artifactOf(input.projectId, input.artifactId);
      const rec = await recordingFor(a);
      return rec ? rec.pageBoxes : [LETTER];
    },
  };
  return { handlers };
}
