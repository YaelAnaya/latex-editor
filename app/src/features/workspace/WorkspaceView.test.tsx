import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { renderWorkspace } from "@/test-utils";

const width = globalThis.innerWidth;
afterEach(() => {
  globalThis.innerWidth = width;
});

describe("workspace shell", () => {
  it("has the brief's landmarks and labelled icon buttons", async () => {
    await renderWorkspace();
    expect(screen.getByRole("toolbar", { name: "Workspace toolbar" })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Views" })).toBeInTheDocument();
    expect(screen.getByRole("main")).toBeInTheDocument();
    expect(screen.getByRole("contentinfo")).toHaveTextContent("Build:");
    for (const b of screen.getAllByRole("button")) {
      expect(b).toHaveAccessibleName();
    }
  });

  it("hides and shows the sidebar, PDF and bottom panel", async () => {
    await renderWorkspace();
    const toggle = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
    expect(screen.getByRole("complementary", { name: "Explorer" })).toBeInTheDocument();
    toggle("Show or hide the sidebar");
    expect(screen.queryByRole("complementary")).not.toBeInTheDocument();
    toggle("Show or hide the PDF");
    expect(screen.queryByRole("region", { name: "PDF" })).not.toBeInTheDocument();
    toggle("Show or hide the bottom panel");
    expect(screen.queryByRole("region", { name: "Bottom panel" })).not.toBeInTheDocument();
    toggle("Show or hide the bottom panel");
    expect(screen.getByRole("region", { name: "Bottom panel" })).toBeInTheDocument();
  });

  it("switches sidebar views from the activity rail", async () => {
    await renderWorkspace();
    fireEvent.click(screen.getByRole("button", { name: "Outline" }));
    expect(screen.getByRole("complementary", { name: "Outline" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Outline" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "Outline" }));
    expect(screen.queryByRole("complementary")).not.toBeInTheDocument();
  });

  it("collapses to an editor/PDF switch at reduced width", async () => {
    globalThis.innerWidth = 900;
    await renderWorkspace();
    expect(screen.queryByRole("complementary")).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Editor" })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "PDF" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "PDF" }));
    expect(screen.getByRole("region", { name: "PDF" })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Editor" })).not.toBeInTheDocument();
    act(() => {
      globalThis.innerWidth = 1280;
      globalThis.dispatchEvent(new Event("resize"));
    });
    expect(screen.getByRole("region", { name: "Editor" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "PDF" })).toBeInTheDocument();
  });

  it("resizers are focusable separators", async () => {
    await renderWorkspace();
    const seps = screen.getAllByRole("separator").filter((s) => s.hasAttribute("tabindex"));
    expect(seps.length).toBeGreaterThanOrEqual(3);
  });
});
