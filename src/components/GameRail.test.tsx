import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Clip, GameCount, Screenshot, Theme } from "../types";

vi.mock("../api", () => ({
  getTheme: vi.fn(),
  listGames: vi.fn(),
  onClipSaved: vi.fn(),
  onLibraryChanged: vi.fn(),
  onGameOrderChanged: vi.fn(),
  setGameOrder: vi.fn(),
  listClips: vi.fn(),
  listScreenshots: vi.fn(),
  deleteGameClips: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

import { deleteGameClips, getTheme, listClips, listGames, listScreenshots, onClipSaved, onGameOrderChanged, onLibraryChanged, setGameOrder } from "../api";
import { resetGameArt } from "../lib/gameArt";
import GameRail from "./GameRail";

const themeOf = (gameId: string | null, coverPath: string | null = null, heroPath: string | null = null): Theme => ({
  gameId,
  dominant: "#111111",
  accent: "#7aa2f7",
  surface: "#111318",
  text: "#f2f2f2",
  heroPath,
  coverPath,
  logoPath: null,
});

const games: GameCount[] = [
  { gameId: "steam:1145360", gameName: "Hades", clips: 12 },
  { gameId: "steam:1240440", gameName: "Halo", clips: 4 },
];

let clipSaved: () => void;
let libraryChanged: () => void;
let gameOrderChanged: () => void;

describe("GameRail", () => {
  beforeEach(() => {
    resetGameArt();
    // No cached artwork: the default theme (no game id).
    vi.mocked(getTheme).mockReset().mockResolvedValue(themeOf(null));
    vi.mocked(listGames).mockReset().mockResolvedValue(games);
    vi.mocked(onClipSaved)
      .mockReset()
      .mockImplementation(async (h) => {
        clipSaved = () => h({} as never);
        return () => {};
      });
    vi.mocked(onLibraryChanged)
      .mockReset()
      .mockImplementation(async (h) => {
        libraryChanged = h;
        return () => {};
      });
    vi.mocked(onGameOrderChanged)
      .mockReset()
      .mockImplementation(async (h) => {
        gameOrderChanged = h;
        return () => {};
      });
    vi.mocked(setGameOrder).mockReset().mockResolvedValue(undefined);
    vi.mocked(listClips).mockReset().mockResolvedValue([]);
    vi.mocked(listScreenshots).mockReset().mockResolvedValue([]);
    vi.mocked(deleteGameClips).mockReset().mockResolvedValue({ clips: [], screenshots: [] });
  });

  it("lists All clips and each game with its count", async () => {
    render(<GameRail selected={null} onSelect={() => {}} reloadKey={0} />);
    expect(await screen.findByRole("button", { name: "Hades 12" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Halo 4" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "All clips 16" })).toHaveAttribute("aria-pressed", "true");
  });

  it("counts screenshots with the clips, lists a game with only screenshots, and spells both out in the tooltip", async () => {
    vi.mocked(listGames).mockResolvedValue([
      { gameId: "test:ember", gameName: "Ember Run", clips: 12, screenshots: 3 },
      { gameId: "test:harbor", gameName: "Night Harbor", clips: 1, screenshots: 0 },
      { gameId: "test:outpost", gameName: "Starfall Outpost", clips: 0, screenshots: 1 },
    ]);
    render(<GameRail selected={null} onSelect={() => {}} reloadKey={0} />);
    const ember = await screen.findByRole("button", { name: "Ember Run 15" });
    expect(ember).toHaveAttribute("data-tip", "Ember Run — 12 clips · 3 screenshots");
    expect(screen.getByRole("button", { name: "Night Harbor 1" })).toHaveAttribute("data-tip", "Night Harbor — 1 clip");
    expect(screen.getByRole("button", { name: "Starfall Outpost 1" })).toHaveAttribute("data-tip", "Starfall Outpost — 1 screenshot");
    expect(screen.getByRole("button", { name: "All clips 17" })).toHaveAttribute("data-tip", "All clips — 13 clips · 4 screenshots");
  });

  it("shows each game's artwork, cropped, and the monogram when it has none", async () => {
    vi.mocked(getTheme).mockImplementation(async (id) =>
      id === "steam:1145360" ? themeOf(id, "C:\\cache\\hades\\cover.jpg") : themeOf(null),
    );
    render(<GameRail selected={null} onSelect={() => {}} reloadKey={0} />);
    const hades = await screen.findByRole("button", { name: "Hades 12" });
    const art = await vi.waitFor(() => {
      const img = hades.querySelector("img");
      expect(img).not.toBeNull();
      return img as HTMLImageElement;
    });
    expect(art.getAttribute("src")).toBe(`http://asset.localhost/${encodeURIComponent("C:\\cache\\hades\\cover.jpg")}`);
    expect(art).toHaveAttribute("alt", "");
    const halo = screen.getByRole("button", { name: "Halo 4" });
    expect(halo.querySelector("img")).toBeNull();
    expect(within(halo).getByText("HA")).toBeInTheDocument();
  });

  it("uses the hero when there is no cover, and the monogram when the image fails", async () => {
    vi.mocked(getTheme).mockImplementation(async (id) => themeOf(id, null, `C:\\cache\\${id}\\hero.jpg`));
    render(<GameRail selected={null} onSelect={() => {}} reloadKey={0} />);
    const halo = await screen.findByRole("button", { name: "Halo 4" });
    const img = await vi.waitFor(() => {
      const found = halo.querySelector("img");
      expect(found).not.toBeNull();
      return found as HTMLImageElement;
    });
    expect(img.getAttribute("src")).toContain("hero.jpg");
    fireEvent.error(img);
    expect(halo.querySelector("img")).toBeNull();
    expect(within(halo).getByText("HA")).toBeInTheDocument();
  });

  it("shows the Desktop entry with a screen icon and asks for no artwork for it", async () => {
    vi.mocked(listGames).mockResolvedValue([...games, { gameId: "desktop", gameName: "Desktop", clips: 3 }]);
    render(<GameRail selected={null} onSelect={() => {}} reloadKey={0} />);
    const desktop = await screen.findByRole("button", { name: "Desktop 3" });
    expect(desktop.querySelector(".ow-desktop-icon svg")).not.toBeNull();
    expect(desktop.querySelector("img")).toBeNull();
    expect(within(desktop).queryByText("DE")).not.toBeInTheDocument();
    await vi.waitFor(() => expect(getTheme).toHaveBeenCalledWith("steam:1145360"));
    expect(getTheme).not.toHaveBeenCalledWith("desktop");
  });

  it("marks the selected game and reports selections", async () => {
    const onSelect = vi.fn();
    const user = userEvent.setup();
    render(<GameRail selected="steam:1145360" onSelect={onSelect} reloadKey={0} />);
    const hades = await screen.findByRole("button", { name: "Hades 12" });
    expect(hades).toHaveAttribute("aria-pressed", "true");
    await user.click(screen.getByRole("button", { name: "Halo 4" }));
    expect(onSelect).toHaveBeenCalledWith("steam:1240440");
    await user.click(screen.getByRole("button", { name: /^All clips/ }));
    expect(onSelect).toHaveBeenCalledWith(null);
  });

  it("reloads on clip-saved, library-changed and a new reload key", async () => {
    const { rerender } = render(<GameRail selected={null} onSelect={() => {}} reloadKey={0} />);
    await screen.findByRole("button", { name: "Hades 12" });
    await vi.waitFor(() => expect(onLibraryChanged).toHaveBeenCalled());

    vi.mocked(listGames).mockResolvedValue([{ ...games[0], clips: 13 }]);
    act(() => clipSaved());
    expect(await screen.findByRole("button", { name: "Hades 13" })).toBeInTheDocument();

    vi.mocked(listGames).mockResolvedValue([{ ...games[0], clips: 14 }]);
    act(() => libraryChanged());
    expect(await screen.findByRole("button", { name: "Hades 14" })).toBeInTheDocument();

    vi.mocked(listGames).mockResolvedValue([{ ...games[0], clips: 15 }]);
    rerender(<GameRail selected={null} onSelect={() => {}} reloadKey={1} />);
    expect(await screen.findByRole("button", { name: "Hades 15" })).toBeInTheDocument();
  });

  it("falls back to All clips when the selected game no longer has clips", async () => {
    const onSelect = vi.fn();
    render(<GameRail selected="steam:999" onSelect={onSelect} reloadKey={0} />);
    await screen.findByRole("button", { name: "Hades 12" });
    expect(onSelect).toHaveBeenCalledWith(null);
  });

  // ---- game order ----

  const three: GameCount[] = [
    { gameId: "test:ember", gameName: "Ember Run", clips: 3 },
    { gameId: "desktop", gameName: "Desktop", clips: 2 },
    { gameId: "medal:edits", gameName: "Medal edits", clips: 1 },
  ];
  const shownOrder = () =>
    screen.getAllByRole("button").filter((b) => b.classList.contains("ow-game")).map((b) => b.dataset.gameId);

  /** Lays the game tiles out 56 px apart from y = 100 (48 px high), the rail from y = 0, and
   *  the scrolling sidebar from 0 to 300. */
  function layout() {
    return vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const tiles = Array.from(document.querySelectorAll<HTMLElement>(".ow-game"));
      const i = tiles.indexOf(this);
      const box = (top: number, height: number) =>
        ({ top, bottom: top + height, height, left: 0, right: 48, width: 48, x: 0, y: top, toJSON: () => ({}) }) as DOMRect;
      if (i >= 0) return box(100 + i * 56, 48);
      if (this.classList.contains("ow-sidebar-games")) return box(0, 300);
      return box(0, 400);
    });
  }

  function renderRail(onSelect = vi.fn(), selected: string | null = null) {
    vi.mocked(listGames).mockResolvedValue(three);
    // The backend: a stored order is what the games come in next.
    vi.mocked(setGameOrder).mockImplementation(async (ids) => {
      const games = (await vi.mocked(listGames).getMockImplementation()?.()) ?? three;
      vi.mocked(listGames).mockResolvedValue(ids.map((id) => games.find((g) => g.gameId === id)!));
    });
    const view = render(
      <div className="ow-sidebar-games">
        <GameRail selected={selected} onSelect={onSelect} reloadKey={0} />
      </div>,
    );
    return { ...view, onSelect };
  }

  const tile = (name: RegExp) => screen.getByRole("button", { name });

  it("offers Move up, Move down and Delete all clips in a game's menu, and no menu on All clips", async () => {
    renderRail();
    fireEvent.contextMenu(await screen.findByRole("button", { name: /^Ember Run/ }));
    let menu = screen.getByRole("menu", { name: "Ember Run" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Move down", "Delete all…"]);
    fireEvent.keyDown(menu, { key: "Escape" });

    fireEvent.contextMenu(tile(/^Desktop/));
    menu = screen.getByRole("menu", { name: "Desktop" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Move up", "Move down", "Delete all…"]);
    fireEvent.keyDown(menu, { key: "Escape" });

    fireEvent.contextMenu(tile(/^Medal edits/));
    menu = screen.getByRole("menu", { name: "Medal edits" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Move up", "Delete all…"]);
    fireEvent.keyDown(menu, { key: "Escape" });

    fireEvent.contextMenu(tile(/^All clips/));
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
  });

  it("moves a game from its menu at once, stores the whole order by id and announces it", async () => {
    const user = userEvent.setup();
    renderRail();
    fireEvent.contextMenu(await screen.findByRole("button", { name: /^Ember Run/ }));
    await user.click(screen.getByRole("menuitem", { name: "Move down" }));
    expect(shownOrder()).toEqual(["desktop", "test:ember", "medal:edits"]);
    expect(setGameOrder).toHaveBeenCalledWith(["desktop", "test:ember", "medal:edits"]);
    expect(await screen.findByText("Ember Run moved to position 2 of 3.")).toBeInTheDocument();
    expect(tile(/^Ember Run/)).toHaveFocus();
  });

  it("moves the focused game with Alt+Up and Alt+Down, keeping the focus on it", async () => {
    renderRail();
    const desktop = await screen.findByRole("button", { name: /^Desktop/ });
    expect(desktop).toHaveAttribute("aria-keyshortcuts", "Alt+ArrowUp Alt+ArrowDown");
    desktop.focus();
    fireEvent.keyDown(desktop, { key: "ArrowUp", altKey: true });
    expect(shownOrder()).toEqual(["desktop", "test:ember", "medal:edits"]);
    expect(setGameOrder).toHaveBeenLastCalledWith(["desktop", "test:ember", "medal:edits"]);
    expect(tile(/^Desktop/)).toHaveFocus();
    // Already on top: nothing happens.
    fireEvent.keyDown(tile(/^Desktop/), { key: "ArrowUp", altKey: true });
    expect(setGameOrder).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(tile(/^Desktop/), { key: "ArrowDown", altKey: true });
    expect(shownOrder()).toEqual(["test:ember", "desktop", "medal:edits"]);
  });

  it("opens the menu from the keyboard (Shift+F10)", async () => {
    renderRail();
    fireEvent.keyDown(await screen.findByRole("button", { name: /^Desktop/ }), { key: "F10", shiftKey: true });
    expect(screen.getByRole("menu", { name: "Desktop" })).toBeInTheDocument();
  });

  it("drags a game to a new place with a drop line, without tooltips, and the release selects nothing", async () => {
    const boxes = layout();
    const { onSelect } = renderRail();
    const medal = await screen.findByRole("button", { name: /^Medal edits/ });
    expect(medal).toHaveAttribute("data-tip");
    fireEvent.pointerDown(medal, { button: 0, isPrimary: true, pointerId: 1, clientX: 24, clientY: 236 });
    fireEvent.pointerMove(window, { buttons: 1, pointerId: 1, clientX: 24, clientY: 110 });
    const line = document.querySelector<HTMLElement>(".ow-games-drop");
    expect(line).not.toBeNull();
    expect(line!.style.top).toBe("97px");
    expect(medal).toHaveClass("ow-game-dragged");
    expect(tile(/^Ember Run/)).not.toHaveAttribute("data-tip");
    fireEvent.pointerUp(window, { pointerId: 1, clientX: 24, clientY: 110 });
    fireEvent.click(medal);
    expect(document.querySelector(".ow-games-drop")).toBeNull();
    expect(shownOrder()).toEqual(["medal:edits", "test:ember", "desktop"]);
    expect(setGameOrder).toHaveBeenCalledWith(["medal:edits", "test:ember", "desktop"]);
    expect(onSelect).not.toHaveBeenCalledWith("medal:edits");
    boxes.mockRestore();
  });

  it("keeps a press that hardly moves a click that selects the game", async () => {
    const boxes = layout();
    const { onSelect } = renderRail();
    const ember = await screen.findByRole("button", { name: /^Ember Run/ });
    fireEvent.pointerDown(ember, { button: 0, isPrimary: true, pointerId: 1, clientX: 24, clientY: 124 });
    fireEvent.pointerMove(window, { buttons: 1, pointerId: 1, clientX: 25, clientY: 126 });
    fireEvent.pointerUp(window, { pointerId: 1, clientX: 25, clientY: 126 });
    fireEvent.click(ember);
    expect(onSelect).toHaveBeenCalledWith("test:ember");
    expect(setGameOrder).not.toHaveBeenCalled();
    boxes.mockRestore();
  });

  it("cancels a drag with Escape", async () => {
    const boxes = layout();
    const { onSelect } = renderRail();
    const ember = await screen.findByRole("button", { name: /^Ember Run/ });
    fireEvent.pointerDown(ember, { button: 0, isPrimary: true, pointerId: 1, clientX: 24, clientY: 124 });
    fireEvent.pointerMove(window, { buttons: 1, pointerId: 1, clientX: 24, clientY: 260 });
    expect(document.querySelector(".ow-games-drop")).not.toBeNull();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(document.querySelector(".ow-games-drop")).toBeNull();
    fireEvent.pointerUp(window, { pointerId: 1, clientX: 24, clientY: 260 });
    fireEvent.click(ember);
    expect(shownOrder()).toEqual(["test:ember", "desktop", "medal:edits"]);
    expect(setGameOrder).not.toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
    expect(await screen.findByText("Move cancelled.")).toBeInTheDocument();
    boxes.mockRestore();
  });

  it("lets a key press on a game select it after a drag cancelled with Escape and released elsewhere", async () => {
    const boxes = layout();
    const { onSelect } = renderRail();
    const ember = await screen.findByRole("button", { name: /^Ember Run/ });
    fireEvent.pointerDown(ember, { button: 0, isPrimary: true, pointerId: 1, clientX: 24, clientY: 124 });
    fireEvent.pointerMove(window, { buttons: 1, pointerId: 1, clientX: 24, clientY: 260 });
    fireEvent.keyDown(window, { key: "Escape" });
    // Released outside the tile: no click reaches it.
    fireEvent.pointerUp(window, { pointerId: 1, clientX: 200, clientY: 260 });
    await act(() => new Promise((r) => setTimeout(r, 0)));
    // Later, Enter on the focused tile (a click with no pointer).
    fireEvent.click(tile(/^Desktop/));
    expect(onSelect).toHaveBeenCalledWith("desktop");
    boxes.mockRestore();
  });

  it("stores quick moves one after another, in the order they were made", async () => {
    renderRail();
    const stored: string[][] = [];
    const finish: (() => void)[] = [];
    vi.mocked(setGameOrder).mockImplementation(
      (ids) =>
        new Promise<void>((resolve) => {
          stored.push(ids);
          finish.push(resolve);
        }),
    );
    const ember = await screen.findByRole("button", { name: /^Ember Run/ });
    fireEvent.keyDown(ember, { key: "ArrowDown", altKey: true });
    fireEvent.keyDown(tile(/^Ember Run/), { key: "ArrowDown", altKey: true });
    expect(shownOrder()).toEqual(["desktop", "medal:edits", "test:ember"]);
    // The second waits for the first to be stored.
    expect(stored).toEqual([["desktop", "test:ember", "medal:edits"]]);
    await act(async () => finish[0]());
    await vi.waitFor(() => expect(stored).toHaveLength(2));
    expect(stored[1]).toEqual(["desktop", "medal:edits", "test:ember"]);
    // Nothing reloads the older order in between.
    expect(shownOrder()).toEqual(["desktop", "medal:edits", "test:ember"]);
    await act(async () => finish[1]());
  });

  it("shows no older order when an earlier move's order-changed event comes while a later move is queued", async () => {
    renderRail();
    const finish: (() => void)[] = [];
    vi.mocked(setGameOrder).mockImplementation(
      (ids) =>
        new Promise<void>((resolve) => {
          finish.push(() => {
            vi.mocked(listGames).mockResolvedValue(ids.map((id) => three.find((g) => g.gameId === id)!));
            resolve();
          });
        }),
    );
    const ember = await screen.findByRole("button", { name: /^Ember Run/ });
    await vi.waitFor(() => expect(onGameOrderChanged).toHaveBeenCalled());
    fireEvent.keyDown(ember, { key: "ArrowDown", altKey: true });
    fireEvent.keyDown(tile(/^Ember Run/), { key: "ArrowDown", altKey: true });
    await act(async () => finish[0]());
    // The first order is stored and announced; the second is still on its way.
    act(() => gameOrderChanged());
    await act(() => new Promise((r) => setTimeout(r, 0)));
    expect(shownOrder()).toEqual(["desktop", "medal:edits", "test:ember"]);
    // The same for the library's own reloads in between.
    act(() => libraryChanged());
    await act(() => new Promise((r) => setTimeout(r, 0)));
    expect(shownOrder()).toEqual(["desktop", "medal:edits", "test:ember"]);
    // When the queue drains, the stored order is read back.
    const reads = vi.mocked(listGames).mock.calls.length;
    await act(async () => finish[1]());
    await vi.waitFor(() => expect(vi.mocked(listGames).mock.calls.length).toBeGreaterThan(reads));
    expect(shownOrder()).toEqual(["desktop", "medal:edits", "test:ember"]);
    // With nothing on its way, an order change from elsewhere reloads again.
    vi.mocked(listGames).mockResolvedValue([three[2], three[0], three[1]]);
    act(() => gameOrderChanged());
    await vi.waitFor(() => expect(shownOrder()).toEqual(["medal:edits", "test:ember", "desktop"]));
  });

  it("does not put an older order back when an earlier move fails while a later one is queued", async () => {
    renderRail();
    const settle: ((ok: boolean) => void)[] = [];
    vi.mocked(setGameOrder).mockImplementation(
      (ids) =>
        new Promise<void>((resolve, reject) => {
          settle.push((ok) => {
            if (!ok) return reject({ kind: "db", message: "database is locked" });
            vi.mocked(listGames).mockResolvedValue(ids.map((id) => three.find((g) => g.gameId === id)!));
            resolve();
          });
        }),
    );
    const ember = await screen.findByRole("button", { name: /^Ember Run/ });
    fireEvent.keyDown(ember, { key: "ArrowDown", altKey: true });
    fireEvent.keyDown(tile(/^Ember Run/), { key: "ArrowDown", altKey: true });
    await act(async () => settle[0](false));
    expect(await screen.findByText("Could not change the order")).toBeInTheDocument();
    await act(() => new Promise((r) => setTimeout(r, 0)));
    expect(shownOrder()).toEqual(["desktop", "medal:edits", "test:ember"]);
    await vi.waitFor(() => expect(settle).toHaveLength(2));
    await act(async () => settle[1](true));
    await vi.waitFor(() => expect(shownOrder()).toEqual(["desktop", "medal:edits", "test:ember"]));
  });

  it("scrolls the sidebar while a drag is held near its bottom edge", async () => {
    const boxes = layout();
    const frames: FrameRequestCallback[] = [];
    const raf = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => frames.push(cb));
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});
    renderRail();
    const scroller = document.querySelector<HTMLElement>(".ow-sidebar-games")!;
    let scrollTop = 0;
    Object.defineProperty(scroller, "scrollTop", { get: () => scrollTop, set: (v: number) => (scrollTop = v), configurable: true });
    const ember = await screen.findByRole("button", { name: /^Ember Run/ });
    fireEvent.pointerDown(ember, { button: 0, isPrimary: true, pointerId: 1, clientX: 24, clientY: 124 });
    fireEvent.pointerMove(window, { buttons: 1, pointerId: 1, clientX: 24, clientY: 298 });
    act(() => frames.shift()?.(0));
    expect(scrollTop).toBeGreaterThan(0);
    const after = scrollTop;
    act(() => frames.shift()?.(16));
    expect(scrollTop).toBeGreaterThan(after);
    fireEvent.pointerUp(window, { pointerId: 1, clientX: 24, clientY: 298 });
    raf.mockRestore();
    vi.mocked(window.cancelAnimationFrame).mockRestore();
    boxes.mockRestore();
  });

  it("puts the stored order back and says so when it cannot be stored", async () => {
    renderRail();
    vi.mocked(setGameOrder).mockRejectedValue({ kind: "db", message: "database is locked" });
    const desktop = await screen.findByRole("button", { name: /^Desktop/ });
    fireEvent.keyDown(desktop, { key: "ArrowUp", altKey: true });
    expect(shownOrder()).toEqual(["desktop", "test:ember", "medal:edits"]);
    expect(await screen.findByText("Could not change the order")).toBeInTheDocument();
    await vi.waitFor(() => expect(shownOrder()).toEqual(["test:ember", "desktop", "medal:edits"]));
  });

  it("reloads when the order changed elsewhere", async () => {
    renderRail();
    await screen.findByRole("button", { name: /^Ember Run/ });
    await vi.waitFor(() => expect(onGameOrderChanged).toHaveBeenCalled());
    vi.mocked(listGames).mockResolvedValue([three[2], three[0], three[1]]);
    act(() => gameOrderChanged());
    await vi.waitFor(() => expect(shownOrder()).toEqual(["medal:edits", "test:ember", "desktop"]));
  });

  // ---- delete all clips of a game ----

  const clipOf = (id: number, gameId: string, favourite = false) => ({ id, gameId, gameName: gameId, favourite }) as Clip;

  async function openDeleteAll(name: RegExp) {
    fireEvent.contextMenu(await screen.findByRole("button", { name }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Delete all…" }));
    return screen.findByRole("alertdialog");
  }

  it("counts the game's clips afresh, keeps favourites, deletes the others and reports it", async () => {
    vi.mocked(listClips).mockResolvedValue([
      clipOf(1, "test:ember"),
      clipOf(2, "test:ember", true),
      clipOf(3, "desktop"),
      clipOf(4, "test:ember"),
    ]);
    vi.mocked(deleteGameClips).mockResolvedValue({
      clips: [
        { clipId: 1, deleted: true, reason: null, detail: null },
        { clipId: 4, deleted: false, reason: "open", detail: null },
      ],
      screenshots: [],
    });
    renderRail();
    (await screen.findByRole("button", { name: /^Ember Run/ })).focus();
    const dialog = await openDeleteAll(/^Ember Run/);
    expect(await within(dialog).findByRole("heading", { name: "Delete 2 clips of Ember Run?" })).toBeInTheDocument();
    expect(within(dialog).getByText(/^1 favourite is kept\./)).toBeInTheDocument();
    expect(listClips).toHaveBeenCalledTimes(1);
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    vi.mocked(listGames).mockResolvedValue([{ ...three[0], clips: 2 }, three[1], three[2]]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete 2 clips" }));
    await vi.waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(deleteGameClips).toHaveBeenCalledWith("test:ember", [1, 4], []);
    expect(await screen.findByText("Deleted 1 of 2 clips")).toBeInTheDocument();
    expect(screen.getByText("Not deleted: 1 clip open in the player or the Editor.")).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Ember Run 2" })).toBeInTheDocument();
    // The game is still there: the focus is back on it.
    expect(screen.getByRole("button", { name: "Ember Run 2" })).toHaveFocus();
  });

  const shotOf = (id: number, gameId: string, favourite = false) => ({ id, gameId, gameName: gameId, favourite }) as Screenshot;

  it("deletes the game's screenshots with its clips, naming both counts and keeping favourites of both kinds", async () => {
    vi.mocked(listClips).mockResolvedValue([clipOf(1, "test:ember"), clipOf(2, "test:ember", true)]);
    vi.mocked(listScreenshots).mockResolvedValue([shotOf(1, "test:ember"), shotOf(5, "test:ember"), shotOf(6, "test:ember", true), shotOf(7, "desktop")]);
    vi.mocked(deleteGameClips).mockResolvedValue({
      clips: [{ clipId: 1, deleted: true, reason: null, detail: null }],
      screenshots: [
        { screenshotId: 1, deleted: true, reason: null, detail: null },
        { screenshotId: 5, deleted: true, reason: null, detail: null },
      ],
    });
    renderRail();
    const dialog = await openDeleteAll(/^Ember Run/);
    expect(await within(dialog).findByRole("heading", { name: "Delete 1 clip and 2 screenshots of Ember Run?" })).toBeInTheDocument();
    expect(within(dialog).getByText("2 favourites are kept. They go to the Recycle Bin if the drive has one.")).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete 1 clip and 2 screenshots" }));
    await vi.waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(deleteGameClips).toHaveBeenCalledWith("test:ember", [1], [1, 5]);
    expect(await screen.findByText("Deleted 1 clip and 2 screenshots")).toBeInTheDocument();
  });

  it("deletes a game that has only screenshots", async () => {
    vi.mocked(listScreenshots).mockResolvedValue([shotOf(3, "medal:edits")]);
    renderRail();
    const dialog = await openDeleteAll(/^Medal edits/);
    expect(await within(dialog).findByRole("heading", { name: "Delete 1 screenshot of Medal edits?" })).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete 1 screenshot" }));
    await vi.waitFor(() => expect(deleteGameClips).toHaveBeenCalledWith("medal:edits", [], [3]));
  });

  it("keeps the focus in the delete-all dialog while deleting, and after a refused batch Escape still closes it", async () => {
    vi.mocked(listClips).mockResolvedValue([clipOf(1, "test:ember")]);
    let refuse: (e: unknown) => void = () => {};
    vi.mocked(deleteGameClips).mockImplementation(() => new Promise((_, reject) => (refuse = reject)));
    renderRail();
    const dialog = await openDeleteAll(/^Ember Run/);
    fireEvent.click(await within(dialog).findByRole("button", { name: "Delete 1 clip" }));
    expect(dialog).toHaveFocus();
    await act(async () => refuse({ kind: "invalidInput", message: "the clips folder is already being moved" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent("already being moved");
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("reports a clip the backend kept as a favourite (starred after the dialog opened)", async () => {
    vi.mocked(listClips).mockResolvedValue([clipOf(1, "test:ember"), clipOf(4, "test:ember")]);
    vi.mocked(deleteGameClips).mockResolvedValue({
      clips: [
        { clipId: 1, deleted: true, reason: null, detail: null },
        { clipId: 4, deleted: false, reason: "favourite", detail: null },
      ],
      screenshots: [],
    });
    renderRail();
    const dialog = await openDeleteAll(/^Ember Run/);
    fireEvent.click(await within(dialog).findByRole("button", { name: "Delete 2 clips" }));
    expect(await screen.findByText("Deleted 1 of 2 clips")).toBeInTheDocument();
    expect(screen.getByText("Not deleted: 1 clip is a favourite (kept).")).toBeInTheDocument();
  });

  it("deletes nothing when every clip is a favourite, and Cancel deletes nothing either", async () => {
    vi.mocked(listClips).mockResolvedValue([clipOf(1, "desktop", true), clipOf(2, "desktop", true)]);
    renderRail();
    let dialog = await openDeleteAll(/^Desktop/);
    expect(await within(dialog).findByRole("heading", { name: "Nothing to delete" })).toBeInTheDocument();
    expect(within(dialog).getByText("Every clip of Desktop is a favourite, and favourites are kept.")).toBeInTheDocument();
    expect(within(dialog).queryByRole("button", { name: /^Delete/ })).not.toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "OK" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();

    vi.mocked(listClips).mockResolvedValue([clipOf(5, "medal:edits")]);
    dialog = await openDeleteAll(/^Medal edits/);
    expect(await within(dialog).findByRole("heading", { name: "Delete 1 clip of Medal edits?" })).toBeInTheDocument();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(deleteGameClips).not.toHaveBeenCalled();
  });

  it("falls back to All clips when the shown game's clips are all deleted", async () => {
    vi.mocked(listClips).mockResolvedValue([clipOf(1, "desktop"), clipOf(2, "desktop")]);
    vi.mocked(deleteGameClips).mockResolvedValue({
      clips: [
        { clipId: 1, deleted: true, reason: null, detail: null },
        { clipId: 2, deleted: true, reason: null, detail: null },
      ],
      screenshots: [],
    });
    const { onSelect } = renderRail(vi.fn(), "desktop");
    (await screen.findByRole("button", { name: /^Desktop/ })).focus();
    const dialog = await openDeleteAll(/^Desktop/);
    vi.mocked(listGames).mockResolvedValue([three[0], three[2]]);
    fireEvent.click(await within(dialog).findByRole("button", { name: "Delete 2 clips" }));
    expect(await screen.findByText("Deleted 2 clips")).toBeInTheDocument();
    await vi.waitFor(() => expect(onSelect).toHaveBeenCalledWith(null));
    expect(screen.queryByRole("button", { name: /^Desktop/ })).not.toBeInTheDocument();
    // Its tile went with it: the focus goes to All clips, not to the page.
    expect(screen.getByRole("button", { name: /^All clips/ })).toHaveFocus();
  });

  it("shows a deletion that failed as a whole in the dialog", async () => {
    vi.mocked(listClips).mockResolvedValue([clipOf(1, "desktop")]);
    vi.mocked(deleteGameClips).mockRejectedValue({ kind: "busy", message: "the clips folder is being moved" });
    renderRail();
    const dialog = await openDeleteAll(/^Desktop/);
    fireEvent.click(await within(dialog).findByRole("button", { name: "Delete 1 clip" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Could not delete the clips");
    expect(within(dialog).getByRole("button", { name: "Delete 1 clip" })).toBeEnabled();
  });
});
