import { create } from "zustand";

export type Activity = "explorer" | "outline";
export type CompactPane = "editor" | "pdf";
export type BottomTab = "problems" | "log" | "refs";

/** UI-only Workspace state (ADR-10): never document text. */
interface WorkspaceUi {
  sidebarVisible: boolean;
  pdfVisible: boolean;
  bottomVisible: boolean;
  /** The bottom panel's selected tab (features select theirs, e.g. Find references). */
  bottomTab: BottomTab;
  activity: Activity;
  compactPane: CompactPane;
  toggleSidebar(): void;
  togglePdf(): void;
  toggleBottom(): void;
  setBottomTab(t: BottomTab): void;
  setActivity(a: Activity): void;
  setCompactPane(p: CompactPane): void;
}

export const useWorkspaceUi = create<WorkspaceUi>((set) => ({
  sidebarVisible: true,
  pdfVisible: true,
  bottomVisible: true,
  bottomTab: "problems",
  activity: "explorer",
  compactPane: "editor",
  toggleSidebar: () => set((s) => ({ sidebarVisible: !s.sidebarVisible })),
  togglePdf: () => set((s) => ({ pdfVisible: !s.pdfVisible })),
  toggleBottom: () => set((s) => ({ bottomVisible: !s.bottomVisible })),
  setBottomTab: (bottomTab) => set({ bottomTab }),
  // Selecting the active view again hides the sidebar, like other editors.
  setActivity: (activity) =>
    set((s) =>
      s.activity === activity && s.sidebarVisible ? { sidebarVisible: false } : { activity, sidebarVisible: true },
    ),
  setCompactPane: (compactPane) => set({ compactPane }),
}));
