import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ViewerPosition } from "@/shared/ipc";
import {
  createViewerStateWriter,
  MAX_KEY_BYTES,
  MAX_VIEWERS,
  VIEWER_STATE_DELAY,
  type Viewers,
  validPosition,
} from "./viewerState";

// M5-02: the viewer state per Main Document is written with a debounce while
// the user scrolls or zooms, and flushed when the Workspace closes.

const at = (page: number, offset = 0, zoom: ViewerPosition["zoom"] = "fitWidth"): ViewerPosition => ({
  page,
  offset,
  zoom,
});

describe("viewer state writer", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("coalesces updates into one write once they settle", async () => {
    const writes: Viewers[] = [];
    const w = createViewerStateWriter({ write: async (v) => void writes.push(v) });
    w.update("main.tex", at(1));
    vi.advanceTimersByTime(VIEWER_STATE_DELAY / 2);
    w.update("main.tex", at(2, 0.25));
    w.update("main.tex", at(3, 0.4, 1.5));
    vi.advanceTimersByTime(VIEWER_STATE_DELAY - 1);
    expect(writes).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(writes).toEqual([{ "main.tex": at(3, 0.4, 1.5) }]);
    // Nothing new: no write.
    w.update("main.tex", at(3, 0.4, 1.5));
    await vi.advanceTimersByTimeAsync(VIEWER_STATE_DELAY * 2);
    expect(writes).toHaveLength(1);
  });

  it("flush on close writes what is pending at once, and only then", async () => {
    const writes: Viewers[] = [];
    const w = createViewerStateWriter({ write: async (v) => void writes.push(v) });
    await w.flush();
    expect(writes).toEqual([]);
    w.load({ "otro.tex": at(2, 0.5, "fitPage") });
    w.update("main.tex", at(4, 0.1, 2));
    expect(w.pending).toBe(true);
    await w.flush();
    // The whole map: each Main Document keeps its own entry.
    expect(writes).toEqual([{ "otro.tex": at(2, 0.5, "fitPage"), "main.tex": at(4, 0.1, 2) }]);
    expect(w.pending).toBe(false);
    await vi.advanceTimersByTimeAsync(VIEWER_STATE_DELAY * 2);
    expect(writes).toHaveLength(1);
  });

  it("reset (another Project) drops what is pending; a failed write never throws", async () => {
    const write = vi.fn(async () => {
      throw new Error("PROJECT_BUSY");
    });
    const w = createViewerStateWriter({ write });
    w.update("main.tex", at(2));
    w.reset();
    await vi.advanceTimersByTimeAsync(VIEWER_STATE_DELAY * 2);
    expect(write).not.toHaveBeenCalled();
    w.update("main.tex", at(2));
    await expect(w.flush()).resolves.toBeUndefined();
    expect(write).toHaveBeenCalledTimes(1);
  });

  it("a failed load is read again before the first write, so other Main Documents keep their place", async () => {
    const writes: Viewers[] = [];
    let reads = 0;
    let readable = false;
    const w = createViewerStateWriter({
      write: async (v) => void writes.push(v),
      read: async () => {
        reads += 1;
        if (!readable) throw new Error("IO_ERROR");
        return { "otro.tex": at(4, 0.5, "fitPage"), "main.tex": at(1) };
      },
    });
    w.loadFailed({});
    w.update("main.tex", at(2, 0.25));
    await w.flush();
    // Still unreadable: nothing is written (a put would replace the stored map with one entry).
    expect(writes).toEqual([]);
    expect(w.pending).toBe(true);
    readable = true;
    await w.flush();
    expect(reads).toBe(2);
    expect(writes).toEqual([{ "otro.tex": at(4, 0.5, "fitPage"), "main.tex": at(2, 0.25) }]);
    // Read once: later writes don't read again.
    w.update("main.tex", at(3));
    await w.flush();
    expect(reads).toBe(2);
  });

  it(`a Main Document whose path is over ${MAX_KEY_BYTES} bytes is not remembered (the backend would refuse the map)`, async () => {
    const writes: Viewers[] = [];
    const w = createViewerStateWriter({ write: async (v) => void writes.push(v) });
    w.update(`${"ñ".repeat(MAX_KEY_BYTES / 2)}.tex`, at(2));
    w.update(`${"a".repeat(MAX_KEY_BYTES - 4)}.tex`, at(3));
    await w.flush();
    expect(Object.keys(writes[0] ?? {})).toEqual([`${"a".repeat(MAX_KEY_BYTES - 4)}.tex`]);
  });

  it(`keeps at most ${MAX_VIEWERS} Main Documents, dropping the least recently viewed`, () => {
    const w = createViewerStateWriter({ write: async () => {} });
    for (let i = 0; i < MAX_VIEWERS + 5; i++) w.update(`d${i}.tex`, at(1));
    w.update("d10.tex", at(2));
    const keys = Object.keys(w.viewers);
    expect(keys).toHaveLength(MAX_VIEWERS);
    expect(keys).not.toContain("d0.tex");
    expect(keys.at(-1)).toBe("d10.tex");
  });
});

describe("stored entries", () => {
  it("are used only when valid; zoom is clamped, offset kept in 0..1", () => {
    expect(validPosition({ page: 3, offset: 0.4, zoom: 1.5 })).toEqual(at(3, 0.4, 1.5));
    expect(validPosition({ page: 3, offset: 0.4, zoom: "fitPage" })).toEqual(at(3, 0.4, "fitPage"));
    expect(validPosition({ page: 1, offset: 2, zoom: 9 })).toEqual(at(1, 1, 4));
    for (const bad of [
      null,
      {},
      { page: 0, offset: 0, zoom: 1 },
      { page: 1.5, offset: 0, zoom: 1 },
      { page: 1, offset: Number.NaN, zoom: 1 },
      { page: 1, offset: 0, zoom: "fit" },
      { page: 1, offset: 0, zoom: Number.POSITIVE_INFINITY },
    ]) {
      expect(validPosition(bad), JSON.stringify(bad)).toBeNull();
    }
  });
});
