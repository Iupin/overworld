import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { GameCount } from "../types";

vi.mock("../api", () => ({
  listGames: vi.fn(),
  onClipSaved: vi.fn(),
  onLibraryChanged: vi.fn(),
}));

import { listGames, onClipSaved, onLibraryChanged } from "../api";
import GameRail from "./GameRail";

const games: GameCount[] = [
  { gameId: "steam:1145360", gameName: "Hades", clips: 12 },
  { gameId: "steam:1240440", gameName: "Halo", clips: 4 },
];

let clipSaved: () => void;
let libraryChanged: () => void;

describe("GameRail", () => {
  beforeEach(() => {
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
