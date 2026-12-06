// Document URIs (TRD §4): built with the URL parser from the root the backend
// reports (canonical, ending in "/"), never by string concatenation.

/** `file:` URI of a Project-relative path. */
export function toUri(rootUri: string, path: string): string {
  // Each segment is percent-encoded by URL; "/" separates them.
  return new URL(path.split("/").map(encodeURIComponent).join("/"), rootUri).href;
}

/** Project-relative path of a URI inside the root, or null (outside, or not a file URI). */
export function toPath(rootUri: string, uri: string): string | null {
  let u: URL;
  try {
    u = new URL(uri);
  } catch {
    return null;
  }
  const root = new URL(rootUri);
  if (u.protocol !== "file:" || u.host !== root.host || !u.pathname.startsWith(root.pathname)) return null;
  const rest = u.pathname.slice(root.pathname.length);
  if (!rest) return null;
  try {
    const path = rest.split("/").map(decodeURIComponent).join("/");
    return path.split("/").some((c) => c === "" || c === "." || c === "..") ? null : path;
  } catch {
    return null;
  }
}

/** The language server's id for a file, or null when it isn't sent to TexLab. */
export function languageOf(path: string): "latex" | "bibtex" | null {
  const ext = path.slice(path.lastIndexOf(".") + 1).toLowerCase();
  if (["tex", "sty", "cls", "ltx", "dtx", "bbx", "cbx"].includes(ext)) return "latex";
  return ext === "bib" ? "bibtex" : null;
}
