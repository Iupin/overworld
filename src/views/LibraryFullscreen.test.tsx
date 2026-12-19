// Full screen lasts across previous / next: the element that is full screen is the Library's
// host around the Player and the viewer, which stays mounted while the item (either kind)
// changes. Closing, or the item leaving the library, ends full screen. The Fullscreen API is
// mocked (jsdom has none): requestFullscreen makes the element full screen and says so.

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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
  listTags: vi.fn(async () => []),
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

import { listClips, listScreenshots, onLibraryChanged, rescanLibrary, setClipFavourite, setScreenshotFavourite } from "../api";
import Library from "./Library";

const at = (d: number) => new Date(2026, 11, d, 12).getTime() / 1000;

const clip = (id: number, name: string, day: number): Clip => ({
  id,
  name,
  path: `D:\\Clips\\Game\\${name}.mp4`,
  gameId: "steam:1",
  gameName: "Game",
  createdAt: at(day),
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [],
});

const shot = (id: number, name: string, day: number): Screenshot => ({
  id,
  name,
  path: `D:\\Clips\\Game\\Screenshots\\${name}.png`,
  gameId: "steam:1",
  gameName: "Game",
  createdAt: at(day),
  sizeBytes: 2_000,
  width: 1920,
  height: 1080,
  thumbnailPath: null,
  favourite: false,
});

// Newest first: clip, clip, screenshot, screenshot, clip.
const alpha = clip(1, "Alpha", 14);
const charlie = clip(3, "Charlie", 13);
const sunset = shot(1, "Sunset", 12);
const dusk = shot(2, "Dusk", 11);
const bravo = clip(2, "Bravo", 2);

let libraryChanged: () => void;
let full: Element | null = null;
const request = vi.fn(function (this: Element) {
  full = this;
  document.dispatchEvent(new Event("fullscreenchange"));
  return Promise.resolve();
});
const exit = vi.fn(() => {
  full = null;
  document.dispatchEvent(new Event("fullscreenchange"));
  return Promise.resolve();
});

const dialogName = () => screen.getByRole("dialog").getAttribute("aria-label");
const host = () => screen.queryByTestId("fullscreen-host");
const inDialog = (name: string) => within(screen.getByRole("dialog")).getByRole("button", { name });

async function renderLibrary() {
  render(<Library gameId={null} />);
  await screen.findAllByRole("article");
  await vi.waitFor(() => expect(listScreenshots).toHaveBeenCalled());
  await act(async () => {});
}

beforeEach(() => {
  full = null;
  request.mockClear();
  exit.mockClear();
  Object.defineProperty(HTMLElement.prototype, "requestFullscreen", { configurable: true, value: request });
  Object.defineProperty(document, "exitFullscreen", { configurable: true, value: exit });
  Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => full });
  vi.mocked(listClips).mockReset().mockResolvedValue([alpha, charlie, bravo]);
  vi.mocked(listScreenshots).mockReset().mockResolvedValue([sunset, dusk]);
  vi.mocked(rescanLibrary).mockReset().mockResolvedValue([alpha, charlie, bravo]);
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

afterEach(() => {
  delete (HTMLElement.prototype as { requestFullscreen?: unknown }).requestFullscreen;
  delete (document as { exitFullscreen?: unknown }).exitFullscreen;
  delete (document as { fullscreenElement?: unknown }).fullscreenElement;
});

describe("full screen across previous / next", () => {
  it("stays full screen from clip to clip, to a screenshot, to a screenshot and back to a clip", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    const theHost = host()!;
    const firstVideo = document.querySelector("video.ow-player-video");
    await user.click(inDialog("Full screen"));
    // The host is what goes full screen, with the Player inside it.
    expect(request).toHaveBeenCalledTimes(1);
    expect(request.mock.contexts[0]).toBe(theHost);
    expect(theHost).toContainElement(screen.getByRole("dialog"));

    await user.click(inDialog("Next clip"));
    expect(dialogName()).toBe("Charlie");
    // A new Player (its own video, from the start) in the same full-screen host.
    expect(document.querySelector("video.ow-player-video")).not.toBe(firstVideo);
    expect(host()).toBe(theHost);
    expect(inDialog("Exit full screen")).toBeInTheDocument();

    await user.click(inDialog("Next screenshot"));
    expect(dialogName()).toBe("Sunset");
    expect(host()).toBe(theHost);
    expect(inDialog("Exit full screen")).toBeInTheDocument();

    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(dialogName()).toBe("Dusk");
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(dialogName()).toBe("Bravo");
    expect(host()).toBe(theHost);
    expect(inDialog("Exit full screen")).toBeInTheDocument();
    // Back again, by the keys: screenshot, then clip.
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    expect(dialogName()).toBe("Charlie");

    expect(full).toBe(theHost);
    expect(exit).not.toHaveBeenCalled();
    expect(request).toHaveBeenCalledTimes(1);
  });

  it("gives the screenshot viewer full screen too: the button, a double-click, Escape leaves it first", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    await user.click(inDialog("Full screen"));
    expect(request.mock.contexts[0]).toBe(host());
    await user.keyboard("{Escape}");
    expect(exit).toHaveBeenCalledTimes(1);
    // Escape in full screen leaves it; the viewer stays.
    expect(dialogName()).toBe("Sunset");
    expect(inDialog("Full screen")).toBeInTheDocument();
    await user.dblClick(screen.getByRole("img", { name: "Sunset" }));
    expect(request).toHaveBeenCalledTimes(2);
    await user.click(inDialog("Exit full screen"));
    expect(exit).toHaveBeenCalledTimes(2);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("asks about an unapplied trim over the screen in full screen, and both answers keep full screen", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    await user.click(inDialog("Full screen"));
    const theHost = host()!;
    screen.getByRole("slider", { name: "Trim start" }).focus();
    await user.keyboard("{Shift>}{ArrowRight}{ArrowRight}{/Shift}");
    await user.click(inDialog("Next clip"));
    // The question is inside the screen that is full screen (not the hidden side panel).
    const ask = screen.getByRole("group", { name: "Leave the trim selection" });
    expect(theHost.querySelector(".ow-player-screen")).toContainElement(ask);
    expect(within(ask).getByRole("button", { name: "Stay" })).toHaveFocus();
    await user.click(within(ask).getByRole("button", { name: "Stay" }));
    expect(screen.queryByRole("group", { name: "Leave the trim selection" })).toBeNull();
    expect(dialogName()).toBe("Alpha");
    // The key asks again; going on goes, still in full screen.
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    await user.click(screen.getByRole("button", { name: "Go to the next clip" }));
    expect(dialogName()).toBe("Charlie");
    expect(host()).toBe(theHost);
    expect(full).toBe(theHost);
    expect(exit).not.toHaveBeenCalled();
    expect(request).toHaveBeenCalledTimes(1);
  });

  it("shows an error of the hidden side panel over the screen in full screen", async () => {
    vi.mocked(setClipFavourite).mockRejectedValue({ kind: "db", message: "database is locked" });
    vi.mocked(setScreenshotFavourite).mockRejectedValue({ kind: "db", message: "database is locked" });
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    await user.click(inDialog("Full screen"));
    await user.click(inDialog("Add Alpha to favourites"));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Could not change the favourite: database is locked");
    expect(host()!.querySelector(".ow-player-screen")).toContainElement(alert);
    expect(screen.getByRole("complementary", { name: "Clip details" })).not.toContainElement(alert);
    // Out of full screen it is back in the side panel.
    await user.click(inDialog("Exit full screen"));
    expect(screen.getByRole("complementary", { name: "Clip details" })).toContainElement(screen.getByRole("alert"));

    await user.click(inDialog("Close"));
    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    await user.click(inDialog("Full screen"));
    await user.click(inDialog("Add Sunset to favourites"));
    const shotAlert = await screen.findByRole("alert");
    expect(shotAlert).toHaveTextContent("Could not change the favourite: database is locked");
    expect(screen.getByTestId("viewer-frame")).toContainElement(shotAlert);
  });

  it("leaves full screen for the delete question, which is in the side panel", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    await user.click(inDialog("Full screen"));
    await user.keyboard("{Delete}");
    expect(exit).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("group", { name: "Confirm delete" })).toBeInTheDocument();
  });

  it("leaves full screen when the Player or the viewer is closed", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    await user.click(inDialog("Full screen"));
    await user.click(inDialog("Close"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(host()).toBeNull();
    expect(exit).toHaveBeenCalledTimes(1);
    expect(full).toBeNull();

    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    await user.click(inDialog("Full screen"));
    await user.click(inDialog("Close"));
    expect(exit).toHaveBeenCalledTimes(2);
    expect(full).toBeNull();
  });

  it("leaves full screen cleanly when the item leaves the library, and gives the keys back", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Open Sunset" }));
    await user.click(inDialog("Full screen"));
    vi.mocked(listScreenshots).mockResolvedValue([dusk]);
    await act(async () => libraryChanged());
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(exit).toHaveBeenCalledTimes(1);
    expect(full).toBeNull();
    expect(screen.getByRole("heading", { level: 2 })).toHaveFocus();
    await user.keyboard("{Control>}a{/Control}");
    expect(screen.getByRole("group", { name: "Selection" })).toHaveTextContent("4 selected");
  });

  it("starts an item reached outside full screen without it", async () => {
    const user = userEvent.setup();
    await renderLibrary();
    await user.click(screen.getByRole("button", { name: "Play Alpha" }));
    await user.click(inDialog("Next clip"));
    await user.click(inDialog("Next screenshot"));
    expect(inDialog("Full screen")).toBeInTheDocument();
    expect(request).not.toHaveBeenCalled();
  });
});

describe("the full-screen host's styles", () => {
  const css = readFileSync(join(process.cwd(), "src/styles/player.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const body = (selector: string) => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    return new RegExp(`(?:^|\\})\\s*${escaped}\\s*\\{([^}]*)\\}`).exec(css)?.[1] ?? "";
  };

  it("shows only the item's screen in full screen, with no animation in", () => {
    expect(css).toMatch(/\.ow-fullscreen-host:fullscreen \.ow-player-head,\s*\.ow-fullscreen-host:fullscreen \.ow-player-side\s*\{\s*display:\s*none/);
    const player = body(".ow-fullscreen-host:fullscreen > .ow-player");
    expect(player).toMatch(/inset:\s*0/);
    expect(player).toMatch(/animation:\s*none/);
  });

  it("puts the trim question and the side panel's errors over the screen, above the bar", () => {
    const ask = /\.ow-fullscreen-host:fullscreen \.ow-leave-confirm,\s*\.ow-player-screen:fullscreen \.ow-leave-confirm\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(ask).toMatch(/position:\s*absolute/);
    expect(ask).toMatch(/bottom:\s*calc\(var\(--ow-player-bar-h\)/);
    expect(ask).toMatch(/z-index:\s*6/);
    expect(css).toMatch(/\.ow-fullscreen-host:fullscreen \.ow-player-screen,\s*\.ow-player-screen:fullscreen\s*\{\s*position:\s*relative/);
    expect(body(".ow-fullscreen-errors")).toMatch(/position:\s*absolute/);
  });

  it("still hides the library behind the Player and the viewer, now inside the host", () => {
    expect(css).toMatch(/\.ow-library:has\(> \.ow-fullscreen-host > \.ow-player\) > :not\(\.ow-fullscreen-host\)/);
  });
});
