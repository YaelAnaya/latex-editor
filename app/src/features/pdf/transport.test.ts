import { describe, expect, it } from "vitest";
import { createRangeLoader, RangeAbortedError } from "./transport";

const FILE = Uint8Array.from({ length: 1000 }, (_, i) => i % 251);

/** A backend whose reads finish only when the test says so. */
function backend() {
  const reads: [number, number][] = [];
  const open: { begin: number; end: number; done: () => void; fail: (e: unknown) => void }[] = [];
  let inFlight = 0;
  let maxInFlight = 0;
  const read = (begin: number, end: number) =>
    new Promise<Uint8Array>((resolve, reject) => {
      reads.push([begin, end]);
      inFlight += 1;
      maxInFlight = Math.max(maxInFlight, inFlight);
      open.push({
        begin,
        end,
        done: () => {
          inFlight -= 1;
          resolve(FILE.slice(begin, end));
        },
        fail: (e) => {
          inFlight -= 1;
          reject(e);
        },
      });
    });
  const settle = async () => {
    await new Promise((r) => setTimeout(r, 0));
  };
  /** Finishes every read issued so far (and those they unblock), in order. */
  const drain = async () => {
    for (let i = 0; i < 100; i++) {
      await settle();
      const next = open.shift();
      if (!next) return;
      next.done();
    }
  };
  return { read, reads, open, drain, settle, max: () => maxInFlight };
}

describe("ranged transport over artifact_read_pdf", () => {
  it("answers exactly the bytes asked for", async () => {
    const b = backend();
    const loader = createRangeLoader({ read: b.read, maxInFlight: 4, maxRead: 1000 });
    const got = loader.request(100, 300);
    await b.drain();
    expect(await got).toEqual(FILE.slice(100, 300));
    expect(b.reads).toEqual([[100, 300]]);
  });

  it("de-duplicates overlapping ranges: shared parts are read once, only the gaps are new reads", async () => {
    const b = backend();
    const loader = createRangeLoader({ read: b.read, maxInFlight: 4, maxRead: 1000 });
    const first = loader.request(0, 200);
    const inside = loader.request(50, 150); // fully inside a pending read
    const overlap = loader.request(150, 400); // half pending, half new
    const same = loader.request(0, 200); // the same range again
    await b.drain();
    expect(b.reads).toEqual([
      [0, 200],
      [200, 400],
    ]);
    expect(await first).toEqual(FILE.slice(0, 200));
    expect(await inside).toEqual(FILE.slice(50, 150));
    expect(await overlap).toEqual(FILE.slice(150, 400));
    expect(await same).toEqual(FILE.slice(0, 200));
    // Every read lies inside a range that was asked for.
    for (const [rb, re] of b.reads)
      expect(
        [
          [0, 200],
          [150, 400],
        ].some(([ab = 0, ae = 0]) => ab <= rb && re <= ae),
      ).toBe(true);
  });

  it("a range asked again after its read finished is read again (PDF.js keeps the data, not us)", async () => {
    const b = backend();
    const loader = createRangeLoader({ read: b.read, maxInFlight: 4, maxRead: 1000 });
    const one = loader.request(0, 100);
    await b.drain();
    await one;
    const two = loader.request(0, 100);
    await b.drain();
    await two;
    expect(b.reads).toEqual([
      [0, 100],
      [0, 100],
    ]);
  });

  it("caps the reads in flight; the rest wait in order", async () => {
    const b = backend();
    const loader = createRangeLoader({ read: b.read, maxInFlight: 2, maxRead: 1000 });
    const asked = [0, 100, 200, 300, 400, 500].map((at) => loader.request(at, at + 100));
    await b.settle();
    expect(b.reads).toEqual([
      [0, 100],
      [100, 200],
    ]);
    await b.drain();
    await Promise.all(asked);
    expect(b.max()).toBe(2);
    expect(b.reads.map(([s]) => s)).toEqual([0, 100, 200, 300, 400, 500]);
  });

  it("splits a long range into reads of at most maxRead", async () => {
    const b = backend();
    const loader = createRangeLoader({ read: b.read, maxInFlight: 4, maxRead: 256 });
    const got = loader.request(0, 1000);
    await b.drain();
    expect(await got).toEqual(FILE);
    expect(b.reads).toEqual([
      [0, 256],
      [256, 512],
      [512, 768],
      [768, 1000],
    ]);
  });

  it("a failed read rejects its requests and every later one: an error, never a hang", async () => {
    const b = backend();
    const loader = createRangeLoader({ read: b.read, maxInFlight: 1, maxRead: 1000 });
    const failing = loader.request(0, 100);
    const queued = loader.request(100, 200);
    await b.settle();
    b.open.shift()?.fail({ code: "IO_ERROR" });
    await expect(failing).rejects.toEqual({ code: "IO_ERROR" });
    await expect(queued).rejects.toEqual({ code: "IO_ERROR" });
    await expect(loader.request(300, 400)).rejects.toEqual({ code: "IO_ERROR" });
    // The queued read never reached the backend.
    expect(b.reads).toEqual([[0, 100]]);
  });

  it("a short answer is an error (it would corrupt PDF.js's chunks)", async () => {
    const loader = createRangeLoader({
      read: async () => new Uint8Array(10),
      maxInFlight: 1,
      maxRead: 1000,
    });
    await expect(loader.request(0, 100)).rejects.toThrow(/returned 10 bytes/);
  });

  it("abort: queued reads are never issued and their requests reject", async () => {
    const b = backend();
    const loader = createRangeLoader({ read: b.read, maxInFlight: 1, maxRead: 1000 });
    const running = loader.request(0, 100);
    const queued = loader.request(100, 200);
    await b.settle();
    loader.abort();
    await expect(queued).rejects.toBeInstanceOf(RangeAbortedError);
    await expect(loader.request(0, 10)).rejects.toBeInstanceOf(RangeAbortedError);
    b.open.shift()?.done();
    await running;
    expect(b.reads).toEqual([[0, 100]]);
  });
});
