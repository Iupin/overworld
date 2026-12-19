// TagEditor on its own: in edit mode the typed text is added when the field loses the focus;
// the filter keeps its text (a live filter) and adds nothing on blur or Escape.

import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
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

  it("removes a tag the library stored in another case while earlier changes are still saving", async () => {
    const answers: ((ok: boolean) => void)[] = [];
    const sent: string[][] = [];
    function Wrapper() {
      const [tags, setTags] = useState(["funny"]);
      return (
        <>
          <TagEditor
            tags={tags}
            suggestions={[]}
            label="Tags"
            onChange={async (next) => {
              sent.push(next);
              const ok = await new Promise<boolean>((resolve) => answers.push(resolve));
              // The library keeps tags in lower case.
              if (ok) setTags(next.map((t) => t.toLowerCase()));
              return ok;
            }}
          />
          <button type="button">Elsewhere</button>
        </>
      );
    }
    const user = userEvent.setup();
    render(<Wrapper />);
    await user.type(screen.getByRole("combobox", { name: "Tags" }), "Boss");
    // Leaving the field adds "Boss"; the × on "funny" waits for it.
    await user.click(screen.getByRole("button", { name: "Remove tag funny" }));
    await act(async () => answers[0](true));
    expect(sent[1]).toEqual(["Boss"]);
    // While that removal saves, × on the shown "boss".
    await user.click(screen.getByRole("button", { name: "Remove tag boss" }));
    await act(async () => answers[1](true));
    expect(sent[2]).toEqual([]);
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
