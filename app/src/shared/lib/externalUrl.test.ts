import { describe, expect, it } from "vitest";
import { allowedExternalUrl, isForbiddenUrlChar, MAX_URL_BYTES, normalizeExternalUrl } from "./externalUrl";

// M5-02, owner decision D3: which PDF links may be opened (after a
// confirmation). The backend (`system_open_url`, domain::link) checks again.

describe("external URL allowlist", () => {
  it("accepts http, https and mailto", () => {
    for (const url of [
      "https://example.com/a?b=c#d",
      "http://example.com",
      "HTTPS://Example.com/Path",
      "https://user@example.com:8443/x",
      "https://ejemplo.es/canción",
      "mailto:someone@example.org",
      "mailto:a@b.org?subject=Hola",
    ]) {
      expect(allowedExternalUrl(url), url).toBe(url);
    }
  });

  it("rejects other schemes, control characters, hidden characters and over-length URLs", () => {
    for (const url of [
      "file:///etc/passwd",
      "javascript:alert(1)",
      "JavaScript:alert(1)",
      // Shaped like a web URL: only the scheme tells it apart.
      "javascript://example.com/%0Aalert(1)",
      "file://localhost/etc/passwd",
      "data://example.com/x",
      "data:text/html,<script>alert(1)</script>",
      "tauri://localhost/index.html",
      "ftp://example.com",
      "about:blank",
      "//example.com",
      "example.com",
      "https:example.com",
      "https://",
      "https:///path",
      "http://:80/",
      "mailto:",
      "https://exa mple.com",
      "https://example.com/\n",
      "https://example.com/\u0000",
      "https://example.com/\u007f",
      "https://example.com/\u0085",
      "https://example.com/‮",
      "https://example.com/​",
      "https://example.com/﻿",
      " https://example.com",
      `https://example.com/${"a".repeat(MAX_URL_BYTES)}`,
      "",
    ]) {
      expect(allowedExternalUrl(url), JSON.stringify(url)).toBeNull();
    }
    expect(allowedExternalUrl(undefined)).toBeNull();
    expect(allowedExternalUrl(42)).toBeNull();
  });

  it("the length cap counts bytes (UTF-8)", () => {
    const base = "https://example.com/";
    const fits = base + "a".repeat(MAX_URL_BYTES - base.length);
    expect(allowedExternalUrl(fits)).toBe(fits);
    // Two bytes per "ñ": one over the cap.
    const over = `${base}${"ñ".repeat((MAX_URL_BYTES - base.length) / 2)}a`;
    expect(allowedExternalUrl(over)).toBeNull();
  });

  it("refuses a backslash in http(s): the URL parser reads it as `/`, so the host shown would not be the one opened", () => {
    for (const url of ["https://evil.com\\@good.com/x", "https://a.com\\x", "http://good.com/a\\b"]) {
      expect(allowedExternalUrl(url), url).toBeNull();
      expect(normalizeExternalUrl(url), url).toBeNull();
    }
    // A user-info trick without a backslash is shown and opened as the same host.
    expect(normalizeExternalUrl("https://good.com@evil.com/x")?.href).toBe("https://good.com@evil.com/x");
  });

  it("forbids exactly the same characters as the backend (domain::link)", () => {
    const forbidden = [
      ...Array.from({ length: 0x21 }, (_, i) => i),
      ...Array.from({ length: 0xa0 - 0x7f + 1 }, (_, i) => 0x7f + i),
      0xad,
      0x061c,
      0x1680,
      0x180e,
      ...Array.from({ length: 0x10 }, (_, i) => 0x2000 + i),
      ...Array.from({ length: 8 }, (_, i) => 0x2028 + i),
      ...Array.from({ length: 0x11 }, (_, i) => 0x205f + i),
      0x3000,
      0xfeff,
    ];
    for (const c of forbidden) {
      expect(isForbiddenUrlChar(c), c.toString(16)).toBe(true);
      expect(allowedExternalUrl(`https://example.com/a${String.fromCodePoint(c)}b`), c.toString(16)).toBeNull();
    }
    for (const c of [0x21, 0x7e, 0xa1, 0xac, 0xae, 0x061b, 0x1fff, 0x2010, 0x2027, 0x2030, 0x205e, 0x2070, 0xfefe]) {
      expect(isForbiddenUrlChar(c), c.toString(16)).toBe(false);
    }
  });

  it("mailto: only to, cc, bcc, subject and body", () => {
    expect(
      allowedExternalUrl("mailto:a@b.org?subject=Hola&body=Texto&cc=c@d.org&bcc=e@f.org&to=g@h.org"),
    ).not.toBeNull();
    expect(allowedExternalUrl("mailto:a@b.org?Subject=Hola")).not.toBeNull();
    for (const url of [
      "mailto:a@b.org?attach=/etc/passwd",
      "mailto:a@b.org?subject=x&attachment=file:///x",
      "mailto:a@b.org?%61ttach=x",
      "mailto:a@b.org?x-header=1",
      "mailto:a@b.org?%E0%A4%A=x",
    ]) {
      expect(allowedExternalUrl(url), url).toBeNull();
    }
  });

  it("shows and opens the normalized URL: an IDN host in punycode, with the written host beside it", () => {
    expect(normalizeExternalUrl("https://ñandú.com/página")).toEqual({
      href: "https://xn--and-6ma2c.com/p%C3%A1gina",
      unicodeHost: "ñandú.com",
    });
    expect(normalizeExternalUrl("HTTPS://Example.COM")).toEqual({ href: "https://example.com/", unicodeHost: null });
    expect(normalizeExternalUrl("mailto:a@b.org?subject=Hola")?.href).toBe("mailto:a@b.org?subject=Hola");
    expect(normalizeExternalUrl("javascript:alert(1)")).toBeNull();
  });
});
