import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Clip, ClipLoudnessEvent, Settings } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

vi.mock("../api", () => ({
  normaliseClip: vi.fn(async () => {}),
  normaliseQueue: vi.fn(async () => []),
  setOpenClip: vi.fn(async () => {}),
  onClipLoudness: vi.fn(async () => () => {}),
  // Game artwork for the icons: none cached (the default theme).
  getTheme: vi.fn(async () => ({ gameId: null, dominant: "#1b1d23", accent: "#7aa2f7", surface: "#111318", text: "#f2f2f2", heroPath: null, coverPath: null, logoPath: null })),
  listClips: vi.fn(),
  listScreenshots: vi.fn(async () => []),
  listTags: vi.fn(),
  getSettings: vi.fn(),
  renameClip: vi.fn(),
  setClipTags: vi.fn(),
  setClipMix: vi.fn(),
  deleteClip: vi.fn(),
  revealClip: vi.fn(),
  rescanLibrary: vi.fn(),
  onClipSaved: vi.fn(),
  onLibraryChanged: vi.fn(),
}));

// The Editor itself is tested in src/editor; here only how the Library opens and closes it.
vi.mock("../editor/Editor", () => ({
  default: ({
    clip,
    onClose,
    onExported,
  }: {
    clip: Clip;
    onClose: (r: { draftKept: boolean; saveError?: string; keptAsNew?: { message: string; clipId: number | null } }) => void;
    onExported?: (c: Clip, r: { replaced: boolean; notNormalised?: boolean }) => void;
  }) => (
    <div role="region" aria-label={`Editing ${clip.name}`}>
      <button type="button" onClick={() => onClose({ draftKept: true })}>
        Back
      </button>
      <button type="button" onClick={() => onClose({ draftKept: false, saveError: "disk full" })}>
        Leave without saving
      </button>
      <button
        type="button"
        onClick={() =>
          onClose({ draftKept: false, keptAsNew: { message: 'The original could not be moved; saved as a new clip, "Chase (edited)".', clipId: 900 } })
        }
      >
        Kept as new
      </button>
      <button type="button" onClick={() => onExported?.({ ...clip, id: 900, name: `${clip.name} (edited)` }, { replaced: false })}>
        Export as new
      </button>
      <button type="button" onClick={() => onExported?.({ ...clip, name: "Renamed", durationMs: 5000 }, { replaced: true })}>
        Export and replace
      </button>
      <button
        type="button"
        onClick={() => onExported?.({ ...clip, id: 901, name: `${clip.name} (loud)`, loudness: null }, { replaced: false, notNormalised: true })}
      >
        Export not normalised
      </button>
    </div>
  ),
}));

import {
  deleteClip,
  getSettings,
  listClips,
  listTags,
  onClipSaved,
  onLibraryChanged,
  renameClip,
  rescanLibrary,
  onClipLoudness,
  setOpenClip,
  revealClip,
  setClipTags,
  normaliseClip,
} from "../api";
import { NORMALISE_WAIT_MS } from "../components/Player";
import Library from "./Library";

const clip = (over: Partial<Clip> & Pick<Clip, "id" | "name">): Clip => ({
  path: `D:\\Clips\\Hades\\${over.name}.mp4`,
  gameId: "steam:1145360",
  gameName: "Hades",
  createdAt: 1_765_500_000,
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: `C:\\Data\\thumbs\\${over.id}.jpg`,
  favourite: false,
  tags: [],
  tracks: [
    { index: 1, label: "Game", inMix: true },
    { index: 2, label: "Microphone", inMix: true },
  ],
  ...over,
});

const bossRun = clip({ id: 1, name: "Boss run", tags: ["funny"], createdAt: 1_765_500_300 });
const chase = clip({ id: 2, name: "Chase", durationMs: 65_000, createdAt: 1_765_500_200 });
const halo = clip({
  id: 3,
  name: "Warthog",
  gameId: "steam:1240440",
  gameName: "Halo",
  createdAt: 1_765_500_100,
});

let clipSaved: (c: Clip) => void;
let libraryChanged: () => void;

const cardNames = () => screen.getAllByRole("article").map((a) => a.getAttribute("aria-label"));

async function renderLibrary(gameId: string | null = null, onLibraryMutated = vi.fn()) {
  render(<Library gameId={gameId} onLibraryMutated={onLibraryMutated} />);
  await screen.findAllByRole("article");
}

describe("Library", () => {
  beforeEach(() => {
    vi.mocked(listClips).mockReset().mockResolvedValue([bossRun, chase, halo]);
    vi.mocked(listTags).mockReset().mockResolvedValue(["funny", "boss fight"]);
    vi.mocked(getSettings).mockReset().mockResolvedValue({ hotkey: "Ctrl+Shift+S" } as Settings);
    vi.mocked(renameClip).mockReset();
    vi.mocked(setClipTags).mockReset();
    vi.mocked(deleteClip).mockReset().mockResolvedValue(undefined);
    vi.mocked(revealClip).mockReset().mockResolvedValue(undefined);
    vi.mocked(rescanLibrary).mockReset().mockResolvedValue([bossRun, chase, halo]);
    vi.mocked(onClipSaved)
      .mockReset()
      .mockImplementation(async (h) => {
        clipSaved = h;
        return () => {};
      });
    vi.mocked(onLibraryChanged)
      .mockReset()
      .mockImplementation(async (h) => {
        libraryChanged = h;
        return () => {};
      });
  });

  it("renders a card per clip, newest first, with duration and tags", async () => {
    await renderLibrary();
    expect(cardNames()).toEqual(["Boss run", "Chase", "Warthog"]);
    const card = screen.getByRole("article", { name: "Chase" });
    expect(within(card).getByText("1:05")).toBeInTheDocument();
    const thumb = screen.getByRole("button", { name: "Play Boss run" }).querySelector("img");
    expect(thumb).toHaveAttribute(
      "src",
      // versioned by the clip's size and length (a changed file gets a fresh image)
      `http://asset.localhost/${encodeURIComponent("C:\\Data\\thumbs\\1.jpg")}?v=1000-${bossRun.durationMs}`,
    );
    expect(within(screen.getByRole("article", { name: "Boss run" })).getByText("funny")).toBeInTheDocument();
  });

  it("shows only the selected game's clips", async () => {
    await renderLibrary("steam:1240440");
    expect(cardNames()).toEqual(["Warthog"]);
  });

  it("filters by text and sorts by the chosen key", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.selectOptions(screen.getByLabelText("Sort"), "Name (A–Z)");
    expect(cardNames()).toEqual(["Boss run", "Chase", "Warthog"]);
    await user.selectOptions(screen.getByLabelText("Sort"), "Longest");
    expect(cardNames()[0]).toBe("Chase");
    await user.type(screen.getByLabelText("Search"), "WART");
    expect(cardNames()).toEqual(["Warthog"]);
  });

  it("filters by tag", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.type(screen.getByLabelText("Filter by tag"), "funny{Enter}");
    expect(cardNames()).toEqual(["Boss run"]);
    const filters = screen.getByRole("search", { name: "Filters" });
    await user.click(within(filters).getByRole("button", { name: "Remove tag funny" }));
    expect(cardNames()).toHaveLength(3);
  });

  it("applies a tag picked from the suggestions at once", async () => {
    await renderLibrary();
    const input = screen.getByLabelText("Filter by tag");
    await vi.waitFor(() => expect(document.querySelector("datalist option[value='funny']")).not.toBeNull());
    // Picking a suggestion (click or keyboard) replaces the field's text in one step.
    fireEvent.change(input, { target: { value: "funny" } });
    expect(cardNames()).toEqual(["Boss run"]);
    const filters = screen.getByRole("search", { name: "Filters" });
    expect(within(filters).getByRole("button", { name: "Remove tag funny" })).toBeInTheDocument();
    expect(input).toHaveValue("");
  });

  it("filters live as the user types, and clearing the field removes the filter", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const input = screen.getByLabelText("Filter by tag");
    await user.type(input, "fun");
    expect(cardNames()).toEqual(["Boss run"]);
    // Typing does not turn the text into a tag by itself.
    const filters = screen.getByRole("search", { name: "Filters" });
    expect(within(filters).queryByRole("button", { name: /^Remove tag/ })).toBeNull();
    await user.type(input, "zz");
    expect(screen.getByText("No clips match.")).toBeInTheDocument();
    await user.clear(input);
    expect(cardNames()).toHaveLength(3);
  });

  it("Enter completes typed text to the one matching tag and otherwise keeps the text", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const input = screen.getByLabelText("Filter by tag");
    await vi.waitFor(() => expect(document.querySelector("datalist option[value='funny']")).not.toBeNull());
    await user.type(input, "FUN{Enter}");
    const filters = screen.getByRole("search", { name: "Filters" });
    expect(within(filters).getByRole("button", { name: "Remove tag funny" })).toBeInTheDocument();
    expect(input).toHaveValue("");
    expect(cardNames()).toEqual(["Boss run"]);

    // Text that matches no tag stays as typed (still filtering live); nothing else happens.
    await user.type(input, "nothing{Enter}");
    expect(input).toHaveValue("nothing");
    expect(within(filters).getAllByRole("button", { name: /^Remove tag/ })).toHaveLength(1);
    expect(screen.getByText("No clips match.")).toBeInTheDocument();
  });

  it("commits a rename on Enter", async () => {
    vi.mocked(renameClip).mockResolvedValue({ ...chase, name: "Best chase" });
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Chase" }));
    const input = screen.getByLabelText("Clip name");
    await user.clear(input);
    await user.type(input, "Best chase{Enter}");
    expect(renameClip).toHaveBeenCalledWith(2, "Best chase");
    expect(await screen.findByRole("article", { name: "Best chase" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Clip name")).not.toBeInTheDocument();
  });

  it("cancels a rename on Escape", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Chase" }));
    await user.type(screen.getByLabelText("Clip name"), " nope{Escape}");
    expect(renameClip).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("Clip name")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Chase" })).toBeInTheDocument();
  });

  it("shows a rename error after closing the field, with the old name kept", async () => {
    vi.mocked(renameClip).mockRejectedValue({ kind: "io", message: "file is in use" });
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Chase" }));
    await user.type(screen.getByLabelText("Clip name"), "!{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("file is in use");
    // Never trapped in the field: it closes and the old name stays.
    expect(screen.queryByLabelText("Clip name")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Chase" })).toBeInTheDocument();
  });

  it("adds a tag on Enter via setClipTags", async () => {
    vi.mocked(setClipTags).mockResolvedValue({ ...bossRun, tags: ["funny", "boss"] });
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Boss run" });
    await user.type(within(card).getByLabelText("Add tag"), "Boss{Enter}");
    expect(setClipTags).toHaveBeenCalledWith(1, ["funny", "Boss"]);
    expect(await within(card).findByText("boss")).toBeInTheDocument();
    expect(within(card).getByLabelText("Add tag")).toHaveValue("");
  });

  it("adds a tag on comma and offers existing tags", async () => {
    vi.mocked(setClipTags).mockResolvedValue({ ...chase, tags: ["clutch"] });
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    const input = within(card).getByLabelText("Add tag");
    const options = [...(input as HTMLInputElement).list!.options].map((o) => o.value);
    expect(options).toEqual(["funny", "boss fight"]);
    await user.type(input, "clutch,");
    expect(setClipTags).toHaveBeenCalledWith(2, ["clutch"]);
  });

  it("removes a tag on ×", async () => {
    vi.mocked(setClipTags).mockResolvedValue({ ...bossRun, tags: [] });
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Boss run" });
    await user.click(within(card).getByRole("button", { name: "Remove tag funny" }));
    expect(setClipTags).toHaveBeenCalledWith(1, []);
  });

  it("deletes only after confirmation", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    await user.click(within(card).getByRole("button", { name: "Delete" }));
    expect(deleteClip).not.toHaveBeenCalled();
    const confirm = within(card).getByRole("group", { name: "Confirm delete" });
    // Not every drive has a Recycle Bin (network shares, some removable drives).
    expect(confirm).toHaveTextContent("Delete this clip? It goes to the Recycle Bin if the drive has one.");
    expect(within(card).queryByText(/Move to Recycle Bin/)).not.toBeInTheDocument();
    await user.click(within(card).getByRole("button", { name: "Cancel" }));
    expect(deleteClip).not.toHaveBeenCalled();

    await user.click(within(card).getByRole("button", { name: "Delete" }));
    await user.click(within(card).getByRole("button", { name: "Delete" }));
    expect(deleteClip).toHaveBeenCalledWith(2);
    await vi.waitFor(() => expect(cardNames()).toEqual(["Boss run", "Warthog"]));
  });

  it("reloads tags and reports the change after a delete", async () => {
    const onLibraryMutated = vi.fn();
    const user = userEvent.setup();
    await renderLibrary(null, onLibraryMutated);
    await vi.waitFor(() => expect(listTags).toHaveBeenCalledTimes(1));
    const card = screen.getByRole("article", { name: "Boss run" });
    await user.click(within(card).getByRole("button", { name: "Delete" }));
    await user.click(within(card).getByRole("button", { name: "Delete" }));
    await vi.waitFor(() => expect(onLibraryMutated).toHaveBeenCalled());
    expect(listTags).toHaveBeenCalledTimes(2);
  });

  it("keeps the card and the confirmation when the delete fails", async () => {
    vi.mocked(deleteClip).mockRejectedValue({ kind: "io", message: "file is in use" });
    const onLibraryMutated = vi.fn();
    const user = userEvent.setup();
    await renderLibrary(null, onLibraryMutated);
    const card = screen.getByRole("article", { name: "Chase" });
    await user.click(within(card).getByRole("button", { name: "Delete" }));
    await user.click(within(card).getByRole("button", { name: "Delete" }));
    expect(await within(card).findByRole("alert")).toHaveTextContent("file is in use");
    expect(within(card).getByRole("button", { name: "Delete" })).toBeEnabled();
    expect(cardNames()).toEqual(["Boss run", "Chase", "Warthog"]);
    expect(onLibraryMutated).not.toHaveBeenCalled();
  });

  it("keeps the typed tag and the old tags when setClipTags fails", async () => {
    vi.mocked(setClipTags).mockRejectedValue({ kind: "db", message: "database is locked" });
    const user = userEvent.setup();
    await renderLibrary();
    await vi.waitFor(() => expect(listTags).toHaveBeenCalledTimes(1));
    const card = screen.getByRole("article", { name: "Boss run" });
    await user.type(within(card).getByLabelText("Add tag"), "Boss{Enter}");
    expect(await within(card).findByRole("alert")).toHaveTextContent("database is locked");
    expect(within(card).getByLabelText("Add tag")).toHaveValue("Boss");
    expect(within(card).getByText("funny")).toBeInTheDocument();
    expect(within(card).queryByText("Boss")).not.toBeInTheDocument();
    expect(listTags).toHaveBeenCalledTimes(1);
  });

  it("reloads the known tags after the tags change", async () => {
    vi.mocked(setClipTags).mockResolvedValue({ ...bossRun, tags: [] });
    const user = userEvent.setup();
    await renderLibrary();
    await vi.waitFor(() => expect(listTags).toHaveBeenCalledTimes(1));
    const card = screen.getByRole("article", { name: "Boss run" });
    await user.click(within(card).getByRole("button", { name: "Remove tag funny" }));
    await vi.waitFor(() => expect(listTags).toHaveBeenCalledTimes(2));
  });

  it("keeps the rename error shown after clicking away, until the next rename", async () => {
    vi.mocked(renameClip).mockRejectedValue({ kind: "io", message: "file is in use" });
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    await user.click(within(card).getByRole("button", { name: "Chase" }));
    await user.type(within(card).getByLabelText("Clip name"), "!");
    await user.click(screen.getByRole("heading", { name: "Library" }));
    expect(await within(card).findByRole("alert")).toHaveTextContent("file is in use");
    expect(within(card).queryByLabelText("Clip name")).not.toBeInTheDocument();
    await user.click(screen.getByRole("heading", { name: "Library" }));
    expect(within(card).getByRole("alert")).toBeInTheDocument();
    // Escape on the next rename clears it.
    await user.click(within(card).getByRole("button", { name: "Chase" }));
    await user.keyboard("{Escape}");
    expect(within(card).queryByRole("alert")).not.toBeInTheDocument();
    expect(renameClip).toHaveBeenCalledTimes(1);
  });

  it("shows the clip in its folder", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    await user.click(within(card).getByRole("button", { name: "Show in folder" }));
    expect(revealClip).toHaveBeenCalledWith(2);
  });

  it("opens the player with a tick box per track and closes it on Escape", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Chase" }));
    const dialog = screen.getByRole("dialog", { name: "Chase" });
    const audio = within(dialog).getByRole("group", { name: "Audio in this clip" });
    expect(within(audio).getAllByRole("checkbox")).toHaveLength(2);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("opens the Editor from the player and from the clip menu; Back returns to the player", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Chase" }));
    await user.click(within(screen.getByRole("dialog", { name: "Chase" })).getByRole("button", { name: "Edit" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Editing Chase" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Back" }));
    const dialog = screen.getByRole("dialog", { name: "Chase" });
    expect(within(dialog).getByRole("status")).toHaveTextContent("kept as a draft");
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "More actions for Warthog" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    expect(screen.getByRole("region", { name: "Editing Warthog" })).toBeInTheDocument();
  });

  it("says the edit is kept as a draft with a toast when leaving the Editor", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    await user.click(screen.getByRole("button", { name: "Back" }));
    expect(screen.getByText("Edit saved as a draft")).toBeInTheDocument();
    // Not inside the library section: its other content is hidden (visibility) under the Player.
    expect(screen.getByText("Edit saved as a draft").closest(".ow-library")).toBeNull();
  });

  it("says plainly when the edit could not be kept as a draft", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    await user.click(screen.getByRole("button", { name: "Leave without saving" }));
    const dialog = screen.getByRole("dialog", { name: "Chase" });
    expect(within(dialog).getByRole("status")).toHaveTextContent("Your edit could not be saved as a draft: disk full");
  });

  it("a replace kept as a new clip: says so (not a draft), reloads the list and opens the new clip", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    vi.mocked(listClips).mockClear();
    vi.mocked(listClips).mockResolvedValue([bossRun, chase, halo, { ...chase, id: 900, name: "Chase (edited)" }]);
    await user.click(screen.getByRole("button", { name: "Kept as new" }));
    expect(screen.getByText("Saved as a new clip")).toBeInTheDocument();
    expect(screen.getByText('The original could not be moved; saved as a new clip, "Chase (edited)".')).toBeInTheDocument();
    expect(screen.queryByText("Edit saved as a draft")).not.toBeInTheDocument();
    await waitFor(() => expect(listClips).toHaveBeenCalled());
    const opened = await screen.findByRole("dialog", { name: "Chase (edited)" });
    expect(within(opened).queryByText(/kept as a draft/)).not.toBeInTheDocument();
  });

  it("a replace kept as a new clip still opens when a hotkey save lands before the reload", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    let release: (list: Clip[]) => void = () => {};
    vi.mocked(listClips).mockImplementation(() => new Promise((r) => (release = r)));
    await user.click(screen.getByRole("button", { name: "Kept as new" }));
    // A new list without the kept clip, made by the save's upsert, not by a load.
    const fresh = clip({ id: 9, name: "Fresh", createdAt: 1_765_600_000 });
    act(() => clipSaved(fresh));
    await act(async () => release([fresh, bossRun, chase, halo, { ...chase, id: 900, name: "Chase (edited)" }]));
    expect(await screen.findByRole("dialog", { name: "Chase (edited)" })).toBeInTheDocument();
  });

  it("after an export as a new clip: toast, the new clip is listed and opens in the Player", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    await user.click(screen.getByRole("button", { name: "Export as new" }));
    expect(screen.queryByRole("region", { name: /Editing/ })).not.toBeInTheDocument();
    expect(screen.getByRole("dialog", { name: "Chase (edited)" })).toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Chase (edited)" })).toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Chase" })).toBeInTheDocument();
    expect(screen.getByText("Edited clip saved")).toBeInTheDocument();
    expect(screen.getByText("Edited clip saved").closest(".ow-library")).toBeNull();
  });

  it("after an export whose sound could not be normalised: the toast says so and where to do it", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    await user.click(screen.getByRole("button", { name: "Export not normalised" }));
    const toast = document.querySelector(".ow-toast") as HTMLElement;
    expect(toast).toHaveTextContent("Edited clip saved");
    expect(toast).toHaveTextContent("Chase (loud). Its sound could not be normalised now; Normalise loudness is in its menu.");
  });

  it("after a replacing export: the clip is updated in place and opens in the Player", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    await user.click(screen.getByRole("button", { name: "Export and replace" }));
    expect(screen.getByRole("dialog", { name: "Renamed" })).toBeInTheDocument();
    expect(screen.queryByRole("article", { name: "Chase" })).not.toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Renamed" })).toBeInTheDocument();
    expect(screen.getByText("Clip replaced")).toBeInTheDocument();
  });

  it("announces the editor's toast inside the Player (a modal), where a screen reader still hears it", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    await user.click(screen.getByRole("menuitem", { name: "Edit" }));
    await user.click(screen.getByRole("button", { name: "Export and replace" }));
    const player = screen.getByRole("dialog", { name: "Renamed" });
    await waitFor(() => expect(player.querySelector("[aria-live=polite]")).toHaveTextContent("Clip replaced. Renamed"));
    // The visible toast does not announce a second time.
    expect(screen.getByText("Clip replaced").closest("[role=status]")).toBeNull();
  });

  // ---- the clip menu ----

  const menuItems = () => within(screen.getByRole("menu")).getAllByRole("menuitem").map((i) => i.textContent);

  it("opens the clip menu on right-click with every action, and Escape closes it", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 50 });
    act(() => {
      card.dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(true);
    expect(screen.getByRole("menu", { name: "Actions for Chase" })).toBeInTheDocument();
    expect(menuItems()).toEqual(["Play", "Edit", "Rename", "Edit tags", "Add to favourites", "Normalise loudness", "Show in folder", "Delete"]);
    expect(screen.getByRole("menuitem", { name: "Play" })).toHaveFocus();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(card).toHaveFocus();
  });

  it("opens the clip menu from the keyboard and moves through it with the arrow keys", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    card.focus();
    await user.keyboard("{Shift>}{F10}{/Shift}");
    expect(screen.getByRole("menuitem", { name: "Play" })).toHaveFocus();
    await user.keyboard("{ArrowDown}{ArrowDown}");
    expect(screen.getByRole("menuitem", { name: "Rename" })).toHaveFocus();
    await user.keyboard("{ArrowUp}{ArrowUp}{ArrowUp}");
    expect(screen.getByRole("menuitem", { name: "Delete" })).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(within(card).getByRole("group", { name: "Confirm delete" })).toBeInTheDocument();
    expect(deleteClip).not.toHaveBeenCalled();

    await user.click(within(card).getByRole("button", { name: "Cancel" }));
    card.focus();
    await user.keyboard("{ContextMenu}");
    expect(screen.getByRole("menu", { name: "Actions for Chase" })).toBeInTheDocument();
  });

  it("keeps the clip menu where it is on a right-click inside it", async () => {
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    act(() => {
      card.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 50 }));
    });
    const menu = screen.getByRole("menu", { name: "Actions for Chase" });
    expect(menu.style.left).toBe("40px");
    const inside = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 300, clientY: 400 });
    act(() => {
      screen.getByRole("menuitem", { name: "Rename" }).dispatchEvent(inside);
    });
    expect(inside.defaultPrevented).toBe(true);
    expect(screen.getByRole("menu", { name: "Actions for Chase" })).toBe(menu);
    expect(menu.style.left).toBe("40px");
    expect(menu.style.top).toBe("50px");
  });

  it("closes the clip menu on a click outside it", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "More actions for Chase" }));
    expect(screen.getByRole("menu")).toBeInTheDocument();
    await user.click(screen.getByRole("heading", { name: "Library" }));
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
  });

  it("runs each menu action through the card's own code path", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    const choose = async (label: string) => {
      await user.click(within(card).getByRole("button", { name: "More actions for Chase" }));
      await user.click(screen.getByRole("menuitem", { name: label }));
    };

    await choose("Show in folder");
    expect(revealClip).toHaveBeenCalledWith(2);

    await choose("Rename");
    expect(within(card).getByLabelText("Clip name")).toHaveFocus();
    await user.keyboard("{Escape}");

    await choose("Edit tags");
    expect(within(card).getByLabelText("Add tag")).toHaveFocus();

    await choose("Delete");
    await user.click(within(within(card).getByRole("group", { name: "Confirm delete" })).getByRole("button", { name: "Delete" }));
    expect(deleteClip).toHaveBeenCalledWith(2);
    await vi.waitFor(() => expect(cardNames()).toEqual(["Boss run", "Warthog"]));

    const boss = screen.getByRole("article", { name: "Boss run" });
    await user.click(within(boss).getByRole("button", { name: "More actions for Boss run" }));
    await user.click(screen.getByRole("menuitem", { name: "Play" }));
    expect(screen.getByRole("dialog", { name: "Boss run" })).toBeInTheDocument();
  });

  it("keeps the system menu inside a card's text fields", async () => {
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    act(() => {
      within(card).getByLabelText("Add tag").dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(false);
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
  });

  it("shows Delete on every card without hovering, and the Delete key asks to delete", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    for (const card of screen.getAllByRole("article")) {
      expect(within(card).getByRole("button", { name: "Delete" })).toBeVisible();
    }
    const card = screen.getByRole("article", { name: "Warthog" });
    card.focus();
    await user.keyboard("{Delete}");
    const confirm = within(card).getByRole("group", { name: "Confirm delete" });
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    expect(deleteClip).toHaveBeenCalledWith(3);
  });

  it("the Delete key in a card's text field does not ask to delete", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const card = screen.getByRole("article", { name: "Chase" });
    await user.type(within(card).getByLabelText("Add tag"), "ab{ArrowLeft}{Delete}");
    expect(within(card).queryByRole("group", { name: "Confirm delete" })).not.toBeInTheDocument();
  });

  it("deletes from the player after confirmation and closes it", async () => {
    const onLibraryMutated = vi.fn();
    const user = userEvent.setup();
    await renderLibrary(null, onLibraryMutated);
    await user.click(screen.getByRole("button", { name: "Play Chase" }));
    const dialog = screen.getByRole("dialog", { name: "Chase" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(deleteClip).not.toHaveBeenCalled();
    const confirm = within(dialog).getByRole("group", { name: "Confirm delete" });
    expect(confirm).toHaveTextContent("Delete this clip? It goes to the Recycle Bin if the drive has one.");
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    expect(deleteClip).toHaveBeenCalledWith(2);
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(cardNames()).toEqual(["Boss run", "Warthog"]);
    expect(onLibraryMutated).toHaveBeenCalled();
  });

  it("shows the empty state with the hotkey from settings", async () => {
    vi.mocked(listClips).mockResolvedValue([]);
    render(<Library gameId={null} />);
    expect(
      await screen.findByText("No clips yet. Press Ctrl+Shift+S in a game to save one."),
    ).toBeInTheDocument();
  });

  it("says when no clip matches the filters", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.type(screen.getByLabelText("Search"), "zzz");
    expect(screen.getByText("No clips match.")).toBeInTheDocument();
  });

  it("shows an error when the clips cannot be loaded", async () => {
    vi.mocked(listClips).mockRejectedValue({ kind: "db", message: "database is locked" });
    render(<Library gameId={null} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("database is locked");
  });

  it("adds a card when a clip-saved event arrives", async () => {
    await renderLibrary();
    await vi.waitFor(() => expect(onClipSaved).toHaveBeenCalled());
    act(() => clipSaved(clip({ id: 9, name: "Fresh", createdAt: 1_765_600_000 })));
    expect(cardNames()).toEqual(["Fresh", "Boss run", "Chase", "Warthog"]);
  });

  it("keeps a clip saved while the first list is still loading", async () => {
    let resolveList!: (clips: Clip[]) => void;
    vi.mocked(listClips).mockReturnValue(new Promise((r) => (resolveList = r)));
    render(<Library gameId={null} />);
    await vi.waitFor(() => expect(onClipSaved).toHaveBeenCalled());
    act(() => clipSaved(clip({ id: 9, name: "Fresh", createdAt: 1_765_600_000 })));
    await act(async () => resolveList([bossRun]));
    expect(cardNames()).toEqual(["Fresh", "Boss run"]);
  });

  it("reloads on library-changed", async () => {
    await renderLibrary();
    await vi.waitFor(() => expect(onLibraryChanged).toHaveBeenCalled());
    vi.mocked(listClips).mockResolvedValue([chase]);
    act(() => libraryChanged());
    await vi.waitFor(() => expect(cardNames()).toEqual(["Chase"]));
  });

  it("keeps the clips and shows an error when the rescan on focus fails", async () => {
    const onLibraryMutated = vi.fn();
    await renderLibrary(null, onLibraryMutated);
    vi.mocked(rescanLibrary).mockRejectedValue({ kind: "io", message: "clips folder is unavailable" });
    fireEvent.focus(window);
    expect(await screen.findByRole("alert")).toHaveTextContent("clips folder is unavailable");
    expect(cardNames()).toEqual(["Boss run", "Chase", "Warthog"]);
    expect(onLibraryMutated).not.toHaveBeenCalled();
  });

  it("rescans the library when the window gets focus", async () => {
    const onLibraryMutated = vi.fn();
    await renderLibrary(null, onLibraryMutated);
    vi.mocked(rescanLibrary).mockResolvedValue([halo]);
    fireEvent.focus(window);
    expect(rescanLibrary).toHaveBeenCalled();
    await vi.waitFor(() => expect(cardNames()).toEqual(["Warthog"]));
    expect(onLibraryMutated).toHaveBeenCalled();
  });
  it("tells the backend which clip is open, so it is not normalised meanwhile", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(null));
    await user.click(screen.getByRole("button", { name: "Play Chase" }));
    await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(2));
    await user.keyboard("{Escape}");
    await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(null));
  });

  describe("a Player closed while it waits for its normalisation (F3)", () => {
    async function normaliseThenClose() {
      const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
      await renderLibrary();
      await user.click(screen.getByRole("button", { name: "Play Chase" }));
      await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(2));
      await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Normalise" }));
      await vi.waitFor(() => expect(normaliseClip).toHaveBeenCalledWith(2, true));
      await user.keyboard("{Escape}");
      await vi.waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
      await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(null));
      return user;
    }

    it("leaves no clip open once its wait times out, as an ordinary close does", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        await normaliseThenClose();
        await act(async () => {
          vi.advanceTimersByTime(NORMALISE_WAIT_MS);
        });
        await act(async () => {});
        expect(setOpenClip).toHaveBeenLastCalledWith(null);
      } finally {
        vi.useRealTimers();
      }
    });

    it("keeps another clip opened meanwhile protected when the wait times out", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        const user = await normaliseThenClose();
        await user.click(screen.getByRole("button", { name: "Play Boss run" }));
        await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(1));
        await act(async () => {
          vi.advanceTimersByTime(NORMALISE_WAIT_MS);
        });
        await act(async () => {});
        expect(setOpenClip).toHaveBeenLastCalledWith(1);
      } finally {
        vi.useRealTimers();
      }
    });
  });

  it("shows a normalisation the user asked for from a card that failed as an error toast", async () => {
    let send: ((e: ClipLoudnessEvent) => void) | null = null;
    vi.mocked(onClipLoudness).mockImplementation(async (h) => {
      send = h;
      return () => {};
    });
    await renderLibrary();
    await vi.waitFor(() => expect(send).not.toBeNull());
    // One saved clip's background job failing says nothing (it is retried by asking again).
    act(() => send!({ clipId: 2, phase: "failed", message: "[normalise-check] Off.", asked: false }));
    expect(document.querySelector(".ow-toast-error")).toBeNull();
    act(() => send!({ clipId: 2, phase: "failed", message: "[normalise-check] The result was off; the clip was not changed.", asked: true }));
    const toast = document.querySelector(".ow-toast-error") as HTMLElement;
    expect(toast).toHaveTextContent("Could not normalise the loudness");
    expect(toast).toHaveTextContent("Chase: The result was off; the clip was not changed.");
  });

  it("tells the user why a normalisation they asked for from a card has to wait", async () => {
    let send: ((e: ClipLoudnessEvent) => void) | null = null;
    vi.mocked(onClipLoudness).mockImplementation(async (h) => {
      send = h;
      return () => {};
    });
    await renderLibrary();
    await vi.waitFor(() => expect(send).not.toBeNull());
    // A saved clip's background job waiting says nothing.
    act(() => send!({ clipId: 2, phase: "queued", message: "This clip is in use; it will be normalised later.", asked: false }));
    expect(document.querySelector(".ow-toast")).toBeNull();
    act(() => send!({ clipId: 2, phase: "queued", message: null, asked: true }));
    expect(document.querySelector(".ow-toast")).toBeNull();
    act(() => send!({ clipId: 2, phase: "queued", message: "This clip is in use; it will be normalised later.", asked: true }));
    const toast = document.querySelector(".ow-toast") as HTMLElement;
    expect(toast).toHaveTextContent("Not normalised yet");
    expect(toast).toHaveTextContent("Chase: This clip is in use; it will be normalised later.");
    // The retries over the next hour say the same: no new toast for each (N4).
    act(() => send!({ clipId: 2, phase: "running", message: null, asked: true }));
    act(() => send!({ clipId: 2, phase: "queued", message: "This clip is in use; it will be normalised later.", asked: true }));
    act(() => send!({ clipId: 2, phase: "dropped", message: "This clip is in use; it will be normalised later.", asked: true }));
    expect(document.querySelector(".ow-toast")).toBe(toast);
  });
});
