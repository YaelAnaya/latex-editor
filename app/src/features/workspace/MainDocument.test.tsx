import { fireEvent, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { WorkspaceState } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { renderWorkspace } from "@/test-utils";

const settings = {
  engine: "pdflatex",
  autoBuild: true,
  autoSave: false,
  debounceMs: 800,
  timeoutSeconds: 120,
} as const;

describe("Main Document (TRD §3)", () => {
  it("several candidates: a notice asks to choose, the selector sets it", async () => {
    await renderWorkspace({
      handlers: {
        project_open_dialog: (): WorkspaceState => ({
          project: {
            id: "00000000-0000-4000-8000-0000000000aa",
            displayName: "Multi",
            rootPath: "/m",
            lastOpenedAt: "2026-12-05T10:00:00Z",
            trusted: false,
            missing: false,
            recoveryDrafts: 0,
          },
          mainDocument: null,
          candidates: ["slides.tex", "thesis.tex"],
          trustPrompt: false,
          capabilities: { build: false, git: false, shellEscape: null, texlabPath: false },
          settings,
        }),
        project_set_main_document: ({ input }) => ({
          project: {
            id: input.projectId,
            displayName: "Multi",
            rootPath: "/m",
            lastOpenedAt: "2026-12-05T10:00:00Z",
            trusted: false,
            missing: false,
            recoveryDrafts: 0,
          },
          mainDocument: input.path,
          candidates: [],
          trustPrompt: false,
          capabilities: { build: false, git: false, shellEscape: null, texlabPath: false },
          settings,
        }),
      },
    });
    expect(await screen.findByText("Choose the Main Document to build")).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole("button", { name: "Main Document: Main Document" }), { key: "Enter" });
    fireEvent.click(await screen.findByRole("menuitemradio", { name: "thesis.tex" }));
    expect(await screen.findByRole("button", { name: "Main Document: thesis.tex" })).toBeInTheDocument();
    expect(useWorkspace.getState().current?.mainDocument).toBe("thesis.tex");
    expect(screen.queryByText("Choose the Main Document to build")).not.toBeInTheDocument();
  });
});
