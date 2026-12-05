import { fireEvent, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { renderApp } from "@/test-utils";

describe("Settings › Tools", () => {
  it("lists every tool with its state, version or reason", async () => {
    renderApp("/settings");
    const list = await screen.findByRole("list", { name: "Tools" });
    const items = within(list).getAllByRole("listitem");
    expect(items).toHaveLength(8);
    const biber = items.find((i) => i.textContent?.includes("biber"));
    expect(biber).toHaveTextContent("Not working");
    expect(biber).toHaveTextContent("lipo");
    expect(screen.getByText("/Library/TeX/texbin")).toBeInTheDocument();
    expect(screen.getByText("(detected automatically)")).toBeInTheDocument();
  });

  it("rejects a relative path and accepts an absolute one, then can reset", async () => {
    renderApp("/settings");
    await screen.findByRole("list", { name: "Tools" });
    const input = screen.getByLabelText("Custom TeX bin directory");
    fireEvent.change(input, { target: { value: "texbin" } });
    fireEvent.click(screen.getByRole("button", { name: "Use this directory" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The value isn't valid.");
    fireEvent.change(input, { target: { value: "/opt/texlive/bin" } });
    fireEvent.click(screen.getByRole("button", { name: "Use this directory" }));
    expect(await screen.findByText("(chosen by you)")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Use the default" }));
    expect(await screen.findByText("(detected automatically)")).toBeInTheDocument();
  });
});

describe("Welcome toolchain status", () => {
  it("says TeX is ready when latexmk and an engine work", async () => {
    renderApp("/");
    expect(await screen.findByText("TeX ready")).toBeInTheDocument();
  });

  it("explains a missing latexmk without blocking and links to setup", async () => {
    renderApp("/", {
      toolchain_detect: () => ({ texbinDir: null, source: "none", tools: [{ name: "latexmk", state: "missing" }] }),
    });
    expect(await screen.findByText(/couldn't find latexmk/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Set up tools" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Settings" })).toBeInTheDocument();
    expect(await screen.findByText("No TeX installation found.")).toBeInTheDocument();
  });
});
