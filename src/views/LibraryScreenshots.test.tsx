// Screenshots in the Library: one list with the clips, the videos / all / screenshots switch,
// counts and empty states, selection and batch delete across both kinds, and the viewer in the
// Player's previous / next order.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Clip, Screenshot, Settings } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

vi.mock("../api", () => ({
  normaliseClip: vi.fn(async () => {}),
  normaliseQueue: vi.fn(async () => []),
  setOpenClip: vi.fn(async () => {}),
  onClipLoudness: vi.fn(async () => () => {}),
  getTheme: vi.fn(async () => ({ gameId: null, dominant: "#1b1d23", accent: "#7aa2f7", surface: "#111318", text: "#f2f2f2", heroPath: null, coverPath: null, logoPath: null })),
  listClips: vi.fn(),
  listScreenshots: vi.fn(),
  listTags: vi.fn(async () => ["funny"]),
  getSettings: vi.fn(async () => ({ hotkey: "Ctrl+Shift+S", screenshotHotkey: "Ctrl+Shift+P" }) as Settings),
  renameClip: vi.fn(),
  setClipTags: vi.fn(),
  setClipMix: vi.fn(),
  deleteClip: vi.fn(),
  deleteClips: vi.fn(),
  deleteScreenshots: vi.fn(),
  setClipFavourite: vi.fn(),
  setScreenshotFavourite: vi.fn(),
  renameScreenshot: vi.fn(),
  copyScreenshot: vi.fn(),
  revealScreenshot: vi.fn(),
  revealClip: vi.fn(),
  editorHasDraft: vi.fn(async () => false),
  trimClip: vi.fn(),
  rescanLibrary: vi.fn(),
  onClipSaved: vi.fn(async () => () => {}),
  onLibraryChanged: vi.fn(),
}));

vi.mock("../editor/Editor", () => ({ default: () => null }));

import { deleteClips, deleteScreenshots, getSettings, listClips, listScreenshots, onLibraryChanged, rescanLibrary, setOpenClip } from "../api";
import Library from "./Library";

/** Unix seconds of a local time. */
const at = (y: number, m: number, d: number, h = 12) => new Date(y, m - 1, d, h).getTime() / 1000;

const clip = (over: Partial<Clip> & Pick<Clip, "id" | "name">): Clip => ({
  path: `D:\\Clips\\Ember Run\\${over.name}.mp4`,
  gameId: "steam:1",
  gameName: "Ember Run",
  createdAt: at(2026, 12, 10),
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [],
  ...over,
});

const shot = (over: Partial<Screenshot> & Pick<Screenshot, "id" | "name">): Screenshot => ({
  path: `D:\\Clips\\Ember Run\\Screenshots\\${over.name}.png`,
  gameId: "steam:1",
  gameName: "Ember Run",
  createdAt: at(2026, 12, 10),
  sizeBytes: 2_000,
  width: 1920,
  height: 1080,
  thumbnailPath: `C:\\Data\\thumbs\\shot-${over.id}.jpg`,
  favourite: false,
  ...over,
});

// Ids overlap on purpose: clip 1 and screenshot 1 are different items.
const alpha = clip({ id: 1, name: "Alpha", createdAt: at(2026, 12, 14), tags: ["funny"] });
const bravo = clip({ id: 2, name: "Bravo", createdAt: at(2026, 12, 2), favourite: true, durationMs: 50_000 });
const sunset = shot({ id: 1, name: "Sunset", createdAt: at(2026, 12, 12) });
const harbor = shot({ id: 2, name: "Harbor", createdAt: at(2026, 11, 20), gameId: "steam:2", gameName: "Night Harbor", favourite: true });

let libraryChanged: () => void;
const cardNames = () => screen.getAllByRole("article").map((x) => x.getAttribute("aria-label"));
const card = (name: string) => screen.getByRole("article", { name });
const count = () => document.querySelector(".ow-library-count")?.textContent;
const bar = () => screen.queryByRole("group", { name: "Selection" });

async function renderLibrary(gameId: string | null = null) {
  render(<Library gameId={gameId} />);
  await screen.findAllByRole("article");
  // The screenshots come in their own load.
  await vi.waitFor(() => expect(listScreenshots).toHaveBeenCalled());
  await act(async () => {});
}

beforeEach(() => {
  vi.mocked(listClips).mockReset().mockResolvedValue([alpha, bravo]);
  vi.mocked(listScreenshots).mockReset().mockResolvedValue([sunset, harbor]);
  vi.mocked(rescanLibrary).mockReset().mockResolvedValue([alpha, bravo]);
  vi.mocked(deleteClips).mockReset();
  vi.mocked(deleteScreenshots).mockReset();
  vi.mocked(onLibraryChanged)
    .mockReset()
    .mockImplementation(async (h) => {
      libraryChanged = h;
      return () => {};
    });
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(async () => {});
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
});

describe("screenshots with the clips", () => {
  it("shows both kinds in one newest-first list, with the counts of both", async () => {
    await renderLibrary();
    expect(cardNames()).toEqual(["Alpha", "Sunset", "Bravo", "Harbor"]);
    expect(count()).toBe("2 clips · 2 screenshots");
    expect(within(card("Sunset")).getByTestId("screenshot-badge")).toBeInTheDocument();
    // Month headings count both kinds.
    expect(screen.getByRole("heading", { name: /December 2026/ })).toHaveTextContent("2 clips · 1 screenshot");
    expect(screen.getByRole("heading", { name: /November 2026/ })).toHaveTextContent("1 screenshot");
  });

  it("shows a game's screenshots under it", async () => {
    await renderLibrary("steam:2");
    expect(cardNames()).toEqual(["Harbor"]);
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent("Night Harbor");
    expect(count()).toBe("1 screenshot");
  });

  it("searches, stars and sorts both kinds; the length sorts put screenshots last", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.type(screen.getByLabelText("Search"), "a");
    expect(cardNames()).toEqual(["Alpha", "Bravo", "Harbor"]);
    await user.clear(screen.getByLabelText("Search"));
    await user.click(screen.getByRole("button", { name: "Favourites" }));
    expect(cardNames()).toEqual(["Bravo", "Harbor"]);
    await user.click(screen.getByRole("button", { name: "Favourites" }));
    await user.selectOptions(screen.getByLabelText("Sort"), "Longest");
    expect(cardNames()).toEqual(["Bravo", "Alpha", "Sunset", "Harbor"]);
    await user.selectOptions(screen.getByLabelText("Sort"), "Shortest");
    expect(cardNames()).toEqual(["Alpha", "Bravo", "Sunset", "Harbor"]);
  });

  it("reloads the screenshots on library-changed and after the rescan on window focus", async () => {
    await renderLibrary();
    await vi.waitFor(() => expect(onLibraryChanged).toHaveBeenCalled());
    vi.mocked(listScreenshots).mockResolvedValue([sunset]);
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(cardNames()).toEqual(["Alpha", "Sunset", "Bravo"]));
    vi.mocked(listScreenshots).mockResolvedValue([]);
    await act(async () => window.dispatchEvent(new Event("focus")));
    await vi.waitFor(() => expect(cardNames()).toEqual(["Alpha", "Bravo"]));
    expect(rescanLibrary).toHaveBeenCalled();
  });

  it("still shows the clips, and says why, when the screenshots cannot be loaded", async () => {
    vi.mocked(listScreenshots).mockRejectedValue({ kind: "db", message: "database is locked" });
    await renderLibrary();
    expect(cardNames()).toEqual(["Alpha", "Bravo"]);
    expect(screen.getByRole("alert")).toHaveTextContent("Could not load screenshots: database is locked");
  });
});

describe("the switch", () => {
  const radio = (name: string) => screen.getByRole("radio", { name });

  it("starts in the middle, and shows only videos on the left and only screenshots on the right", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    expect(radio("All")).toHaveAttribute("aria-checked", "true");
    radio("All").focus();
    await user.keyboard("{ArrowLeft}");
    expect(cardNames()).toEqual(["Alpha", "Bravo"]);
    expect(count()).toBe("2 clips");
    await user.keyboard("{End}");
    expect(cardNames()).toEqual(["Sunset", "Harbor"]);
    expect(count()).toBe("2 screenshots");
    expect(screen.getByLabelText("Search")).toHaveAttribute("placeholder", "Search screenshots");
  });

  it("names both kinds where both are meant: the heading, and a search placeholder that follows the switch", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(/^All$/);
    const search = screen.getByLabelText("Search");
    // (At 900 px "Search clips and screenshots" is cut off; "everything" is the All stop's word.)
    expect(search).toHaveAttribute("placeholder", "Search everything");
    radio("All").focus();
    await user.keyboard("{Home}");
    expect(search).toHaveAttribute("placeholder", "Search clips");
    await user.keyboard("{End}");
    expect(search).toHaveAttribute("placeholder", "Search screenshots");
  });

  it("goes to the stop nearest a click on its track", async () => {
    await renderLibrary();
    const track = document.querySelector<HTMLElement>(".ow-media-switch-track")!;
    track.getBoundingClientRect = () => ({ left: 0, width: 60, right: 60, top: 0, bottom: 20, height: 20, x: 0, y: 0, toJSON() {} }) as DOMRect;
    fireEvent.pointerDown(track, { clientX: 8, pointerId: 1, button: 0, buttons: 1, isPrimary: true });
    fireEvent.pointerUp(window, { clientX: 8, pointerId: 1, button: 0 });
    expect(radio("Videos")).toHaveAttribute("aria-checked", "true");
    expect(cardNames()).toEqual(["Alpha", "Bravo"]);
  });

  it("keeps the selection to what is shown when it moves", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Sunset")).getByRole("checkbox", { name: "Select Sunset" }));
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    expect(bar()).toHaveTextContent("2 selected");
    radio("All").focus();
    await user.keyboard("{ArrowLeft}");
    expect(bar()).toHaveTextContent("1 selected");
  });

  it("says plainly that a tag filter hides the screenshots", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.type(screen.getByRole("combobox", { name: "Filter by tag" }), "fun");
    expect(cardNames()).toEqual(["Alpha"]);
    expect(count()).toBe("1 clip · 2 screenshots hidden by the tag filter");
    radio("All").focus();
    await user.keyboard("{End}");
    expect(screen.getByText("Screenshots have no tags. Clear the tag filter to see them.")).toBeInTheDocument();
    // Not "0 screenshots · 2 screenshots hidden by the tag filter".
    expect(count()).toBe("2 screenshots hidden by the tag filter");
    // The same under All when the tag matches no clip.
    await user.keyboard("{ArrowLeft}");
    await user.type(screen.getByRole("combobox", { name: "Filter by tag" }), "zzz");
    expect(count()).toBe("2 screenshots hidden by the tag filter");
  });

  it("says a game has only screenshots under Videos, and only clips under Screenshots", async () => {
    const user = userEvent.setup();
    // Night Harbor has one screenshot and no clips.
    await renderLibrary("steam:2");
    radio("All").focus();
    await user.keyboard("{Home}");
    expect(screen.getByText("Night Harbor has no clips yet, only screenshots.")).toBeInTheDocument();
    expect(screen.queryByText("No clips match.")).toBeNull();
    // A search that finds nothing still says so.
    await user.type(screen.getByLabelText("Search"), "nothing");
    expect(screen.getByText("No clips match.")).toBeInTheDocument();
  });

  it("says a game has only clips under Screenshots", async () => {
    vi.mocked(listScreenshots).mockResolvedValue([harbor]);
    const user = userEvent.setup();
    // Ember Run has clips and, here, no screenshots.
    await renderLibrary("steam:1");
    radio("All").focus();
    await user.keyboard("{End}");
    expect(screen.getByText("Ember Run has no screenshots yet, only clips.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Favourites" }));
    expect(screen.getByText("No favourites match. The star on a screenshot makes it one.")).toBeInTheDocument();
  });

  it("has an empty state for each position", async () => {
    vi.mocked(listScreenshots).mockResolvedValue([]);
    const user = userEvent.setup();
    await renderLibrary();
    radio("All").focus();
    await user.keyboard("{End}");
    expect(screen.getByText("No screenshots yet. Press Ctrl+Shift+P in a game to take one.")).toBeInTheDocument();
    expect(count()).toBe("0 screenshots");
  });

  it("says how to save either kind when the library is empty", async () => {
    vi.mocked(listClips).mockResolvedValue([]);
    vi.mocked(listScreenshots).mockResolvedValue([]);
    render(<Library gameId={null} />);
    expect(
      await screen.findByText("No clips or screenshots yet. Press Ctrl+Shift+S in a game to save a clip, or Ctrl+Shift+P for a screenshot."),
    ).toBeInTheDocument();
  });

  it("says only clips are missing on the left when there are only screenshots", async () => {
    vi.mocked(listClips).mockResolvedValue([]);
    vi.mocked(getSettings).mockResolvedValueOnce({ hotkey: "Ctrl+Shift+S" } as Settings);
    const user = userEvent.setup();
    render(<Library gameId={null} />);
    await screen.findAllByRole("article");
    radio("All").focus();
    await user.keyboard("{Home}");
    expect(screen.getByText("No clips yet. Press Ctrl+Shift+S in a game to save one.")).toBeInTheDocument();
  });

  it("does not move the grid when the kind changes: the toolbar and the selection bar's place stay", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const slot = document.querySelector(".ow-selection-slot");
    radio("All").focus();
    await user.keyboard("{End}");
    expect(document.querySelector(".ow-selection-slot")).toBe(slot);
    await user.keyboard("{Home}");
    expect(document.querySelector(".ow-selection-slot")).toBe(slot);
  });
});

describe("selection across both kinds", () => {
  it("tells a clip and a screenshot with the same id apart, and selects ranges across kinds", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    expect(card("Alpha")).toHaveClass("is-selected");
    expect(card("Sunset")).not.toHaveClass("is-selected");
    await user.keyboard("{Shift>}");
    await user.click(screen.getByRole("button", { name: "Play Bravo" }));
    await user.keyboard("{/Shift}");
    expect(bar()).toHaveTextContent("3 selected");
    expect(card("Sunset")).toHaveClass("is-selected");
    expect(card("Harbor")).not.toHaveClass("is-selected");
  });

  it("selects everything shown with Ctrl+A", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    card("Alpha").focus();
    await user.keyboard("{Control>}a{/Control}");
    expect(bar()).toHaveTextContent("4 selected");
  });

  it("deletes a mixed selection with both commands and one summary, warning about favourites of both kinds", async () => {
    vi.mocked(deleteClips).mockResolvedValue([{ clipId: 2, deleted: true, reason: null, detail: null }]);
    vi.mocked(deleteScreenshots).mockResolvedValue([
      { screenshotId: 1, deleted: true, reason: null, detail: null },
      { screenshotId: 2, deleted: true, reason: null, detail: null },
    ]);
    const user = userEvent.setup();
    await renderLibrary();
    for (const name of ["Bravo", "Sunset", "Harbor"]) {
      await user.click(within(card(name)).getByRole("checkbox", { name: `Select ${name}` }));
    }
    await user.click(within(bar()!).getByRole("button", { name: "Delete" }));
    const dialog = screen.getByRole("alertdialog", { name: "Delete 1 clip and 2 screenshots?" });
    expect(within(dialog).getByText("2 of these are favourites.")).toBeInTheDocument();
    vi.mocked(listClips).mockResolvedValue([alpha]);
    vi.mocked(listScreenshots).mockResolvedValue([]);
    await user.click(within(dialog).getByRole("button", { name: "Delete 1 clip and 2 screenshots" }));
    expect(deleteClips).toHaveBeenCalledWith([2]);
    expect(deleteScreenshots).toHaveBeenCalledWith([1, 2]);
    expect(await screen.findByText("Deleted 1 clip and 2 screenshots")).toBeInTheDocument();
    expect(cardNames()).toEqual(["Alpha"]);
    expect(card("Alpha")).toHaveFocus();
  });

  it("reports the screenshots of a mixed batch as not deleted when their batch is refused after the clips went", async () => {
    vi.mocked(deleteClips).mockResolvedValue([{ clipId: 1, deleted: true, reason: null, detail: null }]);
    vi.mocked(deleteScreenshots).mockRejectedValue({ kind: "invalidInput", message: "the clips folder is being moved" });
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.click(within(card("Sunset")).getByRole("checkbox", { name: "Select Sunset" }));
    await user.click(within(bar()!).getByRole("button", { name: "Delete" }));
    await user.click(screen.getByRole("button", { name: "Delete 1 clip and 1 screenshot" }));
    expect(await screen.findByText("Deleted 1 of 2 items")).toBeInTheDocument();
    expect(screen.getByText(/1 screenshot could not go to the Recycle Bin \(the clips folder is being moved\)/)).toBeInTheDocument();
    expect(cardNames()).toEqual(["Sunset", "Bravo", "Harbor"]);
    expect(bar()).toHaveTextContent("1 selected");
  });
});

describe("the viewer", () => {
  const dialogName = () => screen.getByRole("dialog").getAttribute("aria-label");

  it("opens a screenshot large, closes on Escape and gives the focus back to its card", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    expect(dialogName()).toBe("Sunset");
    expect(screen.getByRole("img", { name: "Sunset" })).toHaveAttribute("src", expect.stringContaining(encodeURIComponent(sunset.path)));
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(card("Sunset")).toHaveFocus();
  });

  it("walks the shown order across kinds: Player, viewer, Player", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    expect(dialogName()).toBe("Alpha");
    await user.click(screen.getByRole("button", { name: "Next screenshot" }));
    expect(dialogName()).toBe("Sunset");
    await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(null));
    expect(screen.getByRole("button", { name: "Previous clip" })).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(dialogName()).toBe("Bravo");
    await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(2));
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(dialogName()).toBe("Harbor");
    expect(screen.queryByRole("button", { name: /^Next/ })).toBeNull();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    expect(dialogName()).toBe("Sunset");
  });

  it("moves to the next item after a delete, and closes after the last", async () => {
    vi.mocked(deleteScreenshots).mockResolvedValue([{ screenshotId: 1, deleted: true, reason: null, detail: null }]);
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Delete" }));
    await user.click(within(screen.getByRole("group", { name: "Confirm delete" })).getByRole("button", { name: "Delete" }));
    await vi.waitFor(() => expect(dialogName()).toBe("Bravo"));
    expect(cardNames()).toEqual(["Alpha", "Bravo", "Harbor"]);

    vi.mocked(deleteScreenshots).mockResolvedValue([{ screenshotId: 2, deleted: true, reason: null, detail: null }]);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(dialogName()).toBe("Harbor");
    await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Delete" }));
    await user.click(within(screen.getByRole("group", { name: "Confirm delete" })).getByRole("button", { name: "Delete" }));
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(cardNames()).toEqual(["Alpha", "Bravo"]);
  });

  it("closes when its screenshot leaves the library (deleted outside the app), and Ctrl+A and Escape work again", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    expect(dialogName()).toBe("Sunset");
    vi.mocked(listScreenshots).mockResolvedValue([harbor]);
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(cardNames()).toEqual(["Alpha", "Bravo", "Harbor"]);
    // The focus is not left on the page: the heading takes it, as after a delete.
    expect(screen.getByRole("heading", { level: 2 })).toHaveFocus();
    await user.keyboard("{Control>}a{/Control}");
    expect(bar()).toHaveTextContent("3 selected");
    await user.keyboard("{Escape}");
    expect(bar()).toBeNull();
  });

  it("closes the Player the same way when its clip leaves the library", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    expect(dialogName()).toBe("Alpha");
    vi.mocked(listClips).mockResolvedValue([bravo]);
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(cardNames()).toEqual(["Sunset", "Bravo", "Harbor"]);
    await user.keyboard("{Control>}a{/Control}");
    expect(bar()).toHaveTextContent("3 selected");
  });

  it("stays open while the screenshots are still loading after a clip-only reload", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    let release: (list: Screenshot[]) => void = () => {};
    vi.mocked(listScreenshots).mockImplementation(() => new Promise((r) => (release = r)));
    await act(async () => libraryChanged());
    expect(dialogName()).toBe("Sunset");
    await act(async () => release([sunset, harbor]));
    expect(dialogName()).toBe("Sunset");
  });

  it("keeps Ctrl+A and Escape away from the grid while it is open", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.click(within(card("Sunset")).getByRole("checkbox", { name: "Select Sunset" }));
    await user.click(within(card("Sunset")).getByRole("button", { name: "More actions for Sunset" }));
    await user.click(screen.getByRole("menuitem", { name: "Open" }));
    await user.keyboard("{Control>}a{/Control}");
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(bar()).toHaveTextContent("2 selected");
  });
});

describe("opening a just-saved screenshot (the toast's Open)", () => {
  it("opens the screenshot with that path in the viewer, then says it is done", async () => {
    const done = vi.fn();
    render(<Library gameId={null} openScreenshot={{ path: sunset.path.toUpperCase(), seq: 1 }} onOpenScreenshotDone={done} />);
    await vi.waitFor(() => expect(screen.getByRole("dialog")).toHaveAttribute("aria-label", "Sunset"));
    expect(done).toHaveBeenCalledTimes(1);
    expect(done).toHaveBeenCalledWith("opened");
  });

  it("loads the screenshots again when the saved one is not in the list yet", async () => {
    const fresh = shot({ id: 9, name: "Fresh", createdAt: at(2026, 12, 15) });
    vi.mocked(listScreenshots).mockResolvedValueOnce([sunset, harbor]).mockResolvedValue([fresh, sunset, harbor]);
    const done = vi.fn();
    render(<Library gameId={null} openScreenshot={{ path: fresh.path, seq: 1 }} onOpenScreenshotDone={done} />);
    await vi.waitFor(() => expect(screen.getByRole("dialog")).toHaveAttribute("aria-label", "Fresh"));
    expect(done).toHaveBeenCalledTimes(1);
    expect(done).toHaveBeenCalledWith("opened");
  });

  it("gives up quietly when it is still missing after that load", async () => {
    const done = vi.fn();
    render(<Library gameId={null} openScreenshot={{ path: "D:\\Clips\\Gone.png", seq: 1 }} onOpenScreenshotDone={done} />);
    await vi.waitFor(() => expect(done).toHaveBeenCalledTimes(1));
    expect(done).toHaveBeenCalledWith("missing");
    expect(listScreenshots).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("takes the answer from a newer load that overtakes its reload", async () => {
    const fresh = shot({ id: 9, name: "Fresh", createdAt: at(2026, 12, 15) });
    let releaseReload: (list: Screenshot[]) => void = () => {};
    vi.mocked(listScreenshots)
      .mockResolvedValueOnce([sunset, harbor])
      .mockImplementationOnce(() => new Promise((r) => (releaseReload = r)))
      .mockResolvedValue([fresh, sunset, harbor]);
    const done = vi.fn();
    render(<Library gameId={null} openScreenshot={{ path: fresh.path, seq: 1 }} onOpenScreenshotDone={done} />);
    await vi.waitFor(() => expect(listScreenshots).toHaveBeenCalledTimes(2));
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(screen.getByRole("dialog")).toHaveAttribute("aria-label", "Fresh"));
    expect(done).toHaveBeenCalledTimes(1);
    expect(done).toHaveBeenCalledWith("opened");
    await act(async () => releaseReload([fresh, sunset, harbor]));
    expect(done).toHaveBeenCalledTimes(1);
  });

  it("gives up on the first newer list that still lacks it, and never opens it later", async () => {
    const fresh = shot({ id: 9, name: "Fresh", createdAt: at(2026, 12, 15) });
    let releaseReload: (list: Screenshot[]) => void = () => {};
    vi.mocked(listScreenshots)
      .mockResolvedValueOnce([sunset, harbor])
      .mockImplementationOnce(() => new Promise((r) => (releaseReload = r)))
      .mockResolvedValueOnce([sunset, harbor])
      .mockResolvedValue([fresh, sunset, harbor]);
    const done = vi.fn();
    render(<Library gameId={null} openScreenshot={{ path: fresh.path, seq: 1 }} onOpenScreenshotDone={done} />);
    await vi.waitFor(() => expect(listScreenshots).toHaveBeenCalledTimes(2));
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(done).toHaveBeenCalledWith("missing"));
    await act(async () => releaseReload([fresh, sunset, harbor]));
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(cardNames()).toContain("Fresh"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(done).toHaveBeenCalledTimes(1);
  });

  it("does not replace an item that is already open, and says why", async () => {
    const user = userEvent.setup();
    const done = vi.fn();
    const view = render(<Library gameId={null} />);
    await screen.findAllByRole("article");
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    view.rerender(<Library gameId={null} openScreenshot={{ path: sunset.path, seq: 1 }} onOpenScreenshotDone={done} />);
    await vi.waitFor(() => expect(done).toHaveBeenCalledTimes(1));
    expect(done).toHaveBeenCalledWith("busy");
    expect(screen.getByRole("dialog")).toHaveAttribute("aria-label", "Alpha");
  });
});
