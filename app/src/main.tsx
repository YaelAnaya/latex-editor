import "./shared/csp/nonce";
import "./styles/globals.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./app/App";
import { reportCspViolations } from "./shared/ipc";
import { useSettings } from "./shared/settings/settingsStore";

reportCspViolations();

const root = document.getElementById("root");
if (!root) throw new Error("#root missing");

// Load settings before the first paint so the theme doesn't flash; failures fall back to defaults.
await useSettings.getState().hydrate();

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
