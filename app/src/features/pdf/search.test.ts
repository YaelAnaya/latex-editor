import { describe, expect, it } from "vitest";
import { itemRanges, paintHighlights } from "./pageLayers";
import {
  MAX_MATCHES,
  matchPage,
  normalizeQuery,
  normalizeText,
  type PreparedPage,
  preparePage,
  runSearch,
  SearchToken,
} from "./search";

// M5-02 (owner decision D1): our own search over the text content. The
// folding (NFKC ligatures, diacritics, case, whitespace), the mapping of a
// match back to the text layer's items, and the cancellation token.

describe("search normalizer", () => {
  it("folds case, diacritics and compatibility forms (ligatures, full width), and collapses whitespace", () => {
    expect(normalizeText("Canción").text).toBe("cancion");
    // A decomposed accent (e + combining acute) folds the same way.
    expect(normalizeText("cancé").text).toBe("cance");
    expect(normalizeText("PINGÜINO año").text).toBe("pinguino ano");
    // pdfTeX's "fi" and "ff" ligature glyphs.
    expect(normalizeText("we deﬁne the eﬀect").text).toBe("we define the effect");
    expect(normalizeText("Ｍｅｔｈｏｄ").text).toBe("method");
    expect(normalizeText("  a \n\t b  ").text).toBe("a b ");
    expect(normalizeQuery("  Motivación  ")).toBe("motivacion");
    // A soft hyphen (format character) is dropped.
    expect(normalizeText("hy­phen").text).toBe("hyphen");
  });

  it("maps every folded character back to the raw index it came from", () => {
    const { text, map } = normalizeText("xﬁé");
    expect(text).toBe("xfie");
    // "fi" both come from the ligature at 1; "e" from the é at 2.
    expect(map).toEqual([0, 1, 1, 2]);
  });
});

describe("matching", () => {
  it("finds case- and diacritic-insensitive matches, located by text item and offset", () => {
    const page = preparePage([{ str: "Acentos: " }, { str: "Canción", hasEOL: true }, { str: "y cancion." }]);
    const ms = matchPage(0, page, normalizeQuery("canción"));
    expect(ms).toEqual([
      { page: 0, begin: { item: 1, offset: 0 }, end: { item: 1, offset: 7 } },
      { page: 0, begin: { item: 2, offset: 2 }, end: { item: 2, offset: 9 } },
    ]);
  });

  it("a match across items and an end of line spans them", () => {
    const page = preparePage([{ str: "Moti" }, { type: "beginMarkedContent" } as never, { str: "vation of" }]);
    expect(matchPage(0, page, normalizeQuery("motivation"))).toEqual([
      { page: 0, begin: { item: 0, offset: 0 }, end: { item: 1, offset: 6 } },
    ]);
    const lines = preparePage([{ str: "the last", hasEOL: true }, { str: "line" }]);
    expect(matchPage(0, lines, normalizeQuery("last line"))).toEqual([
      { page: 0, begin: { item: 0, offset: 4 }, end: { item: 1, offset: 4 } },
    ]);
  });

  it("a ligature in the PDF text matches the letters (and covers the whole glyph)", () => {
    const page = preparePage([{ str: "we deﬁne" }]);
    expect(matchPage(0, page, normalizeQuery("define"))).toEqual([
      { page: 0, begin: { item: 0, offset: 3 }, end: { item: 0, offset: 8 } },
    ]);
    // Half a ligature still highlights the glyph it is in.
    expect(matchPage(0, page, normalizeQuery("def"))).toEqual([
      { page: 0, begin: { item: 0, offset: 3 }, end: { item: 0, offset: 6 } },
    ]);
  });

  it("a character outside the BMP is highlighted whole", () => {
    const page = preparePage([{ str: "a 𝐱 b" }]);
    expect(matchPage(0, page, normalizeQuery("x"))).toEqual([
      { page: 0, begin: { item: 0, offset: 2 }, end: { item: 0, offset: 4 } },
    ]);
  });

  it("no query, no matches; matches don't overlap", () => {
    const page = preparePage([{ str: "aaaa" }]);
    expect(matchPage(0, page, "")).toEqual([]);
    expect(matchPage(0, page, "aa")).toHaveLength(2);
  });
});

describe("runSearch", () => {
  const pages = (texts: string[]): PreparedPage[] => texts.map((t) => preparePage([{ str: t }]));

  it("searches page by page and reports progress", async () => {
    const all = pages(["alpha", "beta", "alpha beta alpha"]);
    const seen: [number, number][] = [];
    const run = await runSearch({
      pageCount: 3,
      query: "ALPHA",
      token: new SearchToken(),
      prepare: async (i) => all[i] as PreparedPage,
      onProgress: (r, done) => seen.push([done, r.matches.length]),
    });
    expect(run?.matches.map((m) => m.page)).toEqual([0, 2, 2]);
    expect(run?.capped).toBe(false);
    expect(seen).toEqual([
      [1, 1],
      [2, 1],
      [3, 3],
    ]);
  });

  it("a canceled token stops between pages and resolves null (no partial result)", async () => {
    const token = new SearchToken();
    const read: number[] = [];
    const run = runSearch({
      pageCount: 100,
      query: "a",
      token,
      prepare: async (i) => {
        read.push(i);
        if (i === 2) token.cancel();
        return preparePage([{ str: "a" }]);
      },
    });
    expect(await run).toBeNull();
    expect(read).toEqual([0, 1, 2]);
  });

  it("a token canceled after a page (a new query, the bar closed) reads no further page", async () => {
    const token = new SearchToken();
    const read: number[] = [];
    const run = await runSearch({
      pageCount: 100,
      query: "a",
      token,
      prepare: async (i) => {
        read.push(i);
        return preparePage([{ str: "a" }]);
      },
      onProgress: (_r, done) => {
        if (done === 2) token.cancel();
      },
    });
    expect(run).toBeNull();
    expect(read).toEqual([0, 1]);
  });

  it("counts at most 1000 matches and says there are more", async () => {
    const run = await runSearch({
      pageCount: 5,
      query: "x",
      token: new SearchToken(),
      prepare: async () => preparePage([{ str: "x ".repeat(400) }]),
    });
    expect(run?.matches).toHaveLength(MAX_MATCHES);
    expect(run?.capped).toBe(true);
    // Exactly 1000 is not "1000+".
    const exact = await runSearch({
      pageCount: 5,
      query: "x",
      token: new SearchToken(),
      prepare: async () => preparePage([{ str: "x ".repeat(200) }]),
    });
    expect(exact?.matches).toHaveLength(1000);
    expect(exact?.capped).toBe(false);
  });

  it("a page whose text can't be read is skipped", async () => {
    const run = await runSearch({
      pageCount: 2,
      query: "b",
      token: new SearchToken(),
      prepare: async (i) => {
        if (i === 0) throw new Error("read failed");
        return preparePage([{ str: "b" }]);
      },
    });
    expect(run?.matches.map((m) => m.page)).toEqual([1]);
  });
});

describe("highlights in the text layer", () => {
  it("wraps the matched parts of each item and gives back the plain text of items no longer matched", () => {
    const texts = ["Moti", "vation", "other"];
    const divs = texts.map((t) => {
      const d = document.createElement("span");
      d.textContent = t;
      return d;
    });
    const ranges = itemRanges({ item: 0, offset: 2 }, { item: 1, offset: 3 }, [4, 6, 5], true);
    expect(ranges).toEqual([
      { item: 0, start: 2, end: 4, selected: true },
      { item: 1, start: 0, end: 3, selected: true },
    ]);
    let on = paintHighlights(divs, texts, ranges, new Set());
    expect(divs[0]?.innerHTML).toBe('Mo<span class="highlight appended selected">ti</span>');
    expect(divs[1]?.innerHTML).toBe('<span class="highlight appended selected">vat</span>ion');
    expect(divs[2]?.innerHTML).toBe("other");
    on = paintHighlights(divs, texts, [{ item: 2, start: 0, end: 5, selected: false }], on);
    expect(divs[0]?.innerHTML).toBe("Moti");
    expect(divs[1]?.innerHTML).toBe("vation");
    expect(divs[2]?.innerHTML).toBe('<span class="highlight appended">other</span>');
    expect([...on]).toEqual([2]);
  });
});
