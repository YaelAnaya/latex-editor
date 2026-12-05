import type { RouteObject } from "react-router";
import { SettingsView } from "@/features/settings/SettingsView";
import { WelcomeView } from "@/features/welcome/WelcomeView";
import { WorkspaceView } from "@/features/workspace/WorkspaceView";

// APP_FLOW §1: three routes; panels, tabs and dialogs are Workspace state, not URLs.
export const routes: RouteObject[] = [
  { path: "/", element: <WelcomeView /> },
  { path: "/workspace/:projectId", element: <WorkspaceView /> },
  { path: "/settings", element: <SettingsView /> },
];
