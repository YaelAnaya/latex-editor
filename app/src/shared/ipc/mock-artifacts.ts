// M4-05 in the mock backend: a succeeded mock Build publishes an Artifact
// candidate (`workspace://artifact-candidate`), its PDF is served in ranges by
// `artifact_read_pdf`, and `artifact_ack` promotes it to the Last Good
// Artifact of its Main Document (`workspace://artifact-ready`) or fails the
// Build with ARTIFACT_INVALID, like the backend. Never used inside Tauri.

import type { AppError } from "./generated/AppError";
import type { Artifact } from "./generated/Artifact";
import type { ArtifactStatus } from "./generated/ArtifactStatus";
import type { EventEnvelope } from "./generated/EventEnvelope";
import type { Handlers } from "./mock-bridge";

const CANDIDATE = "workspace://artifact-candidate";
const READY = "workspace://artifact-ready";
/** A Main Document whose text contains this marker produces a PDF that PDF.js can't open. */
export const MOCK_CORRUPT_PDF_MARKER = "% mock: corrupt-pdf";
/** …a well-formed PDF cut inside its cross-reference table. */
export const MOCK_TRUNCATED_PDF_MARKER = "% mock: truncated-pdf";
/** …a candidate whose `byteLength` is over the viewer's 100 MiB limit (never read). */
export const MOCK_OVERSIZE_PDF_MARKER = "% mock: oversize-pdf";
/**
 * …the padding draws thousands of tiny faint squares instead of being comments: painting a page spans
 * several frames, like a dense plot. They are tiny on purpose: large fills cost WebKit seconds of raster
 * per frame (about 1.6 gigapixels of overdraw per page with 300 pt squares) and starve the page.
 */
export const MOCK_HEAVY_PDF_MARKER = "% mock: pdf-heavy";
/** `% mock: pdf-pages=100` and `% mock: pdf-bytes=20000000` shape the mock PDF (see `mockPdf`). */
const PAGES_MARKER = /^% mock: pdf-pages=(\d+)\s*$/m;
const BYTES_MARKER = /^% mock: pdf-bytes=(\d+)\s*$/m;
/** `% mock: pdf-text=Some words` replaces the line each page draws (Latin-1 text, M5-02 search). */
const TEXT_MARKER = /^% mock: pdf-text=(.+?)\s*$/m;
/** …page 1 gets three links: to the last page (at most 3), to `MOCK_LINK_URL` and a `javascript:` one. */
export const MOCK_LINKS_MARKER = "% mock: pdf-links";
/** …the engine wrote no SyncTeX file: the Artifact has `hasSyncTex: false` (M5-04). */
export const MOCK_NO_SYNCTEX_MARKER = "% mock: no-synctex";
export const MOCK_LINK_URL = "https://example.com/report?lang=es&q=1#top";
/** Bounds of the shaped mock PDF, so a typo can't exhaust memory. */
const MAX_MOCK_PAGES = 2000;
const MAX_MOCK_BYTES = 64 * 1024 * 1024;
/** Over the viewer's limit (TRD §6, `MAX_PDF_BYTES`). */
const OVERSIZE_BYTE_LENGTH = 100 * 1024 * 1024 + 1;

export interface MockPdfShape {
  /** Number of pages (default 1). Pages after the first say "Page N". */
  pages?: number;
  /**
   * Approximate total size in bytes: each page's content stream is padded
   * with comment lines, so reading a page costs its share of the file, as in
   * a real PDF with images (default: no padding).
   */
  bytes?: number;
  /** The padding draws tiny faint squares (slow to paint, so renders can be canceled midway) instead of comments. */
  heavy?: boolean;
  /** Link annotations on page 1 (see `MOCK_LINKS_MARKER`). */
  links?: boolean;
}

/** `text` as a PDF string body in WinAnsiEncoding: Latin-1 characters as octal escapes, others dropped. */
function pdfString(text: string): string {
  let out = "";
  for (const ch of text.replace(/[()\\]/g, "")) {
    const c = ch.codePointAt(0) ?? 0;
    if (c >= 0x20 && c < 0x7f) out += ch;
    else if (c >= 0xa0 && c <= 0xff) out += `\\${c.toString(8).padStart(3, "0")}`;
  }
  return out;
}

/** Kids per node of the mock page tree (pdfTeX writes a balanced tree too). */
const TREE_FANOUT = 10;

/**
 * A well-formed PDF saying `text` (Helvetica, no embedded fonts, so PDF.js
 * needs its standard font data), with `shape.pages` pages padded to about
 * `shape.bytes`. Laid out like a pdfTeX PDF: each page's dictionary next to
 * its content, a balanced page tree with `/Count`s and the cross-reference
 * table at the end, so PDF.js reads only what the pages it opens need.
 * `globalThis.__LATEX_EDITOR_MOCK_PDF__` (bytes), set by an e2e test, replaces it.
 */
export function mockPdf(text: string, shape: MockPdfShape = {}): Uint8Array<ArrayBuffer> {
  const injected = (globalThis as { __LATEX_EDITOR_MOCK_PDF__?: Uint8Array<ArrayBuffer> }).__LATEX_EDITOR_MOCK_PDF__;
  if (injected) return injected;
  const pages = Math.min(MAX_MOCK_PAGES, Math.max(1, Math.trunc(shape.pages ?? 1)));
  const safe = pdfString(text);
  const linkTarget = Math.min(pages, 3);
  const linkLabels =
    shape.links && pages > 0
      ? `\nBT /F1 14 Tf 72 650 Td (Go to page ${linkTarget}) Tj ET\nBT /F1 14 Tf 72 620 Td (Open the report) Tj ET\nBT /F1 14 Tf 72 590 Td (Run a script) Tj ET`
      : "";
  const drawing = (i: number) =>
    `BT /F1 18 Tf 72 720 Td (${safe}) Tj ET${pages > 1 ? `\nBT /F1 36 Tf 72 400 Td (Page ${i + 1}) Tj ET` : ""}${i === 0 ? linkLabels : ""}`;
  const base = 400 + pages * 300;
  const padPerPage = shape.bytes ? Math.max(0, Math.floor((Math.min(shape.bytes, MAX_MOCK_BYTES) - base) / pages)) : 0;
  // Comments are read but draw nothing; the heavy padding fills 2 pt near-white squares (no ink).
  const LINE = shape.heavy ? "0.97 g 100 100 2 2 re f\n" : `%${"x".repeat(126)}\n`;
  const padding = LINE.repeat(Math.floor(padPerPage / LINE.length));

  // Object numbers: 1 catalog, 2 root of the page tree, 3 font, then a page
  // dictionary and its content per page, then the intermediate tree nodes.
  const pageRef = (i: number) => 4 + 2 * i;
  const groups = pages > TREE_FANOUT ? Math.ceil(pages / TREE_FANOUT) : 0;
  const groupRef = (g: number) => 4 + 2 * pages + g;
  const linkRef = (k: number) => 4 + 2 * pages + groups + k;
  const parentOf = (i: number) => (groups ? groupRef(Math.floor(i / TREE_FANOUT)) : 2);
  const refs = (from: number, to: number, ref: (i: number) => number) =>
    Array.from({ length: to - from }, (_, k) => `${ref(from + k)} 0 R`).join(" ");

  const encoder = new TextEncoder();
  const parts: Uint8Array[] = [];
  let length = 0;
  const offsets: number[] = [];
  const write = (s: string) => {
    const b = encoder.encode(s);
    parts.push(b);
    length += b.length;
  };
  const object = (n: number, body: string) => {
    offsets[n - 1] = length;
    write(`${n} 0 obj\n${body}\nendobj\n`);
  };
  write("%PDF-1.4\n");
  object(1, "<< /Type /Catalog /Pages 2 0 R >>");
  object(
    2,
    `<< /Type /Pages /Kids [${groups ? refs(0, groups, groupRef) : refs(0, pages, pageRef)}] /Count ${pages} >>`,
  );
  object(3, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>");
  for (let i = 0; i < pages; i++) {
    const annots = shape.links && i === 0 ? ` /Annots [${linkRef(0)} 0 R ${linkRef(1)} 0 R ${linkRef(2)} 0 R]` : "";
    object(
      pageRef(i),
      `<< /Type /Page /Parent ${parentOf(i)} 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents ${pageRef(i) + 1} 0 R${annots} >>`,
    );
    const content = `${padding}${shape.heavy ? "0 g\n" : ""}${drawing(i)}`;
    object(pageRef(i) + 1, `<< /Length ${encoder.encode(content).length} >>\nstream\n${content}\nendstream`);
  }
  for (let g = 0; g < groups; g++) {
    const last = Math.min(pages, (g + 1) * TREE_FANOUT);
    object(
      groupRef(g),
      `<< /Type /Pages /Parent 2 0 R /Kids [${refs(g * TREE_FANOUT, last, pageRef)}] /Count ${last - g * TREE_FANOUT} >>`,
    );
  }
  if (shape.links) {
    const link = (y: number, action: string) =>
      `<< /Type /Annot /Subtype /Link /Rect [70 ${y - 4} 300 ${y + 16}] /Border [0 0 0] ${action} >>`;
    object(linkRef(0), link(650, `/Dest [${pageRef(linkTarget - 1)} 0 R /XYZ 0 792 null]`));
    object(linkRef(1), link(620, `/A << /S /URI /URI (${MOCK_LINK_URL}) >>`));
    object(linkRef(2), link(590, "/A << /S /URI /URI (javascript:alert\\(1\\)) >>"));
  }
  const xref = length;
  let table = `xref\n0 ${offsets.length + 1}\n0000000000 65535 f \n`;
  for (const o of offsets) table += `${String(o).padStart(10, "0")} 00000 n \n`;
  write(`${table}trailer\n<< /Size ${offsets.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`);
  const out = new Uint8Array(length);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

/** `pdf` cut a few entries into its cross-reference table: no trailer, no `startxref`, no `%%EOF`. */
export function truncateInXref(pdf: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  const text = new TextDecoder("latin1").decode(pdf);
  const xref = text.lastIndexOf("\nxref\n") + 1;
  return pdf.slice(0, xref > 0 ? xref + 40 : Math.floor(pdf.length / 2));
}

/** The PDF a mock Build of a Main Document with `source` as its text produces (see the markers above). */
export function mockBuildPdf(main: string, source: string | undefined): Uint8Array<ArrayBuffer> {
  const text = source ?? "";
  if (text.includes(MOCK_CORRUPT_PDF_MARKER)) return new TextEncoder().encode("%PDF-1.4\nnot really a PDF\n%%EOF\n");
  const pages = Number(PAGES_MARKER.exec(text)?.[1] ?? 1);
  const bytes = Number(BYTES_MARKER.exec(text)?.[1] ?? 0);
  const words = TEXT_MARKER.exec(text)?.[1] ?? main;
  const pdf = mockPdf(words, {
    pages,
    bytes,
    heavy: text.includes(MOCK_HEAVY_PDF_MARKER),
    links: text.includes(MOCK_LINKS_MARKER),
  });
  return text.includes(MOCK_TRUNCATED_PDF_MARKER) ? truncateInXref(pdf) : pdf;
}

/** Set by e2e tests to observe the ranges read and the verdicts acked. */
const probe = () => {
  const g = globalThis as { __LATEX_EDITOR_MOCK_READS__?: [number, number][]; __LATEX_EDITOR_MOCK_ACKS__?: string[] };
  return { reads: g.__LATEX_EDITOR_MOCK_READS__, acks: g.__LATEX_EDITOR_MOCK_ACKS__ };
};

/**
 * A mock Artifact with what the backend keeps beside its row: its bytes and
 * its manifest (the text of every Project file when it was built, M5-03).
 */
export type MockArtifact = Artifact & {
  projectId: string;
  bytes: Uint8Array<ArrayBuffer>;
  manifest: ReadonlyMap<string, string>;
};

export interface MockArtifactHost {
  /** The open Project, if any. */
  open(): string | null;
  generation(): number;
  emit(event: string, env: EventEnvelope<unknown>): void;
  /** The text of a Project file. */
  text(path: string): string | undefined;
  /** Every Project file with its text (what a Build compiles). */
  files(): Iterable<[string, string]>;
  /** The Project's active Main Document. */
  mainDocument(projectId: string): string | null;
  /** The viewer rejected the candidate of `buildId`: the Build reads as failed. */
  rejected(buildId: string): void;
}

const err = (code: AppError["code"], messageKey: string): AppError => ({ code, messageKey, retryable: false });

export function createMockArtifacts(host: MockArtifactHost) {
  const all = new Map<string, MockArtifact>();
  /** `${projectId}\n${mainDocument}` → artifact id. */
  const lastGood = new Map<string, string>();
  const candidates = new Map<string, string>();
  const sequences = new Map<string, { generation: number; next: number }>();
  let counter = 0;
  const key = (projectId: string, main: string) => `${projectId}\n${main}`;
  /** Stale like the backend: some Project file differs from what the Build compiled (disk only). */
  const isStale = (a: MockArtifact) => {
    if (host.open() !== a.projectId) return a.stale;
    const now = new Map(host.files());
    if (now.size !== a.manifest.size) return true;
    for (const [path, text] of now) if (a.manifest.get(path) !== text) return true;
    return false;
  };
  const dto = (m: MockArtifact): Artifact => {
    const { projectId: _p, bytes: _b, manifest: _m, ...a } = m;
    return { ...a, stale: isStale(m) };
  };

  const emit = (event: string, a: MockArtifact) => {
    const projectId = host.open();
    if (projectId !== a.projectId) return;
    const generation = host.generation();
    const s = sequences.get(event);
    const seq = s && s.generation === generation ? s : { generation, next: 0 };
    sequences.set(event, { generation, next: seq.next + 1 });
    host.emit(event, {
      projectId,
      workspaceGeneration: generation,
      sequence: seq.next,
      emittedAt: "2026-12-06T10:00:00Z",
      payload: dto(a),
    });
  };
  const status = (projectId: string, main: string | null): ArtifactStatus => {
    if (!main) return { mainDocument: null, lastGood: null, candidate: null };
    const of = (m: Map<string, string>) => {
      const a = all.get(m.get(key(projectId, main)) ?? "");
      return a ? dto(a) : null;
    };
    return { mainDocument: main, lastGood: of(lastGood), candidate: of(candidates) };
  };
  const needOpen = (projectId: string) => {
    if (host.open() !== projectId) throw err("PROJECT_BUSY", "error.projectNotOpen");
  };
  /** Un-acked candidates are discarded, never promoted (the Workspace closed). */
  const discard = (projectId: string) => {
    for (const [k, id] of [...candidates]) {
      if (k.startsWith(`${projectId}\n`)) {
        candidates.delete(k);
        all.delete(id);
      }
    }
  };

  const handlers: Pick<
    Handlers,
    "artifact_status" | "artifact_get" | "artifact_read_pdf" | "artifact_ack" | "artifact_export"
  > = {
    artifact_status: ({ input }) => {
      needOpen(input.projectId);
      return status(input.projectId, input.mainDocument ?? host.mainDocument(input.projectId));
    },
    artifact_get: ({ input }) => {
      needOpen(input.projectId);
      const a = all.get(input.artifactId);
      if (!a || a.projectId !== input.projectId) throw err("NOT_FOUND", "artifact.notFound");
      return dto(a);
    },
    artifact_read_pdf: ({ input }) => {
      needOpen(input.projectId);
      const a = all.get(input.artifactId);
      if (!a || a.projectId !== input.projectId) throw err("NOT_FOUND", "artifact.notFound");
      const end = Math.min(input.end, a.bytes.length);
      if (input.begin >= end) throw err("INVALID_ARGUMENT", "error.invalidArgument");
      probe().reads?.push([input.begin, end]);
      // A copy: an ArrayBuffer of exactly the range, as Tauri's binary response.
      return a.bytes.slice(input.begin, end).buffer;
    },
    artifact_ack: ({ input }) => {
      needOpen(input.projectId);
      const a = all.get(input.artifactId);
      if (!a || a.projectId !== input.projectId) throw err("NOT_FOUND", "artifact.notFound");
      const k = key(a.projectId, a.mainDocument);
      if (candidates.get(k) !== a.id) throw err("CONFLICT", "artifact.notCandidate");
      probe().acks?.push(input.verdict);
      candidates.delete(k);
      if (input.verdict === "valid") {
        a.viewerValidated = true;
        lastGood.set(k, a.id);
        emit(READY, a);
      } else {
        all.delete(a.id);
        host.rejected(a.buildId);
      }
      return status(a.projectId, a.mainDocument);
    },
    // M5-02: the "native save dialog" answers `__LATEX_EDITOR_MOCK_EXPORT__`
    // (a path, or null for Cancel); by default the Project Folder.
    artifact_export: ({ input }) => {
      needOpen(input.projectId);
      const a = all.get(input.artifactId);
      if (!a || a.projectId !== input.projectId) throw err("NOT_FOUND", "artifact.notFound");
      if (lastGood.get(key(a.projectId, a.mainDocument)) !== a.id) throw err("CONFLICT", "artifact.notLastGood");
      const g = globalThis as {
        __LATEX_EDITOR_MOCK_EXPORT__?: string | null;
        __LATEX_EDITOR_MOCK_EXPORTS__?: { artifactId: string; suggested: string }[];
      };
      const stem = a.mainDocument.slice(a.mainDocument.lastIndexOf("/") + 1).replace(/\.tex$/i, "");
      g.__LATEX_EDITOR_MOCK_EXPORTS__?.push({ artifactId: a.id, suggested: `${stem}.pdf` });
      const chosen =
        g.__LATEX_EDITOR_MOCK_EXPORT__ === undefined ? `/Users/demo/Demo/${stem}.pdf` : g.__LATEX_EDITOR_MOCK_EXPORT__;
      return chosen === null ? null : { path: chosen };
    },
  };

  return {
    handlers,
    /** A mock Build of `main` succeeded: its candidate supersedes any un-acked one of that Main Document. */
    published(buildId: string, main: string) {
      const projectId = host.open();
      if (!projectId) return;
      const source = host.text(main);
      const bytes = mockBuildPdf(main, source);
      const a: MockArtifact = {
        id: `00000000-0000-4000-a000-${String(++counter).padStart(12, "0")}`,
        buildId,
        mainDocument: main,
        byteLength: source?.includes(MOCK_OVERSIZE_PDF_MARKER) ? OVERSIZE_BYTE_LENGTH : bytes.length,
        hasSyncTex: !source?.includes(MOCK_NO_SYNCTEX_MARKER),
        viewerValidated: false,
        stale: false,
        builtAt: "2026-12-06T10:00:00Z",
        projectId,
        bytes,
        manifest: new Map(host.files()),
      };
      const k = key(projectId, main);
      const old = candidates.get(k);
      if (old) all.delete(old);
      all.set(a.id, a);
      candidates.set(k, a.id);
      emit(CANDIDATE, a);
    },
    /** The Workspace of `projectId` closed or another Project opened. */
    closed: discard,
    /** An Artifact of `projectId` (candidate or Last Good), for the SyncTeX mock. */
    find(projectId: string, artifactId: string): MockArtifact | undefined {
      const a = all.get(artifactId);
      return a?.projectId === projectId ? a : undefined;
    },
  };
}
