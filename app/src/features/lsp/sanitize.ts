// Server-provided documentation (completion docs, hover) is Markdown rendered
// to HTML by @codemirror/lsp-client; it is untrusted, so only inert markup
// survives and links lose their target (FR-04, M0-02 finding 7).
import DOMPurify from "dompurify";

const ALLOWED_TAGS = [
  "p",
  "br",
  "pre",
  "code",
  "em",
  "strong",
  "b",
  "i",
  "ul",
  "ol",
  "li",
  "span",
  "a",
  "hr",
  "h1",
  "h2",
  "h3",
  "h4",
  "blockquote",
  "table",
  "thead",
  "tbody",
  "tr",
  "th",
  "td",
];

/** HTML for docs: no scripts, handlers, styles, images, forms or link targets. */
export function sanitize(html: string): string {
  return DOMPurify.sanitize(html, { ALLOWED_TAGS, ALLOWED_ATTR: ["class"] });
}
