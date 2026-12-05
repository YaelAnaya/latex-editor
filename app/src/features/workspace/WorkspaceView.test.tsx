import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { renderApp } from "@/test-utils";

const width = globalThis.innerWidth;
afterEach(() => {
  globalThis.innerWidth = width;
});

describe("workspace shell", () => {
  it("has the brief's landmarks and labelled icon buttons", () => {
    renderApp("/workspace/demo");
    expect(screen.getByRole("toolbar", { name: "Workspace toolbar" })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Views" })).toBeInTheDocument();
    expect(screen.getByRole("main")).toBeInTheDocument();
    expect(screen.getByRole("contentinfo")).toHaveTextContent("UTF-8");
    for (const b of screen.getAllByRole("button")) {
      expect(b).toHaveAccessibleName();
    }
  });

  it("hides and shows the sidebar, PDF and bottom panel", () => {
    renderApp("/workspace/demo");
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

  it("switches sidebar views from the activity rail", () => {
    renderApp("/workspace/demo");
    fireEvent.click(screen.getByRole("button", { name: "Outline" }));
    expect(screen.getByRole("complementary", { name: "Outline" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Outline" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "Outline" }));
    expect(screen.queryByRole("complementary")).not.toBeInTheDocument();
  });

  it("collapses to an editor/PDF switch at reduced width", () => {
    globalThis.innerWidth = 900;
    renderApp("/workspace/demo");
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

  it("resizers are focusable separators", () => {
    renderApp("/workspace/demo");
    const seps = screen.getAllByRole("separator").filter((s) => s.hasAttribute("tabindex"));
    expect(seps.length).toBeGreaterThanOrEqual(3);
  });
});
