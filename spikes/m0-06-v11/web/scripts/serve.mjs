// Minimal static server for dist/ with a per-document CSP chosen by `?csp=`:
//   tauri (default): exactly src-tauri/tauri.conf.json `security.csp`
//   attr:            tauri + `style-src-attr 'unsafe-inline'` (the narrow relaxation MathLive needs)
// Vite preview can only send one fixed header, and the spike compares policies.
import { createReadStream, existsSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../dist/", import.meta.url));
const port = Number(process.env.PORT ?? 4180);

export const TAURI_CSP =
  "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src ipc: http://ipc.localhost";
const POLICIES = {
  tauri: TAURI_CSP,
  attr: `${TAURI_CSP}; style-src-attr 'unsafe-inline'`,
};

const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".woff2": "font/woff2",
  ".svg": "image/svg+xml",
  ".json": "application/json",
};

createServer((req, res) => {
  const url = new URL(req.url ?? "/", `http://localhost:${port}`);
  let path = normalize(decodeURIComponent(url.pathname)).replace(/^(\.\.[/\\])+/, "");
  if (path.endsWith("/")) path += "index.html";
  const file = join(root, path);
  if (!file.startsWith(root) || !existsSync(file) || !statSync(file).isFile()) {
    res.writeHead(404).end("not found");
    return;
  }
  const headers = { "Content-Type": TYPES[extname(file)] ?? "application/octet-stream", "Cache-Control": "no-store" };
  if (extname(file) === ".html") {
    headers["Content-Security-Policy"] = POLICIES[url.searchParams.get("csp") ?? "tauri"] ?? TAURI_CSP;
  }
  res.writeHead(200, headers);
  createReadStream(file).pipe(res);
}).listen(port, () => console.log(`serving ${root} on http://localhost:${port}`));
