import { act, fireEvent, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { AppError } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { renderApp } from "@/test-utils";

const openProjectMenu = (trigger: HTMLElement) => fireEvent.keyDown(trigger, { key: "Enter" });

describe("open, trust, recents (FR-01)", () => {
  it("Open folder → Trust question → editing only keeps tools disabled", async () => {
    renderApp("/");
    fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    expect(await screen.findByRole("dialog", { name: "Do you trust this folder?" })).toHaveTextContent(
      "/Users/demo/Demo",
    );
    fireEvent.click(screen.getByRole("button", { name: "Open for editing only" }));
    expect(await screen.findByText("Editing only: tools are disabled for this Project.")).toBeInTheDocument();
    expect(useWorkspace.getState().current?.capabilities.build).toBe(false);
    expect(screen.getByRole("button", { name: /Demo/ })).toBeInTheDocument();
  });

  it("Trust and enable tools grants Build", async () => {
    renderApp("/");
    fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    fireEvent.click(await screen.findByRole("button", { name: "Trust and enable tools" }));
    await screen.findByRole("toolbar", { name: "Workspace toolbar" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(useWorkspace.getState().current?.capabilities).toMatchObject({ build: true, git: true });
  });

  it("Create project: options, summary, then a trusted Workspace with main.tex", async () => {
    renderApp("/");
    fireEvent.click(screen.getByRole("button", { name: "Create project" }));
    const dialog = await screen.findByRole("dialog", { name: "Create project" });
    fireEvent.change(screen.getByLabelText("Title"), { target: { value: "Mi tesis" } });
    fireEvent.click(screen.getByRole("checkbox", { name: "Add a bibliography (references.bib)" }));
    expect(dialog).toHaveTextContent("Files: main.tex, references.bib");
    fireEvent.click(screen.getByRole("button", { name: "Choose folder and create" }));
    await screen.findByRole("toolbar", { name: "Workspace toolbar" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(useWorkspace.getState().current).toMatchObject({ mainDocument: "main.tex", capabilities: { build: true } });
  });

  it("recents reopen, close returns to Welcome, missing folders offer Locate", async () => {
    const { bridge } = renderApp("/");
    fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    fireEvent.click(await screen.findByRole("button", { name: "Open for editing only" }));
    openProjectMenu(await screen.findByRole("button", { name: /Demo/ }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Close project" }));
    const open = await screen.findByRole("button", { name: "Open Demo" });
    fireEvent.click(open);
    await screen.findByRole("toolbar", { name: "Workspace toolbar" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    // The folder disappears: Welcome marks it and offers Locate, which asks for Trust again.
    const id = useWorkspace.getState().current?.project.id ?? "";
    const real = bridge.handlers.project_list;
    bridge.handlers.project_list = async (a) => (await real(a)).map((p) => (p.id === id ? { ...p, missing: true } : p));
    openProjectMenu(screen.getByRole("button", { name: /Demo/ }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Close project" }));
    expect(await screen.findByText("Not found")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Locate… Demo" }));
    expect(await screen.findByRole("dialog", { name: "Do you trust this folder?" })).toHaveTextContent("(located)");
  });

  it("explains a lock held by another copy of the app", async () => {
    const locked: AppError = { code: "PROJECT_BUSY", messageKey: "error.projectLocked", retryable: false };
    renderApp("/", {
      project_open_dialog: () => {
        throw locked;
      },
    });
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Open folder" })));
    expect(await screen.findByRole("alert")).toHaveTextContent("This folder is open in another copy of the app.");
  });
});
