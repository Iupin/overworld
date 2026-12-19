// A card's name and tags keep what was typed when the focus goes elsewhere: no Enter needed.
// Escape keeps the old value; blank or unchanged text does nothing; a refused rename closes
// the field and says why; a rename on its way survives a reload and the card going away.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Clip } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));
vi.mock("../api", () => ({
  normaliseClip: vi.fn(async () => {}),
  normaliseQueue: vi.fn(async () => []),
  setOpenClip: vi.fn(async () => {}),
  onClipLoudness: vi.fn(async () => () => {}),
  getTheme: vi.fn(async () => ({ gameId: null, dominant: "#1b1d23", accent: "#7aa2f7", surface: "#111318", text: "#f2f2f2", heroPath: null, coverPath: null, logoPath: null })),
  deleteClip: vi.fn(),
  renameClip: vi.fn(),
  revealClip: vi.fn(),
  setClipTags: vi.fn(),
  setClipFavourite: vi.fn(),
}));

import { renameClip, setClipTags } from "../api";
import ClipCard from "./ClipCard";
import ToastHost from "./ToastHost";

const clip = (id: number, name: string, over: Partial<Clip> = {}): Clip => ({
  id,
  path: `D:\\Clips\\Game\\${name}.mp4`,
  gameId: "steam:1",
  gameName: "Game",
  name,
  createdAt: 1_765_500_000,
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [],
  ...over,
});

function Cards({ clips, onChanged, onOpen = () => {} }: { clips: Clip[]; onChanged: (c: Clip) => void; onOpen?: (id: number) => void }) {
  return (
    <>
      <button type="button">Elsewhere</button>
      {clips.map((c) => (
        <ClipCard key={c.id} clip={c} allTags={[]} onOpen={onOpen} onChanged={onChanged} onDeleted={() => {}} />
      ))}
      <ToastHost />
    </>
  );
}

function setup(clips = [clip(1, "Boss run"), clip(2, "Chase")]) {
  const onChanged = vi.fn();
  const onOpen = vi.fn();
  const view = render(<Cards clips={clips} onChanged={onChanged} onOpen={onOpen} />);
  return { onChanged, onOpen, view };
}

const card = (name: string) => screen.getByRole("article", { name });
const nameField = () => screen.queryByRole("textbox", { name: "Clip name" });

/** A promise the test settles. */
function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

beforeEach(() => {
  vi.mocked(renameClip).mockReset();
  vi.mocked(setClipTags).mockReset();
});

describe("renaming a clip on its card", () => {
  it("renames when the user clicks away, once", async () => {
    vi.mocked(renameClip).mockImplementation(async (id, name) => clip(id, name));
    const user = userEvent.setup();
    const { onChanged } = setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}Final boss");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(renameClip).toHaveBeenCalledTimes(1);
    expect(renameClip).toHaveBeenCalledWith(1, "Final boss");
    await vi.waitFor(() => expect(onChanged).toHaveBeenCalledWith(clip(1, "Final boss")));
    expect(nameField()).toBeNull();
  });

  it("renames when Tab moves on, and when the window goes to the background", async () => {
    vi.mocked(renameClip).mockImplementation(async (id, name) => clip(id, name));
    const user = userEvent.setup();
    setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}Tabbed");
    await user.tab();
    expect(renameClip).toHaveBeenLastCalledWith(1, "Tabbed");
    await vi.waitFor(() => expect(nameField()).toBeNull());

    await user.click(within(card("Chase")).getByRole("button", { name: "Chase" }));
    await user.keyboard("{Control>}a{/Control}Alt tabbed");
    // The window losing the focus blurs the field (it keeps document.activeElement).
    fireEvent.blur(nameField()!);
    expect(renameClip).toHaveBeenLastCalledWith(2, "Alt tabbed");
    expect(renameClip).toHaveBeenCalledTimes(2);
  });

  it("does not rename twice for Enter and the blur after it", async () => {
    const pending = deferred<Clip>();
    vi.mocked(renameClip).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    const { onChanged } = setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}Once{Enter}");
    // Still saving: the field is read-only, and leaving it does not ask again.
    expect(nameField()).toHaveAttribute("readonly");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    await act(async () => pending.resolve(clip(1, "Once")));
    expect(renameClip).toHaveBeenCalledTimes(1);
    expect(onChanged).toHaveBeenCalledTimes(1);
    expect(nameField()).toBeNull();
  });

  it("does not reopen the field from the menu while a rename is still being saved", async () => {
    const pending = deferred<Clip>();
    vi.mocked(renameClip).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}Once{Enter}");
    await user.click(screen.getByRole("button", { name: "More actions for Boss run" }));
    await user.click(screen.getByRole("menuitem", { name: "Rename" }));
    // Still the field being saved, with what was typed (not reopened with the old name).
    expect(nameField()).toHaveValue("Once");
    expect(nameField()).toHaveAttribute("readonly");
    await act(async () => pending.resolve(clip(1, "Once")));
    expect(nameField()).toBeNull();
    expect(renameClip).toHaveBeenCalledTimes(1);
  });

  it("keeps the old name on Escape, also through the blur that follows", async () => {
    const user = userEvent.setup();
    setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    const field = nameField()!;
    await user.keyboard("{Control>}a{/Control}Nope{Escape}");
    fireEvent.blur(field);
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(renameClip).not.toHaveBeenCalled();
    expect(within(card("Boss run")).getByRole("button", { name: "Boss run" })).toBeInTheDocument();
  });

  it("changes nothing for empty, blank or unchanged text, and closes without an error", async () => {
    const user = userEvent.setup();
    setup();
    for (const typed of ["{Control>}a{/Control}{Backspace}", "{Control>}a{/Control}   ", "{End} "]) {
      await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
      await user.keyboard(typed);
      await user.click(screen.getByRole("button", { name: "Elsewhere" }));
      expect(nameField()).toBeNull();
    }
    expect(renameClip).not.toHaveBeenCalled();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("closes the field when the rename is refused, keeps the old name and says why", async () => {
    vi.mocked(renameClip).mockRejectedValue({ kind: "io", message: "the file is in use" });
    const user = userEvent.setup();
    const { onChanged } = setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}Taken");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(await within(card("Boss run")).findByRole("alert")).toHaveTextContent("the file is in use");
    expect(nameField()).toBeNull();
    expect(within(card("Boss run")).getByRole("button", { name: "Boss run" })).toBeInTheDocument();
    expect(onChanged).not.toHaveBeenCalled();
  });

  it("lets the click that left the field start renaming another card", async () => {
    const pending = deferred<Clip>();
    vi.mocked(renameClip).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    const { onChanged } = setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}First");
    await user.click(within(card("Chase")).getByRole("button", { name: "Chase" }));
    expect(renameClip).toHaveBeenCalledWith(1, "First");
    // The second card's field is open and has the focus.
    expect(within(card("Chase")).getByRole("textbox", { name: "Clip name" })).toHaveFocus();
    await act(async () => pending.resolve(clip(1, "First")));
    expect(onChanged).toHaveBeenCalledWith(clip(1, "First"));
    expect(within(card("Chase")).getByRole("textbox", { name: "Clip name" })).toHaveValue("Chase");
  });

  it("lets the click on the thumbnail play the clip while its rename is saved", async () => {
    const pending = deferred<Clip>();
    vi.mocked(renameClip).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    const { onChanged, onOpen } = setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}Kept");
    await user.click(screen.getByRole("button", { name: "Play Boss run" }));
    expect(onOpen).toHaveBeenCalledWith(1);
    await act(async () => pending.resolve(clip(1, "Kept")));
    expect(onChanged).toHaveBeenCalledWith(clip(1, "Kept"));
  });

  it("finishes a rename across a reload of the list (the same clip, new data)", async () => {
    const pending = deferred<Clip>();
    vi.mocked(renameClip).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    const { onChanged, view } = setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}Reloaded{Enter}");
    // library-changed reloads the list while the rename runs.
    view.rerender(<Cards clips={[clip(1, "Boss run", { favourite: true }), clip(2, "Chase")]} onChanged={onChanged} />);
    await act(async () => pending.resolve(clip(1, "Reloaded")));
    expect(onChanged).toHaveBeenCalledWith(clip(1, "Reloaded"));
    expect(nameField()).toBeNull();
  });

  it("finishes a rename after the card went away, and says so in a toast if it failed", async () => {
    const saved = deferred<Clip>();
    vi.mocked(renameClip).mockReturnValueOnce(saved.promise);
    const user = userEvent.setup();
    const { onChanged, view } = setup();
    await user.click(within(card("Boss run")).getByRole("button", { name: "Boss run" }));
    await user.keyboard("{Control>}a{/Control}Gone{Enter}");
    view.rerender(<Cards clips={[clip(2, "Chase")]} onChanged={onChanged} />);
    await act(async () => saved.resolve(clip(1, "Gone")));
    expect(onChanged).toHaveBeenCalledWith(clip(1, "Gone"));

    const refused = deferred<Clip>();
    vi.mocked(renameClip).mockReturnValueOnce(refused.promise);
    await user.click(within(card("Chase")).getByRole("button", { name: "Chase" }));
    await user.keyboard("{Control>}a{/Control}Nope{Enter}");
    view.rerender(<Cards clips={[]} onChanged={onChanged} />);
    await act(async () => refused.reject({ kind: "io", message: "the file is in use" }));
    expect(await screen.findByText("Could not rename the clip")).toBeInTheDocument();
    expect(screen.getByText("the file is in use")).toBeInTheDocument();
  });
});

describe("adding a tag on a card", () => {
  const tagField = (name: string) => within(card(name)).getByRole("combobox", { name: "Add tag" });

  it("adds the typed tag when the user clicks away, once", async () => {
    vi.mocked(setClipTags).mockImplementation(async (id, tags) => clip(id, "Boss run", { tags }));
    const user = userEvent.setup();
    const { onChanged } = setup();
    await user.type(tagField("Boss run"), "clutch");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(setClipTags).toHaveBeenCalledTimes(1);
    expect(setClipTags).toHaveBeenCalledWith(1, ["clutch"]);
    await vi.waitFor(() => expect(onChanged).toHaveBeenCalled());
    expect(tagField("Boss run")).toHaveValue("");
  });

  it("does not add twice for Enter and the blur after it", async () => {
    const pending = deferred<Clip>();
    vi.mocked(setClipTags).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    setup();
    await user.type(tagField("Boss run"), "clutch{Enter}");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    await act(async () => pending.resolve(clip(1, "Boss run", { tags: ["clutch"] })));
    expect(setClipTags).toHaveBeenCalledTimes(1);
  });

  it("drops the typed tag on Escape and adds nothing for blank text", async () => {
    const user = userEvent.setup();
    setup();
    await user.type(tagField("Boss run"), "nope{Escape}");
    expect(tagField("Boss run")).toHaveValue("");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    await user.type(tagField("Boss run"), "   ");
    await user.click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(setClipTags).not.toHaveBeenCalled();
  });

  it("removes a tag pressed while a typed tag is being added, keeping the added one", async () => {
    const first = deferred<Clip>();
    vi.mocked(setClipTags)
      .mockReturnValueOnce(first.promise)
      .mockImplementationOnce(async (id, tags) => clip(id, "Boss run", { tags }));
    const user = userEvent.setup();
    const onChanged = vi.fn();
    const view = render(<Cards clips={[clip(1, "Boss run", { tags: ["funny"] })]} onChanged={onChanged} />);
    await user.type(tagField("Boss run"), "clutch");
    // The press on × leaves the field (adding "clutch") and then removes "funny".
    await user.click(within(card("Boss run")).getByRole("button", { name: "Remove tag funny" }));
    expect(setClipTags).toHaveBeenCalledTimes(1);
    await act(async () => first.resolve(clip(1, "Boss run", { tags: ["funny", "clutch"] })));
    view.rerender(<Cards clips={[clip(1, "Boss run", { tags: ["funny", "clutch"] })]} onChanged={onChanged} />);
    await vi.waitFor(() => expect(setClipTags).toHaveBeenCalledTimes(2));
    expect(vi.mocked(setClipTags).mock.calls).toEqual([
      [1, ["funny", "clutch"]],
      [1, ["clutch"]],
    ]);
  });
});
