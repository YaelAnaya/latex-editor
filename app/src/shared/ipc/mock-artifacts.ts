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

/**
 * A small well-formed one-page PDF saying `text` (Helvetica, no embedded fonts).
 * `globalThis.__LATEX_EDITOR_MOCK_PDF__` (bytes), set by an e2e test, replaces it.
 */
export function mockPdf(text: string): Uint8Array<ArrayBuffer> {
  const injected = (globalThis as { __LATEX_EDITOR_MOCK_PDF__?: Uint8Array<ArrayBuffer> }).__LATEX_EDITOR_MOCK_PDF__;
  if (injected) return injected;
  const safe = text.replace(/[()\\]/g, "");
  const content = `BT /F1 18 Tf 72 720 Td (${safe}) Tj ET`;
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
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
  const dto = ({ projectId: _p, bytes: _b, manifest: _m, ...a }: MockArtifact): Artifact => ({ ...a });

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

  const handlers: Pick<Handlers, "artifact_status" | "artifact_get" | "artifact_read_pdf" | "artifact_ack"> = {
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
  };

  return {
    handlers,
    /** A mock Build of `main` succeeded: its candidate supersedes any un-acked one of that Main Document. */
    published(buildId: string, main: string) {
      const projectId = host.open();
      if (!projectId) return;
      const corrupt = host.text(main)?.includes(MOCK_CORRUPT_PDF_MARKER) ?? false;
      const bytes = corrupt ? new TextEncoder().encode("%PDF-1.4\nnot really a PDF\n%%EOF\n") : mockPdf(main);
      const a: MockArtifact = {
        id: `00000000-0000-4000-a000-${String(++counter).padStart(12, "0")}`,
        buildId,
        mainDocument: main,
        byteLength: bytes.length,
        hasSyncTex: true,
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
