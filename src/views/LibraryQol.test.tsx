// The Library's month sections, favourites, multi-select with batch delete, and the Player's
// previous / next order.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { Clip, ClipDeleteOutcome, Settings } from "../types";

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
  listScreenshots: vi.fn(async () => []),
  listTags: vi.fn(async () => []),
  getSettings: vi.fn(async () => ({ hotkey: "Ctrl+Shift+S" }) as Settings),
  renameClip: vi.fn(),
  setClipTags: vi.fn(),
  setClipMix: vi.fn(),
  deleteClip: vi.fn(),
  deleteClips: vi.fn(),
  setClipFavourite: vi.fn(),
  revealClip: vi.fn(),
  editorHasDraft: vi.fn(async () => false),
  trimClip: vi.fn(),
  rescanLibrary: vi.fn(),
  onClipSaved: vi.fn(async () => () => {}),
  onLibraryChanged: vi.fn(),
}));

vi.mock("../editor/Editor", () => ({ default: () => null }));

// Counts each card's renders (by clip path): the hover preview hook runs once per render.
const cardRenders = vi.hoisted(() => new Map<string, number>());
vi.mock("../components/useHoverPreview", async (importOriginal) => {
  const real = await importOriginal<typeof import("../components/useHoverPreview")>();
  return {
    ...real,
    useHoverPreview: (clip: Parameters<typeof real.useHoverPreview>[0]) => {
      cardRenders.set(clip.path, (cardRenders.get(clip.path) ?? 0) + 1);
      return real.useHoverPreview(clip);
    },
  };
});

import { deleteClips, listClips, onLibraryChanged, rescanLibrary, setClipFavourite, setOpenClip } from "../api";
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

const a = clip({ id: 1, name: "Alpha", createdAt: at(2026, 12, 14), durationMs: 10_000 });
const b = clip({ id: 2, name: "Bravo", createdAt: at(2026, 12, 2), durationMs: 50_000, favourite: true });
const c = clip({ id: 3, name: "Charlie", createdAt: at(2026, 11, 30, 23), durationMs: 20_000 });
const d = clip({ id: 4, name: "Delta", createdAt: at(2025, 11, 3), durationMs: 40_000, favourite: true });
const all = [a, b, c, d];

let libraryChanged: () => void;
const cardNames = () => screen.getAllByRole("article").map((x) => x.getAttribute("aria-label"));
const card = (name: string) => screen.getByRole("article", { name });

async function renderLibrary() {
  render(<Library gameId={null} />);
  await screen.findAllByRole("article");
}

beforeEach(() => {
  vi.mocked(listClips).mockReset().mockResolvedValue(all);
  vi.mocked(rescanLibrary).mockReset().mockResolvedValue(all);
  vi.mocked(deleteClips).mockReset();
  vi.mocked(setClipFavourite).mockReset();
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

describe("month sections", () => {
  it("divides the newest-first grid by month, with headings and counts", async () => {
    await renderLibrary();
    const headings = screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
    expect(headings).toEqual(["December 2026 · 2 clips", "November 2026 · 1 clip", "November 2025 · 1 clip"]);
    const december = screen.getByRole("region", { name: /December 2026/ });
    expect(within(december).getAllByRole("article").map((x) => x.getAttribute("aria-label"))).toEqual(["Alpha", "Bravo"]);
    expect(cardNames()).toEqual(["Alpha", "Bravo", "Charlie", "Delta"]);
  });

  it("runs the other way for Oldest", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.selectOptions(screen.getByRole("combobox", { name: "Sort" }), "Oldest");
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent?.split(" · ")[0])).toEqual([
      "November 2025",
      "November 2026",
      "December 2026",
    ]);
    expect(cardNames()).toEqual(["Delta", "Charlie", "Bravo", "Alpha"]);
  });

  it("is flat for the other sorts", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.selectOptions(screen.getByRole("combobox", { name: "Sort" }), "Longest");
    expect(screen.queryAllByRole("heading", { level: 3 })).toEqual([]);
    expect(cardNames()).toEqual(["Bravo", "Delta", "Charlie", "Alpha"]);
  });

  it("shows only months with clips after filtering, counting what is shown", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.type(screen.getByRole("searchbox", { name: "Search" }), "a");
    // Alpha, Bravo, Charlie, Delta all have an "a"; "ha" only Alpha and Charlie.
    await user.type(screen.getByRole("searchbox", { name: "Search" }), "{Backspace}ha");
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual([
      "December 2026 · 1 clip",
      "November 2026 · 1 clip",
    ]);
  });
});

describe("favourites", () => {
  it("filters the grid to favourites with the toggle beside the sort", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const toggle = screen.getByRole("button", { name: "Favourites" });
    expect(toggle).toHaveAttribute("aria-pressed", "false");
    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-pressed", "true");
    expect(cardNames()).toEqual(["Bravo", "Delta"]);
    await user.click(toggle);
    expect(cardNames()).toEqual(["Alpha", "Bravo", "Charlie", "Delta"]);
  });

  it("updates the grid and the filter at once when a star is toggled", async () => {
    vi.mocked(setClipFavourite).mockResolvedValue({ ...b, favourite: false });
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Favourites" }));
    await user.click(within(card("Bravo")).getByRole("button", { name: "Remove Bravo from favourites" }));
    await vi.waitFor(() => expect(cardNames()).toEqual(["Delta"]));
  });

  it("shows a star changed in the Player in the grid", async () => {
    vi.mocked(setClipFavourite).mockResolvedValue({ ...a, favourite: true });
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    await user.click(within(screen.getByTestId("video-frame")).getByRole("button", { name: "Add Alpha to favourites" }));
    await user.keyboard("{Escape}");
    await vi.waitFor(() =>
      expect(within(card("Alpha")).getByRole("button", { name: "Remove Alpha from favourites" })).toHaveClass("is-on"),
    );
  });
});

describe("multi-select", () => {
  const bar = () => screen.queryByRole("group", { name: "Selection" });
  const announced = () => Array.from(document.querySelectorAll('[aria-live="polite"]')).map((r) => r.textContent);

  it("selects with Ctrl+click and shows the bar; Escape clears", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    expect(bar()).toBeNull();
    await user.keyboard("{Control>}");
    await user.click(screen.getByRole("button", { name: "Play Bravo" }));
    await user.keyboard("{/Control}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(bar()).toHaveTextContent("1 selected");
    expect(card("Bravo")).toHaveClass("is-selected");
    await user.keyboard("{Escape}");
    expect(bar()).toBeNull();
  });

  it("announces the count through a live region that was there before", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Bravo")).getByRole("checkbox", { name: "Select Bravo" }));
    expect(announced()).toContain("1 selected");
    // The bar's own count is not a live region inserted with its text.
    expect(within(bar()!).getByText("1 selected").closest("[aria-live]")).toBeNull();
    await user.click(within(card("Charlie")).getByRole("checkbox", { name: "Select Charlie" }));
    expect(announced()).toContain("2 selected");
    await user.keyboard("{Escape}");
    expect(announced()).toContain("Selection cleared");
  });

  it("re-renders only the card a selection click changes", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Bravo")).getByRole("checkbox", { name: "Select Bravo" }));
    cardRenders.clear();
    await user.click(within(card("Charlie")).getByRole("checkbox", { name: "Select Charlie" }));
    expect(bar()).toHaveTextContent("2 selected");
    // Charlie's own (its pointer and focus events render it too); no other card.
    expect([...cardRenders.keys()]).toEqual([c.path]);
  });

  it("asks to delete the selection when Delete is pressed on a card while clips are selected", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.click(within(card("Bravo")).getByRole("checkbox", { name: "Select Bravo" }));
    card("Charlie").focus();
    await user.keyboard("{Delete}");
    expect(screen.getByRole("alertdialog", { name: "Delete 2 clips?" })).toBeInTheDocument();
  });

  it("keeps the dialog and its clips while the library reloads during the delete", async () => {
    let finish: (o: ClipDeleteOutcome[]) => void = () => {};
    vi.mocked(deleteClips).mockImplementation(() => new Promise((r) => (finish = r)));
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.click(within(bar()!).getByRole("button", { name: "Delete" }));
    await user.click(screen.getByRole("button", { name: "Delete 1 clip" }));
    // The backend deleted it and said library-changed before the answer came.
    vi.mocked(listClips).mockResolvedValue([b, c, d]);
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(cardNames()).toEqual(["Bravo", "Charlie", "Delta"]));
    expect(screen.getByRole("alertdialog", { name: "Delete 1 clip?" })).toHaveTextContent("Deleting…");
    await act(async () => finish([{ clipId: 1, deleted: true, reason: null, detail: null }]));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(await screen.findByText("Deleted 1 clip")).toBeInTheDocument();
  });

  it("selects a range in the shown order with Shift+click, and a plain click then toggles", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.keyboard("{Shift>}");
    await user.click(screen.getByRole("button", { name: "Play Charlie" }));
    await user.keyboard("{/Shift}");
    expect(bar()).toHaveTextContent("3 selected");
    // A plain click while selecting toggles instead of opening.
    await user.click(screen.getByRole("button", { name: "Play Bravo" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(bar()).toHaveTextContent("2 selected");
    expect(card("Bravo")).not.toHaveClass("is-selected");
  });

  it("selects everything shown with Ctrl+A, but not while typing in a field", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("searchbox", { name: "Search" }));
    await user.keyboard("{Control>}a{/Control}");
    expect(bar()).toBeNull();
    (document.activeElement as HTMLElement).blur();
    await user.keyboard("{Control>}a{/Control}");
    expect(bar()).toHaveTextContent("4 selected");
    await user.click(within(bar()!).getByRole("button", { name: "Clear" }));
    expect(bar()).toBeNull();
  });

  it("Select all in the bar takes everything shown", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Delta")).getByRole("checkbox", { name: "Select Delta" }));
    await user.click(within(bar()!).getByRole("button", { name: "Select all" }));
    expect(bar()).toHaveTextContent("4 selected");
  });

  it("keeps only the clips still shown when the filter changes, and drops clips removed elsewhere", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.keyboard("{Control>}a{/Control}");
    await user.click(screen.getByRole("button", { name: "Favourites" }));
    expect(bar()).toHaveTextContent("2 selected");
    // Showing everything again does not bring the hidden ones back.
    await user.click(screen.getByRole("button", { name: "Favourites" }));
    expect(bar()).toHaveTextContent("2 selected");
    // Delta is deleted elsewhere.
    vi.mocked(listClips).mockResolvedValue([a, b, c]);
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(bar()).toHaveTextContent("1 selected"));
  });

  it("asks once, warns about favourites, and deletes the selection in the shown order", async () => {
    const outcomes: ClipDeleteOutcome[] = [
      { clipId: 1, deleted: true, reason: null, detail: null },
      { clipId: 2, deleted: true, reason: null, detail: null },
      { clipId: 4, deleted: false, reason: "notRemoved", detail: "the file is used by another program" },
    ];
    vi.mocked(deleteClips).mockResolvedValue(outcomes);
    const user = userEvent.setup();
    await renderLibrary();
    for (const name of ["Delta", "Alpha", "Bravo"]) {
      await user.click(within(card(name)).getByRole("checkbox", { name: `Select ${name}` }));
    }
    await user.click(within(bar()!).getByRole("button", { name: "Delete" }));
    const dialog = screen.getByRole("alertdialog", { name: "Delete 3 clips?" });
    expect(within(dialog).getByText("2 of these are favourites.")).toHaveClass("ow-delete-warning");
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    expect(deleteClips).not.toHaveBeenCalled();

    vi.mocked(listClips).mockResolvedValue([c, d]);
    await user.click(within(dialog).getByRole("button", { name: "Delete 3 clips" }));
    expect(deleteClips).toHaveBeenCalledWith([1, 2, 4]);
    await vi.waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(await screen.findByText("Deleted 2 of 3 clips")).toBeInTheDocument();
    expect(screen.getByText(/1 clip could not go to the Recycle Bin \(the file is used by another program\)/)).toBeInTheDocument();
    expect(cardNames()).toEqual(["Charlie", "Delta"]);
    // What was not deleted stays selected (to try again).
    expect(bar()).toHaveTextContent("1 selected");
    expect(card("Delta")).toHaveClass("is-selected");
  });

  it("does not move the grid when the bar comes or goes: its place is kept", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    const slot = document.querySelector(".ow-selection-slot");
    expect(slot).not.toBeNull();
    const after = slot!.nextElementSibling;
    expect(slot).toBeEmptyDOMElement();
    await user.click(within(card("Bravo")).getByRole("checkbox", { name: "Select Bravo" }));
    // The bar is in the place kept for it, not a new block before the grid.
    expect(bar()!.parentElement).toBe(slot);
    expect(document.querySelector(".ow-selection-slot")).toBe(slot);
    expect(slot!.nextElementSibling).toBe(after);
    const css = readFileSync(join(process.cwd(), "src/styles/library.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(/\.ow-selection-slot\s*\{[^}]*\bheight:\s*[^;]+;/.test(css)).toBe(true);
    expect(/\.ow-selection-bar\s*\{[^}]*position:\s*absolute;/.test(css)).toBe(true);
  });

  it("puts the focus on the card that took the deleted clips' place after a delete", async () => {
    vi.mocked(deleteClips).mockResolvedValue([
      { clipId: 1, deleted: true, reason: null, detail: null },
      { clipId: 2, deleted: true, reason: null, detail: null },
    ]);
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.click(within(card("Bravo")).getByRole("checkbox", { name: "Select Bravo" }));
    // The bar's Delete goes with the selection: the focus must not fall to the page.
    await user.click(within(bar()!).getByRole("button", { name: "Delete" }));
    await user.click(screen.getByRole("button", { name: "Delete 2 clips" }));
    await vi.waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(cardNames()).toEqual(["Charlie", "Delta"]);
    expect(card("Charlie")).toHaveFocus();
  });

  it("puts the focus on the clip before when the last ones were deleted", async () => {
    vi.mocked(deleteClips).mockResolvedValue([{ clipId: 4, deleted: true, reason: null, detail: null }]);
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Delta")).getByRole("checkbox", { name: "Select Delta" }));
    card("Delta").focus();
    await user.keyboard("{Delete}");
    await user.click(screen.getByRole("button", { name: "Delete 1 clip" }));
    await vi.waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(card("Charlie")).toHaveFocus();
  });

  it("changes nothing on Cancel or Escape", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.click(within(bar()!).getByRole("button", { name: "Delete" }));
    expect(screen.getByRole("alertdialog", { name: "Delete 1 clip?" })).not.toHaveTextContent("favourite");
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(bar()).toHaveTextContent("1 selected");
    expect(deleteClips).not.toHaveBeenCalled();
  });

  it("keeps the dialog with the error when the batch is refused", async () => {
    vi.mocked(deleteClips).mockImplementation(async () => {
      throw { kind: "invalidInput", message: "the clips folder is already being moved; try again when that has finished" };
    });
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.click(within(bar()!).getByRole("button", { name: "Delete" }));
    await user.click(screen.getByRole("button", { name: "Delete 1 clip" }));
    expect(await within(screen.getByRole("alertdialog")).findByRole("alert")).toHaveTextContent("already being moved");
    expect(cardNames()).toHaveLength(4);
  });

  it("keeps the focus in the dialog while deleting, and after a refused batch Escape still closes it", async () => {
    let refuse: (e: unknown) => void = () => {};
    vi.mocked(deleteClips).mockImplementation(() => new Promise((_, reject) => (refuse = reject)));
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(within(card("Alpha")).getByRole("checkbox", { name: "Select Alpha" }));
    await user.click(within(bar()!).getByRole("button", { name: "Delete" }));
    await user.click(screen.getByRole("button", { name: "Delete 1 clip" }));
    const dialog = screen.getByRole("alertdialog", { name: "Delete 1 clip?" });
    expect(dialog).toHaveFocus();
    await act(async () => refuse({ kind: "invalidInput", message: "the app is still starting; try again in a moment" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent("still starting");
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(deleteClips).toHaveBeenCalledTimes(1);
  });
});

describe("the Player's previous / next", () => {
  const playerName = () => screen.getByRole("dialog").getAttribute("aria-label");

  it("follows the shown order across months, without wrapping, and tells the backend each open clip", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Bravo" }));
    expect(screen.getByRole("button", { name: "Previous clip" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Next clip" }));
    expect(playerName()).toBe("Charlie");
    await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(3));
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(playerName()).toBe("Delta");
    await vi.waitFor(() => expect(setOpenClip).toHaveBeenLastCalledWith(4));
    expect(screen.queryByRole("button", { name: "Next clip" })).toBeNull();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(playerName()).toBe("Delta");
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    expect(playerName()).toBe("Alpha");
    expect(screen.queryByRole("button", { name: "Previous clip" })).toBeNull();
  });

  it("follows the filter and sort the grid shows", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Favourites" }));
    await user.click(screen.getByRole("button", { name: "Play Bravo" }));
    await user.click(screen.getByRole("button", { name: "Next clip" }));
    expect(playerName()).toBe("Delta");
  });

  it("goes from the open clip's former place when it left the shown list", async () => {
    vi.mocked(setClipFavourite).mockResolvedValue({ ...b, favourite: false });
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Favourites" }));
    await user.click(screen.getByRole("button", { name: "Play Bravo" }));
    // Un-starred under the favourites filter: Bravo leaves the shown list but stays open.
    await user.click(within(screen.getByTestId("video-frame")).getByRole("button", { name: "Remove Bravo from favourites" }));
    await vi.waitFor(() => expect(screen.getByTestId("video-frame").querySelector(".ow-player-star")).not.toHaveClass("is-on"));
    expect(screen.queryByRole("button", { name: "Previous clip" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Next clip" }));
    expect(playerName()).toBe("Delta");
  });
});
