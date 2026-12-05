import { render } from "@testing-library/react";
import { App } from "@/app/App";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { setBridge } from "@/shared/ipc";
import { createMockBridge, type Handlers } from "@/shared/ipc/mock-bridge";
import { useSettings } from "@/shared/settings/settingsStore";
import { useToolchain } from "@/shared/toolchain/toolchainStore";

const initialWorkspace = useWorkspaceUi.getState();

/** Renders the whole app at `path` with English UI, fresh stores and a mock backend. */
export function renderApp(path = "/", handlers: Partial<Handlers> = {}) {
  const bridge = createMockBridge(handlers);
  setBridge(bridge);
  useSettings.setState({ theme: "light", language: "en", editorFontSize: 14, error: null });
  useWorkspaceUi.setState(initialWorkspace, true);
  useToolchain.setState({ report: null, loading: false, error: null });
  return { bridge, ...render(<App initialPath={path} />) };
}
