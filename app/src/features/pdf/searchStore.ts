// The PDF search bar's state (M5-02): the query, the matches found so far
// (incremental, page by page), the current match and the progress. One
// search at a time: a new query, closing the bar or another document cancels
// the running one (`SearchToken`).
//
// The view scrolls to the current match only when the user asked for it (a
// query typed, Enter, next/previous): `reveal` counts those requests. A new
// PDF of the same Main Document runs the query again silently: the matches
// and the current index are kept until the new ones are known (their offsets
// belong to `doc`, and only a view of `doc` is highlighted with them), the
// current index stays where it still exists, and nothing scrolls.

import { create } from "zustand";
import { Lru, MAX_CACHED_PAGES } from "./lru";
import { textContentOf } from "./pageLayers";
import type { PdfDocument } from "./pdfjs";
import { type PreparedPage, preparePage, runSearch, type SearchMatch, SearchToken } from "./search";

interface SearchStore {
  open: boolean;
  query: string;
  /** The document the matches were found in (their item offsets are its own). */
  doc: PdfDocument | null;
  matches: SearchMatch[];
  /** Index into `matches`; -1 when there is none. */
  current: number;
  capped: boolean;
  running: boolean;
  /** Pages searched so far, of `total`. */
  done: number;
  total: number;
  /** Bumped when the user asks to see the current match (the pane scrolls to it then, and only then). */
  reveal: number;
}

const initial = {
  query: "",
  doc: null,
  matches: [],
  current: -1,
  capped: false,
  running: false,
  done: 0,
  total: 0,
};

export const useSearch = create<SearchStore>(() => ({ open: false, reveal: 0, ...initial }));

let token: SearchToken | null = null;
let searchedDoc: PdfDocument | null = null;
const prepared = new WeakMap<PdfDocument, Lru<number, PreparedPage>>();

async function prepare(doc: PdfDocument, index: number): Promise<PreparedPage> {
  let perDoc = prepared.get(doc);
  if (!perDoc) {
    perDoc = new Lru(MAX_CACHED_PAGES);
    prepared.set(doc, perDoc);
  }
  const cached = perDoc.get(index);
  if (cached) return cached;
  const p = preparePage((await textContentOf(doc, index)).items);
  perDoc.set(index, p);
  return p;
}

function cancel() {
  token?.cancel();
  token = null;
}

/** The first match at or after page `fromPage` (zero-based), else the first one. */
function firstFrom(matches: readonly SearchMatch[], fromPage: number): number {
  if (matches.length === 0) return -1;
  return Math.max(
    0,
    matches.findIndex((m) => m.page >= fromPage),
  );
}

const bump = () => useSearch.getState().reveal + 1;

export function openSearch(): void {
  useSearch.setState({ open: true });
}

/** Closes the bar: the search stops and its highlights go. */
export function closeSearch(): void {
  cancel();
  searchedDoc = null;
  useSearch.setState({ open: false, ...initial });
}

/**
 * Searches `doc` for `query` from scratch (cancelling the previous search).
 * The user's search: the current match becomes the first one at or after
 * `fromPage` as soon as one is found there, and the view goes to it. A
 * `silent` search (a new PDF of the same Main Document) keeps the old matches
 * until it is done, then keeps the current index where it still exists and
 * never moves the view.
 */
export async function search(
  doc: PdfDocument,
  query: string,
  fromPage: number,
  { silent = false, keepCurrent = silent }: { silent?: boolean; keepCurrent?: boolean } = {},
): Promise<void> {
  cancel();
  searchedDoc = doc;
  const mine = new SearchToken();
  token = mine;
  const keep = useSearch.getState().current;
  if (silent) useSearch.setState({ running: query.trim() !== "", done: 0, total: doc.numPages });
  else useSearch.setState({ ...initial, query, running: query.trim() !== "", total: doc.numPages });
  if (query.trim() === "") {
    useSearch.setState({ ...initial, query });
    return;
  }
  const run = await runSearch({
    pageCount: doc.numPages,
    query,
    token: mine,
    prepare: (i) => prepare(doc, i),
    onProgress: (r, done) => {
      if (token !== mine) return;
      if (silent) {
        useSearch.setState({ done });
        return;
      }
      const s = useSearch.getState();
      // Keep the current match once chosen; choose it once one is found from the page in view, and go there.
      if (s.current < 0) {
        const i = r.matches.findIndex((m) => m.page >= fromPage);
        if (i >= 0) {
          useSearch.setState({ doc, matches: r.matches, capped: r.capped, done, current: i, reveal: bump() });
          return;
        }
      }
      useSearch.setState({ doc, matches: r.matches, capped: r.capped, done });
    },
  });
  if (token !== mine || !run) return;
  token = null;
  const s = useSearch.getState();
  if (silent) {
    const current =
      run.matches.length === 0
        ? -1
        : keepCurrent && keep >= 0
          ? Math.min(keep, run.matches.length - 1)
          : firstFrom(run.matches, fromPage);
    useSearch.setState({ doc, matches: run.matches, capped: run.capped, running: false, done: doc.numPages, current });
    return;
  }
  const chosen = s.current >= 0;
  useSearch.setState({
    doc,
    matches: run.matches,
    capped: run.capped,
    running: false,
    done: doc.numPages,
    current: chosen ? s.current : firstFrom(run.matches, fromPage),
    // Found only by wrapping around (no match from the page in view on): go there now.
    reveal: chosen || run.matches.length === 0 ? s.reveal : bump(),
  });
}

/**
 * Another document is shown. The same Main Document's new PDF (`sameMainDocument`)
 * runs the query again silently; another one starts over without moving the view.
 */
export function documentChanged(doc: PdfDocument | null, fromPage: number, sameMainDocument = false): void {
  if (searchedDoc === doc) return;
  cancel();
  searchedDoc = null;
  const { open, query } = useSearch.getState();
  if (!open) return;
  if (doc && query.trim()) void search(doc, query, fromPage, { silent: true, keepCurrent: sameMainDocument });
  else useSearch.setState({ ...initial, query });
}

/** Moves to the next (`+1`) or previous (`-1`) match, wrapping around, and shows it. */
export function step(dir: 1 | -1): void {
  const { matches, current } = useSearch.getState();
  if (matches.length === 0) return;
  const next = current < 0 ? 0 : (current + dir + matches.length) % matches.length;
  useSearch.setState({ current: next, reveal: bump() });
}
