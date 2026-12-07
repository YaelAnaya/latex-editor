// Which links of a PDF may be opened outside the app (owner decision D3,
// M5-02): `http`, `https` and `mailto` only, at most 2048 bytes, nothing that
// could hide what the confirmation shows. The backend (`system_open_url`,
// `domain::link`) applies the same rules (the same forbidden characters, the
// same `mailto` parameters) and, in addition, opens only a URL already in its
// normalized form: the confirmation shows `normalizeExternalUrl(url).href`,
// which is exactly the string sent and opened.

export const MAX_URL_BYTES = 2048;

const SCHEMES = ["http:", "https:", "mailto:"] as const;
/** The only `mailto:` query parameters (RFC 6068 header fields a mail client fills in, no attachments). */
const MAILTO_PARAMS = new Set(["to", "cc", "bcc", "subject", "body"]);

/**
 * Characters a URL may not contain, identical to `domain::link`: C0
 * controls and space, DEL through NBSP (C1 controls), soft hyphen, Arabic
 * letter mark, Ogham space, Mongolian vowel separator, the general
 * punctuation spaces, zero-width and direction marks (U+2000–U+200F), line
 * and paragraph separators and bidi embeddings (U+2028–U+202F), math space,
 * word joiner, invisible operators and bidi isolates (U+205F–U+206F),
 * ideographic space and the byte order mark.
 */
export function isForbiddenUrlChar(c: number): boolean {
  return (
    c <= 0x20 ||
    (c >= 0x7f && c <= 0xa0) ||
    c === 0xad ||
    c === 0x061c ||
    c === 0x1680 ||
    c === 0x180e ||
    (c >= 0x2000 && c <= 0x200f) ||
    (c >= 0x2028 && c <= 0x202f) ||
    (c >= 0x205f && c <= 0x206f) ||
    c === 0x3000 ||
    c === 0xfeff
  );
}

function mailtoParamsAllowed(rest: string): boolean {
  const q = rest.indexOf("?");
  if (q < 0) return true;
  for (const pair of rest.slice(q + 1).split("&")) {
    if (pair === "") continue;
    const raw = pair.split("=", 1)[0] ?? "";
    let name: string;
    try {
      name = decodeURIComponent(raw).toLowerCase();
    } catch {
      return false;
    }
    if (!MAILTO_PARAMS.has(name)) return false;
  }
  return true;
}

/** The host an `http(s)` URL names: the authority up to `/`, `?` or `#`, without user info and port. */
export function urlHost(rest: string): string {
  const authority = rest.slice(2).split(/[/?#]/, 1)[0] ?? "";
  return authority.slice(authority.lastIndexOf("@") + 1).replace(/:\d*$/, "");
}

/** The URL itself when it may be opened after a confirmation, otherwise null. */
export function allowedExternalUrl(url: unknown): string | null {
  if (typeof url !== "string" || url.length === 0) return null;
  if (new TextEncoder().encode(url).length > MAX_URL_BYTES) return null;
  for (const ch of url) if (isForbiddenUrlChar(ch.codePointAt(0) ?? 0)) return null;
  const lower = url.toLowerCase();
  const scheme = SCHEMES.find((s) => lower.startsWith(s));
  if (!scheme) return null;
  const rest = url.slice(scheme.length);
  if (scheme === "mailto:") return rest.length > 0 && mailtoParamsAllowed(rest) ? url : null;
  // WHATWG URL parsers read `\` as `/` in http(s): `https://evil.com\@good.com` is evil.com.
  if (rest.includes("\\")) return null;
  if (!rest.startsWith("//")) return null;
  return urlHost(rest).length > 0 ? url : null;
}

export interface ExternalUrl {
  /** What the confirmation shows and what is opened: the normalized URL (an IDN host in punycode). */
  href: string;
  /** The host as written, when it differs from the normalized one (an IDN), shown beside it. */
  unicodeHost: string | null;
}

/**
 * The link as it will be opened: allowed, normalized by the WHATWG URL
 * parser, still allowed after normalization and naming the same host.
 * Null otherwise (the link gets no overlay).
 */
export function normalizeExternalUrl(url: unknown): ExternalUrl | null {
  const allowed = allowedExternalUrl(url);
  if (allowed === null) return null;
  let parsed: URL;
  try {
    parsed = new URL(allowed);
  } catch {
    return null;
  }
  const href = parsed.href;
  if (allowedExternalUrl(href) === null) return null;
  if (parsed.protocol === "mailto:") return { href, unicodeHost: null };
  const written = urlHost(allowed.slice(allowed.indexOf(":") + 1)).toLowerCase();
  const host = parsed.hostname.toLowerCase();
  if (!host) return null;
  // The host the user reads must be the host that is opened (only an IDN's spelling may differ).
  let same = written === host;
  let unicodeHost: string | null = null;
  if (!same) {
    try {
      same = new URL(`http://${written}/`).hostname.toLowerCase() === host;
      unicodeHost = written;
    } catch {
      same = false;
    }
  }
  return same ? { href, unicodeHost } : null;
}
