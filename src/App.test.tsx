import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Game, RecorderStatus, Settings, Theme } from "./types";

vi.mock("./api", () => ({
  getSettings: vi.fn(),
  getStatus: vi.fn(),
  getTheme: vi.fn(),
  onStatusChanged: vi.fn(),
  onThemeChanged: vi.fn(),
  pickFolder: vi.fn(),
  listMicrophones: vi.fn(),
  completeSetup: vi.fn(),
}));
vi.mock("./theme", () => ({ applyTheme: vi.fn() }));

import {
  getSettings,
  getStatus,
  getTheme,
  listMicrophones,
  onStatusChanged,
  onThemeChanged,
} from "./api";
import { applyTheme } from "./theme";
import App from "./App";

const hades: Game = {
  id: "steam:1145360",
  name: "Hades",
  installDir: "D:\\Steam\\steamapps\\common\\Hades",
  source: "steam",
  steamAppId: 1145360,
};

const theme: Theme = {
  gameId: hades.id,
  dominant: "#2a1a10",
  accent: "#e05a2b",
  surface: "#120a06",
  text: "#fbeee0",
  heroPath: null,
  coverPath: null,
  logoPath: null,
};

const settings = (setupComplete: boolean) => ({ setupComplete }) as Settings;

const buffering = (over: Partial<Extract<RecorderStatus, { state: "buffering" }>> = {}) =>
  ({
    state: "buffering",
    game: hades,
    encoder: "nvenc",
    audio: true,
    micLive: false,
    missingAudio: [],
    ...over,
  }) as RecorderStatus;

let statusHandler: (s: RecorderStatus) => void;
let themeHandler: (t: Theme) => void;
const unlistenStatus = vi.fn();
const unlistenTheme = vi.fn();

describe("App", () => {
  beforeEach(() => {
    vi.mocked(getSettings).mockReset().mockResolvedValue(settings(true));
    vi.mocked(getStatus).mockReset().mockResolvedValue({ state: "idle" });
    vi.mocked(getTheme).mockReset().mockResolvedValue(theme);
    vi.mocked(listMicrophones).mockReset().mockResolvedValue([]);
    vi.mocked(applyTheme).mockReset();
    unlistenStatus.mockReset();
    unlistenTheme.mockReset();
    vi.mocked(onStatusChanged)
      .mockReset()
      .mockImplementation(async (h) => {
        statusHandler = h;
        return unlistenStatus;
      });
    vi.mocked(onThemeChanged)
      .mockReset()
      .mockImplementation(async (h) => {
        themeHandler = h;
        return unlistenTheme;
      });
  });

  it("renders Setup when setup is not complete", async () => {
    vi.mocked(getSettings).mockResolvedValue(settings(false));
    render(<App />);
    expect(await screen.findByRole("button", { name: "Finish" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Library" })).not.toBeInTheDocument();
  });

  it("renders the Library when setup is complete", async () => {
    render(<App />);
    expect(await screen.findByRole("heading", { name: "Library" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Finish" })).not.toBeInTheDocument();
  });

  it("shows an error when the settings cannot be loaded", async () => {
    vi.mocked(getSettings).mockRejectedValue({ kind: "io", message: "settings.json is locked" });
    render(<App />);
    expect(await screen.findByRole("alert")).toHaveTextContent("settings.json is locked");
  });

  it("calls applyTheme when a theme-changed event arrives", async () => {
    render(<App />);
    await screen.findByRole("heading", { name: "Library" });
    await vi.waitFor(() => expect(onThemeChanged).toHaveBeenCalled());
    vi.mocked(applyTheme).mockClear();

    act(() => themeHandler(theme));
    expect(applyTheme).toHaveBeenCalledWith(theme);
  });

  it("applies the current theme of the game on start", async () => {
    vi.mocked(getStatus).mockResolvedValue(buffering());
    render(<App />);
    await vi.waitFor(() => expect(applyTheme).toHaveBeenCalledWith(theme));
    expect(getTheme).toHaveBeenCalledWith(hades.id);
  });

  it("stops listening when unmounted", async () => {
    const { unmount } = render(<App />);
    await vi.waitFor(() => expect(onThemeChanged).toHaveBeenCalled());
    await vi.waitFor(() => expect(onStatusChanged).toHaveBeenCalled());
    unmount();
    await vi.waitFor(() => {
      expect(unlistenStatus).toHaveBeenCalled();
      expect(unlistenTheme).toHaveBeenCalled();
    });
  });

  it("navigates between Library, Settings and About", async () => {
    const user = userEvent.setup();
    render(<App />);
    await screen.findByRole("heading", { name: "Library" });

    await user.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.getByRole("heading", { name: "Settings" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "About" }));
    expect(screen.getByRole("heading", { name: "About" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Library" }));
    expect(screen.getByRole("heading", { name: "Library" })).toBeInTheDocument();
  });

  describe("header status", () => {
    it("shows Idle", async () => {
      render(<App />);
      expect(await screen.findByText("Idle")).toBeInTheDocument();
    });

    it("shows Buffering, Paused and the failure message as status events arrive", async () => {
      render(<App />);
      await screen.findByText("Idle");

      act(() => statusHandler(buffering()));
      expect(screen.getByText("Buffering: Hades")).toBeInTheDocument();

      act(() => statusHandler({ state: "paused", game: hades }));
      expect(screen.getByText("Paused: Hades")).toBeInTheDocument();

      act(() => statusHandler({ state: "failed", message: "ffmpeg exited with code 1" }));
      expect(screen.getByText("ffmpeg exited with code 1")).toBeInTheDocument();
    });

    it("shows no chips when everything is recorded", async () => {
      vi.mocked(getStatus).mockResolvedValue(buffering());
      render(<App />);
      await screen.findByText("Buffering: Hades");
      expect(screen.queryByText("No game audio")).not.toBeInTheDocument();
      expect(screen.queryByText(/^Missing:/)).not.toBeInTheDocument();
      expect(screen.queryByTitle("Microphone is being recorded")).not.toBeInTheDocument();
    });

    it("warns when there is no game audio", async () => {
      vi.mocked(getStatus).mockResolvedValue(buffering({ audio: false }));
      render(<App />);
      expect(await screen.findByText("No game audio")).toBeInTheDocument();
    });

    it("lists missing audio sources", async () => {
      vi.mocked(getStatus).mockResolvedValue(
        buffering({ missingAudio: ["Microphone", "discord.exe"] }),
      );
      render(<App />);
      expect(await screen.findByText("Missing: Microphone, discord.exe")).toBeInTheDocument();
    });

    it("shows the microphone indicator when the microphone is live", async () => {
      vi.mocked(getStatus).mockResolvedValue(buffering({ micLive: true }));
      render(<App />);
      expect(await screen.findByTitle("Microphone is being recorded")).toBeInTheDocument();
    });
  });

  it("shows the shell after setup finishes", async () => {
    vi.mocked(getSettings).mockResolvedValue(settings(false));
    const { completeSetup, pickFolder } = await import("./api");
    vi.mocked(pickFolder).mockResolvedValue("D:\\Clips");
    vi.mocked(completeSetup).mockResolvedValue(settings(true));
    const user = userEvent.setup();
    render(<App />);
    await screen.findByRole("option", { name: "No microphone" });
    await user.click(screen.getByRole("button", { name: "Browse" }));
    await screen.findByText("D:\\Clips");
    await user.click(screen.getByRole("button", { name: "Finish" }));
    expect(await screen.findByRole("heading", { name: "Library" })).toBeInTheDocument();
  });
});
