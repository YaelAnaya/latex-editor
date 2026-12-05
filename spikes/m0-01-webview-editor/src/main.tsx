import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { log } from "./tauri";

addEventListener("error", (e) => log(`error: ${e.message} @ ${e.filename}:${e.lineno}`));
addEventListener("unhandledrejection", (e) => log(`unhandledrejection: ${String(e.reason)}`));
addEventListener("securitypolicyviolation", (e) =>
  log(`csp-violation: ${e.violatedDirective} blocked=${e.blockedURI || "inline"} sample=${JSON.stringify(e.sample)} at=${e.sourceFile}:${e.lineNumber}:${e.columnNumber}`));
log(`boot visibility=${document.visibilityState} nonce=${document.querySelector<HTMLStyleElement>("style[nonce]")?.nonce ? "present" : "absent"}`);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
