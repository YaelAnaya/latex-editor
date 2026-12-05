import { create } from "zustand";

export type Activity = "explorer" | "outline";
export type CompactPane = "editor" | "pdf";

/** UI-only Workspace state (ADR-10): never document text. */
interface WorkspaceUi {
  sidebarVisible: boolean;
  pdfVisible: boolean;
  bottomVisible: boolean;
  activity: Activity;
  compactPane: CompactPane;
  toggleSidebar(): void;
  togglePdf(): void;
  toggleBottom(): void;
  setActivity(a: Activity): void;
  setCompactPane(p: CompactPane): void;
}

export const useWorkspaceUi = create<WorkspaceUi>((set) => ({
  sidebarVisible: true,
  pdfVisible: true,
  bottomVisible: true,
  activity: "explorer",
  compactPane: "editor",
  toggleSidebar: () => set((s) => ({ sidebarVisible: !s.sidebarVisible })),
  togglePdf: () => set((s) => ({ pdfVisible: !s.pdfVisible })),
  toggleBottom: () => set((s) => ({ bottomVisible: !s.bottomVisible })),
  // Selecting the active view again hides the sidebar, like other editors.
  setActivity: (activity) =>
    set((s) =>
      s.activity === activity && s.sidebarVisible ? { sidebarVisible: false } : { activity, sidebarVisible: true },
    ),
  setCompactPane: (compactPane) => set({ compactPane }),
}));
