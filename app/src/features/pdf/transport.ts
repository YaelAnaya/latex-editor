// Ranged reads behind PDF.js's `PDFDataRangeTransport` (TRD §6, M5-01): each
// range PDF.js asks for is answered from `artifact_read_pdf` calls, at most
// `maxInFlight` at once (the rest wait in order), never reading the same bytes
// twice while a read covering them is still pending, and never reading
// outside what was asked. PDF.js already asks for whole chunks only once;
// this layer bounds the IPC and makes overlapping asks share one read.

export interface RangeLoaderOptions {
  /** Reads bytes `begin..end` (`end` exclusive): one IPC call. */
  read(begin: number, end: number): Promise<Uint8Array>;
  /** Reads allowed in flight at once. */
  maxInFlight: number;
  /** Largest single read; a longer gap is split (the backend caps one call at 16 MiB). */
  maxRead: number;
}

export interface RangeLoader {
  /**
   * Bytes `begin..end`. Parts already being read are shared; only the gaps
   * become new reads. Rejects when any read fails: from then on every
   * request rejects with that error (the document can't be trusted to load).
   */
  request(begin: number, end: number): Promise<Uint8Array>;
  /** The document was released: queued reads are never issued and their requests reject. */
  abort(): void;
}

/** The loader was aborted (the document was released): not a read error. */
export class RangeAbortedError extends Error {
  override name = "RangeAbortedError";
}

interface PendingRead {
  begin: number;
  end: number;
  bytes: Promise<Uint8Array>;
}

export function createRangeLoader({ read, maxInFlight, maxRead }: RangeLoaderOptions): RangeLoader {
  /** Reads queued or in flight, sorted by `begin`, never overlapping. */
  let pending: PendingRead[] = [];
  const waiting: (() => void)[] = [];
  let running = 0;
  let failure: { error: unknown } | null = null;
  let aborted = false;

  const acquire = () =>
    new Promise<void>((resolve) => {
      if (running < maxInFlight) {
        running += 1;
        resolve();
      } else {
        waiting.push(() => {
          running += 1;
          resolve();
        });
      }
    });
  const releaseSlot = () => {
    running -= 1;
    waiting.shift()?.();
  };

  const issue = (begin: number, end: number): PendingRead => {
    const bytes = (async () => {
      await acquire();
      try {
        if (aborted) throw new RangeAbortedError("PDF released");
        if (failure) throw failure.error;
        const got = await read(begin, end);
        if (got.length !== end - begin) {
          throw new Error(`PDF read ${begin}..${end} returned ${got.length} bytes`);
        }
        return got;
      } catch (e) {
        if (!aborted) failure ??= { error: e };
        throw e;
      } finally {
        releaseSlot();
      }
    })();
    const r: PendingRead = { begin, end, bytes };
    const at = pending.findIndex((p) => p.begin > begin);
    pending.splice(at < 0 ? pending.length : at, 0, r);
    const drop = () => {
      pending = pending.filter((p) => p !== r);
    };
    bytes.then(drop, drop);
    return r;
  };

  /** New reads for the gap `begin..end`, at most `maxRead` each. */
  const gap = (begin: number, end: number) => {
    const out: PendingRead[] = [];
    for (let at = begin; at < end; at += maxRead) out.push(issue(at, Math.min(end, at + maxRead)));
    return out;
  };

  return {
    request(begin, end) {
      if (aborted) return Promise.reject(new RangeAbortedError("PDF released"));
      if (failure) return Promise.reject(failure.error);
      if (!(end > begin)) return Promise.resolve(new Uint8Array());
      const pieces: { begin: number; end: number; from: PendingRead }[] = [];
      const take = (from: PendingRead, b: number, e: number) => pieces.push({ begin: b, end: e, from });
      let at = begin;
      for (const r of [...pending]) {
        if (r.end <= at) continue;
        if (r.begin >= end) break;
        if (r.begin > at) for (const g of gap(at, r.begin)) take(g, g.begin, g.end);
        const stop = Math.min(end, r.end);
        take(r, Math.max(at, r.begin), stop);
        at = stop;
      }
      if (at < end) for (const g of gap(at, end)) take(g, g.begin, g.end);
      return Promise.all(
        pieces.map((p) => p.from.bytes.then((b) => b.subarray(p.begin - p.from.begin, p.end - p.from.begin))),
      ).then((parts) => {
        if (parts.length === 1 && parts[0]) return parts[0];
        const out = new Uint8Array(end - begin);
        let o = 0;
        for (const part of parts) {
          out.set(part, o);
          o += part.length;
        }
        return out;
      });
    },
    abort() {
      aborted = true;
      // Queued reads start, see `aborted` and reject without calling the backend.
      for (const next of waiting.splice(0)) next();
    },
  };
}
