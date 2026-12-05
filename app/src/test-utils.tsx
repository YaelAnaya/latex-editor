import { render } from "@testing-library/react";
import { App } from "@/app/App";
import { useWorkspaceUi } from "@/features/workspace/workspaceStore";
import { useSettings } from "@/shared/settings/settingsStore";

const initialWorkspace = useWorkspaceUi.getState();

/** Renders the whole app at `path` with English UI and fresh stores. */
export function renderApp(path = "/") {
  useSettings.setState({ theme: "light", language: "en", editorFontSize: 14 });
  useWorkspaceUi.setState(initialWorkspace, true);
  return render(<App initialPath={path} />);
}
