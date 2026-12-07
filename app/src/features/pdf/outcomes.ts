// The Build outcome per Main Document that the PDF pane's banners need
// (M5-02), followed from `workspace://build-state` through the Build store.
// Session-local: a restart starts with none, so a Build that failed before it
// shows no banner until the next Build (a persisted "last failed Build" is out
// of scope).

import { create } from "zustand";
import { useBuild } from "@/features/build/buildStore";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { nextOutcomes, type Outcomes } from "./banner";

export const useBuildOutcomes = create<{ outcomes: Outcomes }>(() => ({ outcomes: {} }));

useBuild.subscribe((s, prev) => {
  const last = s.status?.last;
  if (last === prev.status?.last) return;
  const { outcomes } = useBuildOutcomes.getState();
  const next = nextOutcomes(outcomes, last);
  if (next !== outcomes) useBuildOutcomes.setState({ outcomes: next });
});

// Outcomes belong to one Workspace.
useWorkspace.subscribe((s, prev) => {
  if (s.current?.project.id !== prev.current?.project.id) useBuildOutcomes.setState({ outcomes: {} });
});
