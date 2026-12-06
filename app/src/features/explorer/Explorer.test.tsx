import { act, fireEvent, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useBuffers } from "@/shared/buffers/buffersStore";
import { renderWorkspace } from "@/test-utils";

const tree = () => screen.findByRole("tree", { name: "Project files" });
const names = (t: HTMLElement) =>
  within(t)
    .getAllByRole("treeitem")
    .map((i) => i.textContent);
const item = (name: string) => screen.findByRole("treeitem", { name: new RegExp(`^${name}`) });

describe("Explorer (M2-02)", () => {
  it("lists folders first, lazily, and hides nothing it shouldn't", async () => {
    await renderWorkspace();
    const t = await tree();
    await within(t).findByText("main.tex");
    expect(names(t)).toEqual(["capítulos", "figuras", "antiguo.tex", "enlace", "externo.tex", "main.tex", "refs.bib"]);
    expect(within(t).queryByText("intro.tex")).not.toBeInTheDocument();
    fireEvent.click(await item("capítulos"));
    expect(await within(t).findByText("intro.tex")).toBeInTheDocument();
    expect(await item("intro.tex")).toHaveAttribute("aria-level", "2");
  });

  it("supports the keyboard tree pattern", async () => {
    await renderWorkspace();
    const first = await item("capítulos");
    first.focus();
    fireEvent.keyDown(first, { key: "ArrowRight" });
    expect(await item("intro.tex")).toBeInTheDocument();
    expect(first).toHaveAttribute("aria-expanded", "true");
    fireEvent.keyDown(first, { key: "ArrowDown" });
    expect(await item("intro.tex")).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(await item("intro.tex"), { key: "ArrowLeft" });
    expect(first).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(first, { key: "ArrowLeft" });
    expect(first).toHaveAttribute("aria-expanded", "false");
    fireEvent.keyDown(first, { key: "End" });
    expect(await item("refs.bib")).toHaveAttribute("aria-selected", "true");
  });

  it("creates a file in the selected folder and refuses a duplicate", async () => {
    await renderWorkspace();
    fireEvent.click(await item("capítulos"));
    fireEvent.click(screen.getByRole("button", { name: "New file" }));
    const dialog = await screen.findByRole("dialog", { name: "New file" });
    expect(dialog).toHaveTextContent("in capítulos");
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "intro.tex" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Something with that name already exists here.");
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "conclusión.tex" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await item("conclusión.tex")).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("renames with the \\input warning", async () => {
    await renderWorkspace();
    const main = await item("main.tex");
    main.focus();
    fireEvent.keyDown(main, { key: "F2" });
    const dialog = await screen.findByRole("dialog", { name: "Rename" });
    expect(dialog).toHaveTextContent("are not updated automatically");
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "tesis.tex" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Rename" }));
    expect(await item("tesis.tex")).toBeInTheDocument();
    expect(screen.queryByRole("treeitem", { name: /^main\.tex/ })).not.toBeInTheDocument();
  });

  it("deletes a folder after listing everything inside", async () => {
    await renderWorkspace();
    const folder = await item("capítulos");
    folder.focus();
    fireEvent.keyDown(folder, { key: "Delete" });
    const dialog = await screen.findByRole("dialog", { name: "Delete?" });
    const list = await within(dialog).findByRole("list", { name: "capítulos" });
    expect(
      within(list)
        .getAllByRole("listitem")
        .map((l) => l.textContent),
    ).toEqual(["capítulos", "capítulos/intro.tex", "capítulos/método.tex"]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete 3 item(s)" }));
    await screen.findByRole("treeitem", { name: /^figuras/ });
    expect(screen.queryByRole("treeitem", { name: /^capítulos/ })).not.toBeInTheDocument();
  });

  it("blocks deleting a folder with unsaved files and marks them", async () => {
    await renderWorkspace();
    act(() => useBuffers.getState().setDirty("capítulos/intro.tex", true));
    const folder = await item("capítulos");
    fireEvent.click(folder);
    expect(await screen.findByRole("img", { name: "unsaved changes" })).toBeInTheDocument();
    folder.focus();
    fireEvent.keyDown(folder, { key: "Delete" });
    const dialog = await screen.findByRole("dialog", { name: "Delete?" });
    expect(dialog).toHaveTextContent("Save or discard the unsaved changes");
    expect(dialog).toHaveTextContent("capítulos/intro.tex");
    expect(within(dialog).getByRole("button", { name: /^Delete/ })).toBeDisabled();
  });

  it("symlinks are listed but not editable", async () => {
    await renderWorkspace();
    const link = await item("enlace");
    expect(link).toHaveAttribute("title", "Symbolic link (not editable)");
    link.focus();
    fireEvent.keyDown(link, { key: "F2" });
    fireEvent.keyDown(link, { key: "Delete" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
