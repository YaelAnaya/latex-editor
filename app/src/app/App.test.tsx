import { fireEvent, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { renderApp, renderWorkspace } from "@/test-utils";

describe("routes (APP_FLOW §1)", () => {
  it("renders the welcome view", () => {
    renderApp();
    expect(screen.getByRole("heading", { level: 1, name: "LaTeX Editor" })).toBeInTheDocument();
  });

  it("settings opened from welcome returns to welcome", async () => {
    renderApp();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Settings" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(await screen.findByRole("heading", { level: 1, name: "LaTeX Editor" })).toBeInTheDocument();
  });

  it("settings opened from the workspace returns to the workspace", async () => {
    await renderWorkspace();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    fireEvent.click(await screen.findByRole("button", { name: "Back" }));
    expect(await screen.findByRole("toolbar", { name: "Workspace toolbar" })).toBeInTheDocument();
  });
});
