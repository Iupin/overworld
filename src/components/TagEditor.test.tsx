// TagEditor on its own: in edit mode the typed text is added when the field loses the focus;
// the filter keeps its text (a live filter) and adds nothing on blur or Escape.

import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import TagEditor from "./TagEditor";

function renderEditor(mode: "edit" | "filter") {
  const onChange = vi.fn(() => true);
  const onDraftChange = vi.fn();
  render(
    <>
      <TagEditor tags={["funny"]} suggestions={["funny", "boss"]} onChange={onChange} label="Tags" mode={mode} onDraftChange={onDraftChange} />
      <button type="button">Elsewhere</button>
    </>,
  );
  return { onChange, onDraftChange, field: screen.getByRole("combobox", { name: "Tags" }) };
}

describe("TagEditor", () => {
  it("adds the typed text on blur in edit mode", async () => {
    const user = userEvent.setup();
    const { onChange, field } = renderEditor("edit");
    await user.type(field, "  clutch ");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(onChange).toHaveBeenCalledWith(["funny", "clutch"]);
    expect(field).toHaveValue("");
  });

  it("does not add a tag it already has (any case) on blur", async () => {
    const user = userEvent.setup();
    const { onChange, field } = renderEditor("edit");
    await user.type(field, "FUNNY");
    await user.tab();
    expect(onChange).not.toHaveBeenCalled();
    expect(field).toHaveValue("");
  });

  it("keeps the filter's text on blur and adds nothing", async () => {
    const user = userEvent.setup();
    const { onChange, onDraftChange, field } = renderEditor("filter");
    await user.type(field, "bo");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(onChange).not.toHaveBeenCalled();
    expect(field).toHaveValue("bo");
    expect(onDraftChange).toHaveBeenLastCalledWith("bo");
    // Escape is not the filter's either.
    await user.type(field, "{Escape}");
    expect(field).toHaveValue("bo");
  });
});
