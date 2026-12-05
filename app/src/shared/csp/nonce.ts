// Tauri adds a per-load nonce to the window CSP (style-src) and to every <style>
// already in index.html. Libraries that inject <style> at runtime (Radix Select,
// react-remove-scroll via react-style-singleton, later CodeMirror) must reuse it,
// or the strict CSP blocks them (M0-01, M1-02). The empty carrier in index.html exists for this.
import { setNonce } from "get-nonce";

export const cspNonce: string | undefined =
  (globalThis.document?.getElementById("csp-nonce-carrier") as HTMLStyleElement | null)?.nonce || undefined;

if (cspNonce) setNonce(cspNonce);
