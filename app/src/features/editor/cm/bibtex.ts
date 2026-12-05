import { StreamLanguage, type StreamParser } from "@codemirror/language";

// Minimal BibTeX highlighter (from the M0-01 spike). Not a parser: it only tokenizes
// entry types, keys, field names, values and inter-entry comments.
interface BibState {
  depth: number; // 0 = outside entries, 1 = entry body, >=2 = inside a braced value
  afterType: boolean;
  expectKey: boolean;
  expectValue: boolean;
  inQuote: boolean;
  quoteBraces: number;
  closer: string;
}

const parser: StreamParser<BibState> = {
  name: "bibtex",
  startState: () => ({
    depth: 0,
    afterType: false,
    expectKey: false,
    expectValue: false,
    inQuote: false,
    quoteBraces: 0,
    closer: "}",
  }),
  copyState: (s) => ({ ...s }),
  token(stream, state) {
    if (state.inQuote) {
      while (!stream.eol()) {
        const ch = stream.next();
        if (ch === "\\") {
          stream.next();
          continue;
        }
        if (ch === "{") state.quoteBraces++;
        else if (ch === "}") state.quoteBraces--;
        else if (ch === '"' && state.quoteBraces <= 0) {
          state.inQuote = false;
          break;
        }
      }
      return "string";
    }
    if (state.depth >= 2) {
      while (!stream.eol()) {
        const ch = stream.next();
        if (ch === "\\") {
          stream.next();
          continue;
        }
        if (ch === "{") state.depth++;
        else if (ch === "}" && --state.depth === 1) break;
      }
      return "string";
    }
    if (stream.eatSpace()) return null;

    if (state.depth === 0) {
      if (state.afterType && (stream.peek() === "{" || stream.peek() === "(")) {
        state.closer = stream.next() === "(" ? ")" : "}";
        state.depth = 1;
        state.afterType = false;
        return "brace";
      }
      if (stream.peek() === "@") {
        stream.next();
        const type = (stream.match(/^[A-Za-z]+/) as RegExpMatchArray | null)?.[0]?.toLowerCase() ?? "";
        state.afterType = true;
        state.expectKey = !["string", "preamble", "comment"].includes(type);
        state.expectValue = false;
        return "keyword";
      }
      stream.eatWhile((c) => c !== "@");
      return "comment";
    }

    // depth === 1: entry body
    if (state.expectKey && stream.match(/^[^,\s}){]+/)) {
      state.expectKey = false;
      return "labelName";
    }
    const ch = stream.peek();
    if (ch === state.closer) {
      stream.next();
      state.depth = 0;
      return "brace";
    }
    if (ch === ",") {
      stream.next();
      state.expectValue = false;
      state.expectKey = false;
      return "punctuation";
    }
    if (ch === "=") {
      stream.next();
      state.expectValue = true;
      return "operator";
    }
    if (ch === "#") {
      stream.next();
      return "operator";
    }
    if (ch === "{") {
      stream.next();
      state.depth = 2;
      return "string";
    }
    if (ch === '"') {
      stream.next();
      state.inQuote = true;
      state.quoteBraces = 0;
      return "string";
    }
    if (stream.match(/^\d+/)) return "number";
    if (stream.match(/^[A-Za-z_][\w:.+-]*/)) return state.expectValue ? "variableName" : "propertyName";
    stream.next();
    return "invalid";
  },
  languageData: { commentTokens: { line: "%" } },
};

export const bibtex = StreamLanguage.define(parser);
