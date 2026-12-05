import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { App } from "./App";

describe("App", () => {
  it("renders the welcome view", () => {
    render(<App />);
    expect(screen.getByRole("heading", { level: 1, name: "LaTeX Editor" })).toBeInTheDocument();
  });
});
