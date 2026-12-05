import { render } from "@testing-library/react";
import { App } from "@/app/App";
import { useEditor } from "@/features/editor/editorStore";
import { useExplorer } from "@/features/explorer/explorerStore";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { setBridge } from "@/shared/ipc";
import { createMockBridge, type Handlers } from "@/shared/ipc/mock-bridge";
import { useSettings } from "@/shared/settings/settingsStore";
import { useToolchain } from "@/shared/toolchain/toolchainStore";
import { useWorkspace } from "@/shared/workspace/workspaceStore";

const initialWorkspace = useWorkspaceUi.getState();

/** Renders the whole app at `path` with English UI, fresh stores and a mock backend. */
export function renderApp(path = "/", handlers: Partial<Handlers> = {}) {
  const bridge = createMockBridge(handlers);
  setBridge(bridge);
  useSettings.setState({ theme: "light", language: "en", editorFontSize: 14, error: null });
  useWorkspaceUi.setState(initialWorkspace, true);
  useToolchain.setState({ report: null, loading: false, error: null });
  useWorkspace.setState({ current: null, recents: [], busy: false, error: null });
  return { bridge, ...render(<App initialPath={path} />) };
}

/** Opens the mock "Demo" Project (answering the Trust question) and renders its Workspace. */
export async function renderWorkspace({
  trust = true,
  handlers = {},
}: {
  trust?: boolean;
  handlers?: Partial<Handlers>;
} = {}) {
  const bridge = createMockBridge(handlers);
  setBridge(bridge);
  useSettings.setState({ theme: "light", language: "en", editorFontSize: 14, error: null });
  useWorkspaceUi.setState(initialWorkspace, true);
  useToolchain.setState({ report: null, loading: false, error: null });
  useWorkspace.setState({ current: null, recents: [], busy: false, error: null });
  useExplorer.setState({ projectId: null, children: new Map(), expanded: new Set(), selected: null, error: null });
  useBuffers.setState({ dirty: new Set() });
  useEditor.getState().reset();
  const s = await useWorkspace.getState().openDialog("Open");
  await useWorkspace.getState().decideTrust(trust);
  return { bridge, id: s?.project.id ?? "", ...render(<App initialPath={`/workspace/${s?.project.id}`} />) };
}
