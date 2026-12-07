// Text search of the PDF viewer (M5-02, owner decision D1: our own search over
// `page.getTextContent()`, not PDF.js's `PDFFindController`). Plain text only
// (no regex, no whole word), case-insensitive, diacritic-insensitive and
// NFKC-folded so ligatures match their letters ("ﬁ" is "fi"), with runs of
// whitespace as one space. Each match is located by text item and offset, the
// same indexing as the text layer's spans (`TextLayer.textDivs`), so it can be
// highlighted there. Pages are searched one after another and a token checked
// between pages cancels the search (a new query, closing the search, another
// document).

/** What the search reads of a text content item (PDF.js `TextItem`; marked-content items have no `str`). */
export interface TextItemLike {
  str?: string;
  hasEOL?: boolean;
}

/** At most this many matches are counted ("1000+"). */
export const MAX_MATCHES = 1000;

const MARK = /\p{M}|\p{Cf}/u;
const SPACE = /\s/u;

/**
 * Folds one character for matching: compatibility decomposition (ligatures,
 * full-width forms, precomposed accents split), lower case, without combining
 * marks or format characters. May return several characters or none.
 */
function fold(ch: string): string {
  let out = "";
  for (const c of ch.normalize("NFKD").toLowerCase().normalize("NFKD")) {
    if (!MARK.test(c)) out += c;
  }
  return out;
}

/** `s` folded for matching, and for each character of the result the index in `s` it came from. */
export function normalizeText(s: string): { text: string; map: number[] } {
  let text = "";
  const map: number[] = [];
  let space = true; // drops leading whitespace and collapses runs
  let i = 0;
  for (const ch of s) {
    if (SPACE.test(ch)) {
      if (!space) {
        text += " ";
        map.push(i);
        space = true;
      }
    } else {
      for (const c of fold(ch)) {
        if (SPACE.test(c)) {
          if (space) continue;
          text += " ";
          space = true;
        } else {
          text += c;
          space = false;
        }
        map.push(i);
      }
    }
    i += ch.length;
  }
  return { text, map };
}

/** The query as matched: folded like the page text, without leading or trailing spaces. */
export function normalizeQuery(q: string): string {
  return normalizeText(q).text.trimEnd();
}

/** One page's text, folded once and kept for every later query. */
export interface PreparedPage {
  text: string;
  /** Folded index → index in the raw text. */
  map: number[];
  /** Raw index where each item starts (the raw text is the items joined, a space after an end of line). */
  starts: number[];
  /** Length of each item's own string. */
  lengths: number[];
  /** The raw text (the items joined). */
  raw: string;
}

/** Builds the searchable text of a page from its text content items. */
export function preparePage(items: readonly TextItemLike[]): PreparedPage {
  let raw = "";
  const starts: number[] = [];
  const lengths: number[] = [];
  for (const item of items) {
    if (typeof item.str !== "string") continue;
    starts.push(raw.length);
    lengths.push(item.str.length);
    raw += item.str;
    if (item.hasEOL) raw += " ";
  }
  const { text, map } = normalizeText(raw);
  return { text, map, starts, lengths, raw };
}

/** A position inside the text layer: the item (span) and the UTF-16 offset in its string. */
export interface TextPoint {
  item: number;
  offset: number;
}

export interface SearchMatch {
  /** Zero-based page. */
  page: number;
  begin: TextPoint;
  /** Exclusive. */
  end: TextPoint;
}

/** The item holding raw index `raw` (binary search over the starts). */
function itemAt(p: PreparedPage, raw: number): number {
  let lo = 0;
  let hi = p.starts.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if ((p.starts[mid] ?? 0) <= raw) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/** Every non-overlapping occurrence of the folded `query` on page `page`, at most `limit`. */
export function matchPage(page: number, p: PreparedPage, query: string, limit = MAX_MATCHES): SearchMatch[] {
  const out: SearchMatch[] = [];
  if (!query || p.starts.length === 0) return out;
  let from = 0;
  while (out.length < limit) {
    const at = p.text.indexOf(query, from);
    if (at < 0) break;
    const last = at + query.length - 1;
    const rawBegin = p.map[at] ?? 0;
    const rawLast = p.map[last] ?? rawBegin;
    const bi = itemAt(p, rawBegin);
    const ei = itemAt(p, rawLast);
    const clampIn = (i: number, offset: number) => Math.min(p.lengths[i] ?? 0, Math.max(0, offset));
    out.push({
      page,
      begin: { item: bi, offset: clampIn(bi, rawBegin - (p.starts[bi] ?? 0)) },
      // One past the last raw character (a character outside the BMP is two code units).
      end: {
        item: ei,
        offset: clampIn(ei, rawLast - (p.starts[ei] ?? 0) + ((p.raw.codePointAt(rawLast) ?? 0) > 0xffff ? 2 : 1)),
      },
    });
    from = at + query.length;
  }
  return out;
}

/** Cancels a search between two pages. */
export class SearchToken {
  private stopped = false;
  get cancelled(): boolean {
    return this.stopped;
  }
  cancel(): void {
    this.stopped = true;
  }
}

export interface SearchRun {
  matches: SearchMatch[];
  /** More than `MAX_MATCHES` exist ("1000+"). */
  capped: boolean;
}

/**
 * Searches pages `0..pageCount-1` in order. `prepare(i)` reads page `i`'s
 * text (cached by the caller). `onProgress` gets the matches so far after
 * each page. Resolves null once the token is canceled (checked before and
 * after every page), never with partial results.
 */
export async function runSearch(opts: {
  pageCount: number;
  query: string;
  token: SearchToken;
  prepare(page: number): Promise<PreparedPage>;
  onProgress?(run: SearchRun, pagesDone: number): void;
  max?: number;
}): Promise<SearchRun | null> {
  const max = opts.max ?? MAX_MATCHES;
  const matches: SearchMatch[] = [];
  const query = normalizeQuery(opts.query);
  if (!query) return { matches, capped: false };
  for (let i = 0; i < opts.pageCount; i++) {
    if (opts.token.cancelled) return null;
    let page: PreparedPage;
    try {
      page = await opts.prepare(i);
    } catch {
      // A page whose text can't be read has no matches; the others still count.
      continue;
    }
    if (opts.token.cancelled) return null;
    // One past the cap tells "1000+" from exactly 1000.
    matches.push(...matchPage(i, page, query, max + 1 - matches.length));
    const capped = matches.length > max;
    if (capped) matches.length = max;
    opts.onProgress?.({ matches: [...matches], capped }, i + 1);
    if (capped) return { matches, capped };
  }
  return opts.token.cancelled ? null : { matches, capped: false };
}
