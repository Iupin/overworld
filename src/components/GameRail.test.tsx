import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { GameCount, Theme } from "../types";

vi.mock("../api", () => ({
  getTheme: vi.fn(),
  listGames: vi.fn(),
  onClipSaved: vi.fn(),
  onLibraryChanged: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

import { getTheme, listGames, onClipSaved, onLibraryChanged } from "../api";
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
  });

  it("lists All clips and each game with its count", async () => {
    render(<GameRail selected={null} onSelect={() => {}} reloadKey={0} />);
    expect(await screen.findByRole("button", { name: "Hades 12" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Halo 4" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "All clips 16" })).toHaveAttribute("aria-pressed", "true");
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
});
