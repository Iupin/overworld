import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Clip, Game, RecorderStatus, Settings, Theme } from "./types";

// The real window, as the title bar and the start-up visibility check see it.
const appWindow = {
  isVisible: vi.fn(),
  isMinimized: vi.fn(),
  isMaximized: vi.fn(async () => false),
  onResized: vi.fn(async () => () => {}),
  minimize: vi.fn(async () => {}),
  toggleMaximize: vi.fn(async () => {}),
  close: vi.fn(async () => {}),
};
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => appWindow }));

vi.mock("./api", () => ({
  normaliseClip: vi.fn(async () => {}),
  normaliseQueue: vi.fn(async () => []),
  setOpenClip: vi.fn(async () => {}),
  onClipLoudness: vi.fn(async () => () => {}),
  getSettings: vi.fn(),
  getStatus: vi.fn(),
  getTheme: vi.fn(),
  onStatusChanged: vi.fn(),
  onThemeChanged: vi.fn(),
  pickFolder: vi.fn(),
  listMicrophones: vi.fn(),
  completeSetup: vi.fn(),
  listClips: vi.fn(),
  listScreenshots: vi.fn(async () => []),
  listGames: vi.fn(),
  listTags: vi.fn(),
  rescanLibrary: vi.fn(),
  deleteClip: vi.fn(),
  onClipSaved: vi.fn(),
  onClipSaveFailed: vi.fn(),
  onLibraryChanged: vi.fn(),
  onGameOrderChanged: vi.fn(),
  onMainWindowShown: vi.fn(),
  onRecordingRestarted: vi.fn(),
  listAudioApps: vi.fn(),
  getAbout: vi.fn(),
  ignoreCurrentGame: vi.fn(),
  updateSettings: vi.fn(),
  moveClipsDir: vi.fn(),
  saveClipNow: vi.fn(),
  onScreenshotSaved: vi.fn(async () => () => {}),
  onScreenshotFailed: vi.fn(async () => () => {}),
  onScreenshotNothing: vi.fn(async () => () => {}),
  revealScreenshot: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));
vi.mock("./theme", () => ({ applyTheme: vi.fn() }));
vi.mock("./lib/updates", () => ({
  getUpdateState: vi.fn(async () => ({ state: "idle" })),
  onUpdateState: vi.fn(async () => () => {}),
  checkForUpdate: vi.fn(),
  installUpdate: vi.fn(),
  whatsNewAtStartup: vi.fn(),
  whatsNewSeen: vi.fn(async () => {}),
  whatsNewCurrent: vi.fn(),
}));
import { whatsNewAtStartup, whatsNewSeen } from "./lib/updates";
vi.mock("./lib/ffmpeg", async (real) => ({
  ...(await real<typeof import("./lib/ffmpeg")>()),
  getFfmpegState: vi.fn(),
  onFfmpegState: vi.fn(),
  downloadFfmpeg: vi.fn(),
  cancelFfmpeg: vi.fn(),
  takeFfmpegOffer: vi.fn(),
  pickCustomFfmpeg: vi.fn(),
  useManagedFfmpeg: vi.fn(),
}));
import { downloadFfmpeg, getFfmpegState, onFfmpegState, takeFfmpegOffer, type FfmpegStatus } from "./lib/ffmpeg";
import { MANAGED, ffmpegStatus } from "./components/Ffmpeg.fixtures";

import {
  getAbout,
  getSettings,
  getStatus,
  getTheme,
  ignoreCurrentGame,
  listAudioApps,
  listClips,
  listGames,
  listMicrophones,
  listTags,
  onClipSaved,
  onClipSaveFailed,
  onLibraryChanged,
  onGameOrderChanged,
  onMainWindowShown,
  onRecordingRestarted,
  onScreenshotFailed,
  onScreenshotNothing,
  onScreenshotSaved,
  onStatusChanged,
  onThemeChanged,
  rescanLibrary,
  revealScreenshot,
  listScreenshots,
  saveClipNow,
} from "./api";
import { applyTheme } from "./theme";
import App, { OPEN_SCREENSHOT_MS } from "./App";
import { RESTARTED_TOAST_MS, SAVED_TOAST_MS } from "./components/Toasts";

beforeEach(() => {
  appWindow.isVisible.mockReset().mockResolvedValue(true);
  appWindow.isMinimized.mockReset().mockResolvedValue(false);
});


const lantern: Game = {
  id: "steam:4100010",
  name: "Lantern Deep",
  installDir: "D:\\Steam\\steamapps\\common\\Lantern Deep",
  source: "steam",
  steamAppId: 4100010,
};

const theme: Theme = {
  gameId: lantern.id,
  dominant: "#2a1a10",
  accent: "#e05a2b",
  surface: "#120a06",
  text: "#fbeee0",
  heroPath: null,
  coverPath: null,
  logoPath: null,
};

const settings = (setupComplete: boolean): Settings => ({
  setupComplete,
  clipsDir: setupComplete ? "D:\\Clips" : null,
  hotkey: "Alt+F10",
  clipSeconds: 30,
  maxHeight: 1440,
  fps: 60,
  bitrate: "medium",
  autostart: true,
  manualGames: [],
  ignoredExes: [],
  forceLegacyCapture: false,
  audio: { microphone: null, micVolume: 100, allowedApps: [] },
});

const buffering = (over: Partial<Extract<RecorderStatus, { state: "buffering" }>> = {}) =>
  ({
    state: "buffering",
    game: lantern,
    encoder: "nvenc",
    audio: true,
    micLive: false,
    missingAudio: [],
    ...over,
  }) as RecorderStatus;

const clip = (id: number, name: string, game: { id: string; name: string }): Clip => ({
  id,
  path: `D:\\Clips\\${game.name}\\${name}.mp4`,
  gameId: game.id,
  gameName: game.name,
  name,
  createdAt: 1_765_500_000 + id,
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [],
});
const lanternClip = clip(1, "Boss run", lantern);
const harborClip = clip(2, "Warthog", { id: "steam:4100020", name: "Glass Harbor" });
const harborTheme: Theme = { ...theme, gameId: "steam:4100020", accent: "#44aa66" };
const liveTheme: Theme = { ...theme, gameId: null, accent: "#7aa2f7" };

let statusHandler: (s: RecorderStatus) => void;
let savedHandlers: ((c: Clip) => void)[] = [];
let windowShownHandler: ((shown: boolean) => void) | null = null;
let saveFailedHandler: (f: { message: string }) => void;
let restartedHandler: (() => void) | null = null;
let themeHandler: (t: Theme) => void;
let ffmpegHandler: ((s: FfmpegStatus) => void) | null = null;
const unlistenStatus = vi.fn();
const unlistenTheme = vi.fn();

describe("App", () => {
  beforeEach(() => {
    vi.mocked(getFfmpegState).mockReset().mockResolvedValue(ffmpegStatus(MANAGED));
    ffmpegHandler = null;
    vi.mocked(onFfmpegState)
      .mockReset()
      .mockImplementation(async (h) => {
        ffmpegHandler = h;
        return () => {};
      });
    vi.mocked(downloadFfmpeg).mockReset().mockResolvedValue(ffmpegStatus(null));
    vi.mocked(takeFfmpegOffer).mockReset().mockResolvedValue(false);
    vi.mocked(getSettings).mockReset().mockResolvedValue(settings(true));
    vi.mocked(getStatus).mockReset().mockResolvedValue({ state: "idle" });
    vi.mocked(whatsNewAtStartup).mockReset().mockResolvedValue(null);
    vi.mocked(whatsNewSeen).mockClear();
    vi.mocked(getTheme).mockReset().mockResolvedValue(theme);
    vi.mocked(listMicrophones).mockReset().mockResolvedValue([]);
    vi.mocked(listAudioApps).mockReset().mockResolvedValue([]);
    vi.mocked(getAbout).mockReset().mockResolvedValue({
      appVersion: "1.0.0",
      appLicense: "MIT License",
      thirdPartyNotices: "Third-party notices for Overworld",
      legacyCapture: false,
    });
    vi.mocked(listClips).mockReset().mockResolvedValue([lanternClip, harborClip]);
    vi.mocked(listGames).mockReset().mockResolvedValue([
      { gameId: lantern.id, gameName: "Lantern Deep", clips: 1 },
      { gameId: harborClip.gameId, gameName: "Glass Harbor", clips: 1 },
    ]);
    vi.mocked(listTags).mockReset().mockResolvedValue([]);
    vi.mocked(rescanLibrary).mockReset().mockResolvedValue([lanternClip, harborClip]);
    vi.mocked(onClipSaved)
      .mockReset()
      .mockImplementation(async (h) => {
        savedHandlers.push(h);
        return () => {};
      });
    vi.mocked(onClipSaveFailed)
      .mockReset()
      .mockImplementation(async (h) => {
        saveFailedHandler = h;
        return () => {};
      });
    savedHandlers = [];
    windowShownHandler = null;
    restartedHandler = null;
    vi.mocked(onRecordingRestarted)
      .mockReset()
      .mockImplementation(async (h) => {
        restartedHandler = h;
        return () => {};
      });
    vi.mocked(onLibraryChanged).mockReset().mockResolvedValue(() => {});
    vi.mocked(onGameOrderChanged).mockReset().mockResolvedValue(() => {});
    vi.mocked(onMainWindowShown)
      .mockReset()
      .mockImplementation(async (h) => {
        windowShownHandler = h;
        return () => {};
      });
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
    const user = userEvent.setup();
    render(<App />);
    await user.click(await screen.findByRole("button", { name: "Continue" }));
    expect(await screen.findByRole("button", { name: "Finish" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Library" })).not.toBeInTheDocument();
  });

  it("offers to stop recording the current program and ignores it after a confirmation", async () => {
    vi.mocked(getStatus).mockResolvedValue(buffering());
    vi.mocked(ignoreCurrentGame)
      .mockReset()
      .mockResolvedValue({ ...settings(true), ignoredExes: ["lantern.exe"] });
    const user = userEvent.setup();
    render(<App />);
    await user.click(await screen.findByRole("button", { name: "Don't record this" }));
    expect(ignoreCurrentGame).not.toHaveBeenCalled();
    const confirm = screen.getByRole("group", { name: "Stop recording this program?" });
    expect(confirm).toHaveTextContent("Stop recording Lantern Deep");
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(ignoreCurrentGame).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Don't record this" }));
    await user.click(screen.getByRole("button", { name: "Don't record" }));
    await vi.waitFor(() => expect(ignoreCurrentGame).toHaveBeenCalledTimes(1));
    await vi.waitFor(() =>
      expect(screen.queryByRole("group", { name: "Stop recording this program?" })).toBeNull(),
    );
    // The new settings reach the Settings view.
    await user.click(screen.getByRole("button", { name: "Settings" }));
    await user.click(screen.getByRole("tab", { name: "Games" }));
    expect(await screen.findByRole("button", { name: "Stop ignoring lantern.exe" })).toBeInTheDocument();
  });

  it("shows no 'Don't record this' while idle and shows a failure to ignore", async () => {
    vi.mocked(ignoreCurrentGame).mockReset().mockRejectedValue({ kind: "invalidInput", message: "No game is being recorded" });
    const user = userEvent.setup();
    render(<App />);
    await screen.findByText("Idle");
    expect(screen.queryByRole("button", { name: "Don't record this" })).toBeNull();
    act(() => statusHandler(buffering()));
    await user.click(await screen.findByRole("button", { name: "Don't record this" }));
    await user.click(screen.getByRole("button", { name: "Don't record" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("No game is being recorded");
  });

  it("shows a failed save until it is dismissed or a clip is saved", async () => {
    const user = userEvent.setup();
    render(<App />);
    await screen.findByRole("heading", { name: "Library" });
    await vi.waitFor(() => expect(onClipSaveFailed).toHaveBeenCalled());

    act(() => saveFailedHandler({ message: "Recording is off: No working video encoder" }));
    const banner = await screen.findByRole("alert");
    expect(banner).toHaveTextContent("Recording is off: No working video encoder");
    await user.click(within(banner).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByText(/No working video encoder/)).not.toBeInTheDocument();

    act(() => saveFailedHandler({ message: "Finish setup first" }));
    expect(await screen.findByText("Finish setup first")).toBeInTheDocument();
    act(() => savedHandlers.forEach((h) => h(lanternClip)));
    await vi.waitFor(() => expect(screen.queryByText("Finish setup first")).not.toBeInTheDocument());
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

    const next = { ...theme, accent: "#00aaff" };
    act(() => themeHandler(next));
    expect(applyTheme).toHaveBeenCalledWith(next);
  });

  it("applies the current theme of the game on start", async () => {
    vi.mocked(getStatus).mockResolvedValue(buffering());
    render(<App />);
    await vi.waitFor(() => expect(applyTheme).toHaveBeenCalledWith(theme));
    expect(getTheme).toHaveBeenCalledWith(lantern.id);
  });

  it("marks the page hidden while the app reports the window hidden or minimised", async () => {
    render(<App />);
    await vi.waitFor(() => expect(windowShownHandler).not.toBeNull());
    expect(document.documentElement.hasAttribute("data-hidden")).toBe(false);
    act(() => windowShownHandler?.(false));
    expect(document.documentElement.hasAttribute("data-hidden")).toBe(true);
    act(() => windowShownHandler?.(true));
    expect(document.documentElement.hasAttribute("data-hidden")).toBe(false);
  });

  it("starts paused when the window starts hidden in the tray", async () => {
    appWindow.isVisible.mockResolvedValue(false);
    render(<App />);
    await vi.waitFor(() => expect(document.documentElement.hasAttribute("data-hidden")).toBe(true));
    act(() => windowShownHandler?.(true));
    expect(document.documentElement.hasAttribute("data-hidden")).toBe(false);
  });

  it("starts paused when the window starts minimised", async () => {
    appWindow.isMinimized.mockResolvedValue(true);
    render(<App />);
    await vi.waitFor(() => expect(document.documentElement.hasAttribute("data-hidden")).toBe(true));
  });

  it("lets an event that arrives during the start-up check win over the check", async () => {
    let answer: (v: boolean) => void = () => {};
    appWindow.isVisible.mockReturnValue(new Promise<boolean>((r) => (answer = r)));
    render(<App />);
    await vi.waitFor(() => expect(windowShownHandler).not.toBeNull());
    act(() => windowShownHandler?.(true));
    await act(async () => answer(false));
    expect(document.documentElement.hasAttribute("data-hidden")).toBe(false);
  });

  it("is never left paused once the window gets focus, even if an event was missed", async () => {
    render(<App />);
    await vi.waitFor(() => expect(windowShownHandler).not.toBeNull());
    act(() => windowShownHandler?.(false));
    expect(document.documentElement.hasAttribute("data-hidden")).toBe(true);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(document.documentElement.hasAttribute("data-hidden")).toBe(false);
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

  // vitest's mocks handle the promises they return themselves, so the unhandled-rejection
  // part is proven by lib/listeners.test.ts; this checks the view keeps working.
  it("keeps working when an event subscription fails, without an unhandled rejection", async () => {
    const unhandled = vi.fn();
    process.on("unhandledRejection", unhandled);
    try {
      vi.mocked(onStatusChanged).mockRejectedValue(new Error("event bridge unavailable"));
      vi.mocked(onThemeChanged).mockRejectedValue(new Error("event bridge unavailable"));
      vi.mocked(getStatus).mockResolvedValue(buffering());
      render(<App />);
      expect(await screen.findByText("Buffering")).toBeInTheDocument();
      expect(screen.getByRole("heading", { name: "Lantern Deep" })).toBeInTheDocument();
      // Node reports unhandled rejections a little after the microtask queue drains.
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(unhandled).not.toHaveBeenCalled();
    } finally {
      process.off("unhandledRejection", unhandled);
    }
  });

  it("does not show a failed theme as a status error", async () => {
    vi.mocked(getStatus).mockResolvedValue(buffering());
    vi.mocked(getTheme).mockRejectedValue({ kind: "network", message: "artwork server down" });
    render(<App />);
    expect(await screen.findByText("Buffering")).toBeInTheDocument();
    await vi.waitFor(() => expect(getTheme).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByText(/artwork server down/)).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("Buffering");
  });

  it("shows a status error when the status cannot be read, until a status arrives", async () => {
    vi.mocked(getStatus).mockRejectedValue({ kind: "io", message: "the app is still starting" });
    render(<App />);
    expect(await screen.findByText("the app is still starting")).toBeInTheDocument();
    await vi.waitFor(() => expect(onStatusChanged).toHaveBeenCalled());
    act(() => statusHandler({ state: "idle" }));
    expect(screen.getByText("Idle")).toBeInTheDocument();
    expect(screen.queryByText("the app is still starting")).not.toBeInTheDocument();
  });

  it("navigates between Library, Settings and About", async () => {
    const user = userEvent.setup();
    render(<App />);
    await screen.findByRole("heading", { name: "Library" });

    expect(screen.getByRole("button", { name: "Library" })).toHaveAttribute("aria-current", "page");
    await user.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.getByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Settings" })).toHaveAttribute("aria-current", "page");
    expect(screen.getByRole("button", { name: "Library" })).not.toHaveAttribute("aria-current");
    await user.click(screen.getByRole("button", { name: "About" }));
    expect(screen.getByRole("heading", { name: "About" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Library" }));
    expect(screen.getByRole("heading", { name: "Library" })).toBeInTheDocument();
  });

  describe("game rail", () => {
    it("lists the games in the rail on the Library only", async () => {
      const user = userEvent.setup();
      render(<App />);
      const rail = await screen.findByRole("navigation", { name: "Main" });
      expect(await within(rail).findByRole("button", { name: "Lantern Deep 1" })).toBeInTheDocument();
      expect(within(rail).getByRole("button", { name: "All 2" })).toBeInTheDocument();

      await user.click(screen.getByRole("button", { name: "Settings" }));
      expect(within(rail).queryByRole("button", { name: /^All / })).not.toBeInTheDocument();
    });

    it("filters the Library and applies the game's theme, then restores the live theme", async () => {
      vi.mocked(getTheme).mockImplementation(async (id) =>
        id === "steam:4100020" ? harborTheme : liveTheme,
      );
      const user = userEvent.setup();
      render(<App />);
      await screen.findByRole("article", { name: "Warthog" });
      await vi.waitFor(() => expect(applyTheme).toHaveBeenCalledWith(liveTheme));
      vi.mocked(applyTheme).mockClear();

      await user.click(screen.getByRole("button", { name: "Glass Harbor 1" }));
      expect(getTheme).toHaveBeenCalledWith("steam:4100020");
      await vi.waitFor(() => expect(applyTheme).toHaveBeenCalledWith(harborTheme));
      expect(screen.queryByRole("article", { name: "Boss run" })).not.toBeInTheDocument();
      expect(screen.getByRole("article", { name: "Warthog" })).toBeInTheDocument();

      await user.click(screen.getByRole("button", { name: /^All / }));
      await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(liveTheme));
      expect(screen.getByRole("article", { name: "Boss run" })).toBeInTheDocument();
    });

    it("returns to All after deleting the selected game's only clip", async () => {
      vi.mocked(getTheme).mockImplementation(async (id) =>
        id === "steam:4100020" ? harborTheme : liveTheme,
      );
      const { deleteClip } = await import("./api");
      vi.mocked(deleteClip).mockResolvedValue(undefined);
      const user = userEvent.setup();
      render(<App />);
      await user.click(await screen.findByRole("button", { name: "Glass Harbor 1" }));
      await vi.waitFor(() => expect(applyTheme).toHaveBeenCalledWith(harborTheme));

      vi.mocked(listGames).mockResolvedValue([{ gameId: lantern.id, gameName: "Lantern Deep", clips: 1 }]);
      const card = screen.getByRole("article", { name: "Warthog" });
      await user.click(within(card).getByRole("button", { name: "Delete" }));
      await user.click(within(card).getByRole("button", { name: "Delete" }));

      expect(deleteClip).toHaveBeenCalledWith(2);
      await vi.waitFor(() =>
        expect(screen.getByRole("button", { name: "All 1" })).toHaveAttribute("aria-pressed", "true"),
      );
      expect(screen.queryByRole("button", { name: /^Glass Harbor/ })).not.toBeInTheDocument();
      await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(liveTheme));
      expect(screen.getByRole("article", { name: "Boss run" })).toBeInTheDocument();
    });

    it("keeps the selected game's theme when the default live theme changes", async () => {
      vi.mocked(getTheme).mockImplementation(async (id) =>
        id === "steam:4100020" ? harborTheme : liveTheme,
      );
      const user = userEvent.setup();
      render(<App />);
      await user.click(await screen.findByRole("button", { name: "Glass Harbor 1" }));
      await vi.waitFor(() => expect(applyTheme).toHaveBeenCalledWith(harborTheme));
      vi.mocked(applyTheme).mockClear();

      act(() => themeHandler({ ...liveTheme, accent: "#123456" }));
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(applyTheme).not.toHaveBeenCalled();
    });

    describe("while a game runs", () => {
      const themes = async (id: string | null) =>
        id === lantern.id ? theme : id === "steam:4100020" ? harborTheme : liveTheme;

      it("keeps the running game's theme when another game is picked in the rail", async () => {
        vi.mocked(getStatus).mockResolvedValue(buffering());
        vi.mocked(getTheme).mockImplementation(themes);
        const user = userEvent.setup();
        render(<App />);
        await vi.waitFor(() => expect(applyTheme).toHaveBeenCalledWith(theme));

        await user.click(await screen.findByRole("button", { name: "Glass Harbor 1" }));
        // The rail still filters the Library ...
        await vi.waitFor(() => expect(screen.queryByRole("article", { name: "Boss run" })).not.toBeInTheDocument());
        expect(screen.getByRole("article", { name: "Warthog" })).toBeInTheDocument();
        // ... and opening one of its clips does not change the theme either.
        await user.click(screen.getByRole("button", { name: "Play Warthog" }));
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(applyTheme).not.toHaveBeenCalledWith(harborTheme);
        expect(applyTheme).toHaveBeenLastCalledWith(theme);
      });

      it("locks the theme also when the game is detected but not recorded", async () => {
        vi.mocked(getTheme).mockImplementation(themes);
        const user = userEvent.setup();
        render(<App />);
        await screen.findByRole("article", { name: "Warthog" });
        act(() => themeHandler(theme)); // a game's live theme: that game is running
        await user.click(screen.getByRole("button", { name: "Glass Harbor 1" }));
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(applyTheme).not.toHaveBeenCalledWith(harborTheme);
        expect(applyTheme).toHaveBeenLastCalledWith(theme);
      });

      it("follows the rail again when the game closes", async () => {
        vi.mocked(getStatus).mockResolvedValue(buffering());
        vi.mocked(getTheme).mockImplementation(themes);
        const user = userEvent.setup();
        render(<App />);
        await user.click(await screen.findByRole("button", { name: "Glass Harbor 1" }));
        await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(theme));

        act(() => statusHandler({ state: "idle" }));
        act(() => themeHandler(liveTheme)); // the engine's default theme after a stop
        await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(harborTheme));
      });

      it("takes over at once when a game starts", async () => {
        vi.mocked(getTheme).mockImplementation(themes);
        const user = userEvent.setup();
        render(<App />);
        await user.click(await screen.findByRole("button", { name: "Glass Harbor 1" }));
        await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(harborTheme));

        act(() => statusHandler(buffering()));
        // The game's theme (from its cache) before the engine's theme event arrives.
        await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(theme));
        expect(getTheme).toHaveBeenCalledWith(lantern.id);
      });

      it("shows the default theme while a starting game's theme is still being fetched", async () => {
        vi.mocked(getTheme).mockImplementation((id) => (id === lantern.id ? new Promise<Theme>(() => {}) : themes(id)));
        const user = userEvent.setup();
        render(<App />);
        await user.click(await screen.findByRole("button", { name: "Glass Harbor 1" }));
        await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(harborTheme));

        act(() => themeHandler(liveTheme));
        act(() => statusHandler(buffering()));
        await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(liveTheme));
      });

      it("does not keep the previous game's theme when one game hands over to another", async () => {
        vi.mocked(getTheme).mockImplementation((id) =>
          id === "steam:4100020" ? new Promise<Theme>(() => {}) : themes(id),
        );
        vi.mocked(getStatus).mockResolvedValue(buffering());
        render(<App />);
        act(() => themeHandler(theme)); // the first game's live theme
        await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(theme));

        // Straight to another game, whose theme takes a while: the default stands in.
        act(() => statusHandler(buffering({ game: { ...lantern, id: "steam:4100020", name: "Glass Harbor" } })));
        await vi.waitFor(() => expect(applyTheme).toHaveBeenLastCalledWith(liveTheme), { timeout: 2000 });
      });
    });
  });

  describe("header status", () => {
    it("shows Idle", async () => {
      render(<App />);
      expect(await screen.findByText("Idle")).toBeInTheDocument();
    });

    it("shows Buffering, Paused and the failure message as status events arrive", async () => {
      render(<App />);
      await screen.findByText("Idle");

      expect(screen.getByRole("heading", { name: "No game running" })).toBeInTheDocument();
      act(() => statusHandler(buffering()));
      expect(screen.getByText("Buffering")).toBeInTheDocument();
      expect(screen.getByRole("status")).toHaveTextContent("NVENC");
      expect(screen.getByRole("heading", { name: "Lantern Deep" })).toBeInTheDocument();

      act(() => statusHandler({ state: "paused", game: lantern }));
      expect(screen.getByText("Paused")).toBeInTheDocument();
      expect(screen.getByRole("heading", { name: "Lantern Deep" })).toBeInTheDocument();

      act(() => statusHandler({ state: "failed", message: "ffmpeg exited with code 1" }));
      expect(screen.getByText("ffmpeg exited with code 1")).toBeInTheDocument();
    });

    it("shows no chips when everything is recorded", async () => {
      vi.mocked(getStatus).mockResolvedValue(buffering());
      render(<App />);
      await screen.findByText("Buffering");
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

  describe("hero save button", () => {
    it("is disabled with a reason while nothing is recorded", async () => {
      render(<App />);
      await screen.findByText("Idle");
      const save = screen.getByRole("button", { name: "Save clip" });
      expect(save).toBeDisabled();
      expect(save).toHaveAccessibleDescription("Nothing is being recorded");
      expect(save.closest("[data-tip]")).toHaveAttribute("data-tip", "Nothing is being recorded");
    });

    it("saves a clip through the same save as the tray while buffering", async () => {
      vi.mocked(getStatus).mockResolvedValue(buffering());
      vi.mocked(saveClipNow).mockReset().mockResolvedValue(lanternClip);
      const user = userEvent.setup();
      render(<App />);
      await screen.findByText("Buffering");
      const save = screen.getByRole("button", { name: "Save clip" });
      expect(save).toBeEnabled();
      expect(save).toHaveTextContent("Alt");
      await user.click(save);
      expect(saveClipNow).toHaveBeenCalledTimes(1);
    });

    it("leaves a failed save to the clip-save-failed toast", async () => {
      vi.mocked(getStatus).mockResolvedValue(buffering());
      vi.mocked(saveClipNow).mockReset().mockRejectedValue({ kind: "notRecording", message: "No game is being recorded" });
      const user = userEvent.setup();
      render(<App />);
      await user.click(await screen.findByRole("button", { name: "Save clip" }));
      await vi.waitFor(() => expect(screen.getByRole("button", { name: "Save clip" })).toBeEnabled());
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });
  });

  describe("toasts", () => {
    it("shows a toast when a clip is saved, which goes away by itself", async () => {
      render(<App />);
      await screen.findByRole("heading", { name: "Library" });
      await vi.waitFor(() => expect(savedHandlers.length).toBeGreaterThan(0));
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        act(() => savedHandlers.forEach((h) => h(lanternClip)));
        const toast = screen.getByText("Clip saved").closest(".ow-toast") as HTMLElement;
        expect(toast).toHaveAttribute("role", "status");
        expect(toast).toHaveTextContent("Boss run · Lantern Deep");
        act(() => {
          vi.advanceTimersByTime(SAVED_TOAST_MS);
        });
        expect(screen.queryByText("Clip saved")).not.toBeInTheDocument();
      } finally {
        vi.useRealTimers();
      }
    });

    it("says when the recording restarted with new settings, and the toast goes away", async () => {
      render(<App />);
      await screen.findByRole("heading", { name: "Library" });
      await vi.waitFor(() => expect(restartedHandler).not.toBeNull());
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        act(() => restartedHandler?.());
        const toast = screen.getByText("Recording restarted with the new settings").closest(".ow-toast") as HTMLElement;
        expect(toast).toHaveAttribute("role", "status");
        expect(toast).toHaveTextContent("The buffer starts again from now.");
        act(() => {
          vi.advanceTimersByTime(RESTARTED_TOAST_MS);
        });
        expect(screen.queryByText("Recording restarted with the new settings")).not.toBeInTheDocument();
      } finally {
        vi.useRealTimers();
      }
    });

    it("shows screenshot toasts: saved with Show in folder, nothing recorded, failed", async () => {
      let saved: ((s: { path: string; gameName: string }) => void) | null = null;
      let failed: ((f: { message: string }) => void) | null = null;
      let nothing: (() => void) | null = null;
      vi.mocked(onScreenshotSaved).mockImplementation(async (h) => ((saved = h), () => {}));
      vi.mocked(onScreenshotFailed).mockImplementation(async (h) => ((failed = h), () => {}));
      vi.mocked(onScreenshotNothing).mockImplementation(async (h) => ((nothing = h), () => {}));
      render(<App />);
      await screen.findByRole("heading", { name: "Library" });
      await vi.waitFor(() => expect(saved && failed && nothing).toBeTruthy());
      const path = "D:\\Clips\\Lantern Deep\\Screenshots\\Lantern Deep 2026-12-14 20-01-02.png";
      act(() => saved?.({ path, gameName: "Lantern Deep" }));
      const savedToast = screen.getByText("Screenshot saved").closest(".ow-toast") as HTMLElement;
      await userEvent.click(within(savedToast).getByRole("button", { name: "Show in folder" }));
      expect(revealScreenshot).toHaveBeenCalledWith(path);
      act(() => nothing?.());
      // (The hero says the same while idle; the toast is the one in the toast stack.)
      expect(within(document.querySelector(".ow-toasts") as HTMLElement).getByText("Nothing is being recorded")).toBeInTheDocument();
      expect(screen.queryByText("Screenshot saved")).not.toBeInTheDocument();
      act(() => failed?.({ message: "Screenshot not saved: no clips folder is set" }));
      const toast = await screen.findByRole("alert");
      expect(toast).toHaveTextContent("Screenshot not saved");
      expect(toast).toHaveTextContent("no clips folder is set");
    });

    it("opens a saved screenshot in the Library's viewer from its toast, from another view", async () => {
      let saved: ((s: { path: string; gameName: string }) => void) | null = null;
      vi.mocked(onScreenshotSaved).mockImplementation(async (h) => ((saved = h), () => {}));
      const path = "D:\\Clips\\Lantern Deep\\Screenshots\\Lantern Deep 2026-12-14 20-01-02.png";
      vi.mocked(listScreenshots).mockResolvedValue([
        { id: 7, path, gameId: "test:lantern", gameName: "Lantern Deep", name: "Lantern Deep 2026-12-14 20-01-02", createdAt: 1797000000, sizeBytes: 10, width: 64, height: 36, thumbnailPath: null, favourite: false },
      ]);
      const user = userEvent.setup();
      render(<App />);
      await screen.findByRole("heading", { name: "Library" });
      await vi.waitFor(() => expect(saved).toBeTruthy());
      await user.click(screen.getByRole("button", { name: "Settings" }));
      act(() => saved?.({ path, gameName: "Lantern Deep" }));
      const savedToast = screen.getByText("Screenshot saved").closest(".ow-toast") as HTMLElement;
      expect(within(savedToast).getByRole("button", { name: "Show in folder" })).toBeInTheDocument();
      await user.click(within(savedToast).getByRole("button", { name: "Open" }));
      expect(screen.getByRole("button", { name: "Library" })).toHaveAttribute("aria-current", "page");
      expect(await screen.findByRole("dialog", { name: "Lantern Deep 2026-12-14 20-01-02" })).toBeInTheDocument();
      expect(screen.queryByText("Screenshot saved")).not.toBeInTheDocument();
    });

    describe("an Open that cannot be answered at once", () => {
      const path = "D:\\Clips\\Lantern Deep\\Screenshots\\Lantern Deep 2026-12-14 20-01-02.png";
      const lantern = { id: 7, path, gameId: "test:lantern", gameName: "Lantern Deep", name: "Lantern Deep 2026-12-14 20-01-02", createdAt: 1797000000, sizeBytes: 10, width: 64, height: 36, thumbnailPath: null, favourite: false };

      async function openWithReloadPending() {
        let saved: ((s: { path: string; gameName: string }) => void) | null = null;
        vi.mocked(onScreenshotSaved).mockImplementation(async (h) => ((saved = h), () => {}));
        let releaseReload: (list: (typeof lantern)[]) => void = () => {};
        vi.mocked(listScreenshots)
          .mockResolvedValueOnce([])
          .mockImplementationOnce(() => new Promise((r) => (releaseReload = r)))
          .mockResolvedValue([lantern]);
        const user = vi.isFakeTimers() ? userEvent.setup({ advanceTimers: (ms) => vi.advanceTimersByTime(ms) }) : userEvent.setup();
        render(<App />);
        await screen.findByRole("heading", { name: "Library" });
        await vi.waitFor(() => expect(saved).toBeTruthy());
        await vi.waitFor(() => expect(listScreenshots).toHaveBeenCalledTimes(1));
        act(() => saved?.({ path, gameName: "Lantern Deep" }));
        const savedToast = screen.getByText("Screenshot saved").closest(".ow-toast") as HTMLElement;
        await user.click(within(savedToast).getByRole("button", { name: "Open" }));
        await vi.waitFor(() => expect(listScreenshots).toHaveBeenCalledTimes(2));
        return { user, release: (list: (typeof lantern)[]) => releaseReload(list) };
      }

      it("is dropped on leaving the Library: coming back later does not open the screenshot", async () => {
        const { user, release } = await openWithReloadPending();
        await user.click(screen.getByRole("button", { name: "Settings" }));
        await act(async () => release([lantern]));
        await user.click(screen.getByRole("button", { name: "Library" }));
        await vi.waitFor(() => expect(listScreenshots).toHaveBeenCalledTimes(3));
        await act(async () => {});
        expect(screen.queryByRole("dialog")).toBeNull();
      });

      it("is dropped after a short time: a late answer does not open the screenshot", async () => {
        vi.useFakeTimers({ shouldAdvanceTime: true });
        try {
          const { release } = await openWithReloadPending();
          act(() => {
            vi.advanceTimersByTime(OPEN_SCREENSHOT_MS);
          });
          await act(async () => release([lantern]));
          await act(async () => {});
          expect(screen.queryByRole("dialog")).toBeNull();
        } finally {
          vi.useRealTimers();
        }
      });
    });

    it("shows a failed save as a toast that stays", async () => {
      render(<App />);
      await screen.findByRole("heading", { name: "Library" });
      await vi.waitFor(() => expect(onClipSaveFailed).toHaveBeenCalled());
      act(() => saveFailedHandler({ message: "No game is being recorded" }));
      const toast = await screen.findByRole("alert");
      expect(toast).toHaveTextContent("Clip not saved");
      expect(toast).toHaveTextContent("No game is being recorded");
      expect(toast).toHaveClass("ow-toast");
    });
  });

  it("shows the shell after setup finishes", async () => {
    vi.mocked(getSettings).mockResolvedValue(settings(false));
    const { completeSetup, pickFolder } = await import("./api");
    vi.mocked(pickFolder).mockResolvedValue("D:\\Clips");
    vi.mocked(completeSetup).mockResolvedValue(settings(true));
    const user = userEvent.setup();
    render(<App />);
    await user.click(await screen.findByRole("button", { name: "Continue" }));
    await screen.findByRole("option", { name: "No microphone" });
    await user.click(screen.getByRole("button", { name: "Browse" }));
    await screen.findByText("D:\\Clips");
    await user.click(screen.getByRole("button", { name: "Finish" }));
    expect(await screen.findByRole("heading", { name: "Library" })).toBeInTheDocument();
  });

  it("shows the update button at the bottom of the sidebar", async () => {
    render(<App />);
    const nav = await screen.findByRole("navigation", { name: "Main" });
    const button = within(nav).getByRole("button", { name: "Check for updates" });
    const buttons = within(nav).getAllByRole("button");
    expect(buttons[buttons.length - 1]).toBe(button);
  });

  it("shows What's new once after an update and records it as seen", async () => {
    vi.mocked(whatsNewAtStartup).mockResolvedValue({ version: "1.0.1", notes: "## Fixed\n- A crash" });
    const user = userEvent.setup();
    render(<App />);
    const dialog = await screen.findByRole("dialog", { name: "What's new in 1.0.1" });
    expect(within(dialog).getByRole("heading", { name: "Fixed" })).toBeInTheDocument();
    expect(within(dialog).getByText("A crash")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Got it" })).toHaveFocus();
    await user.click(within(dialog).getByRole("button", { name: "Got it" }));
    expect(screen.queryByRole("dialog", { name: "What's new in 1.0.1" })).not.toBeInTheDocument();
    expect(whatsNewSeen).toHaveBeenCalledWith("1.0.1");
    expect(whatsNewSeen).toHaveBeenCalledTimes(1);
  });

  it("does not ask for What's new before setup is complete", async () => {
    vi.mocked(getSettings).mockResolvedValue(settings(false));
    render(<App />);
    await screen.findByRole("button", { name: "Continue" });
    expect(whatsNewAtStartup).not.toHaveBeenCalled();
  });

  describe("without FFmpeg", () => {
    const missing = ffmpegStatus(null);

    it("shows a quiet banner that starts the download and opens its progress", async () => {
      vi.mocked(getFfmpegState).mockResolvedValue(missing);
      const user = userEvent.setup();
      render(<App />);
      const banner = await screen.findByRole("region", { name: "FFmpeg" });
      expect(banner).toHaveTextContent("Recording, thumbnails and editing are off until it is.");
      await user.click(within(banner).getByRole("button", { name: "Download FFmpeg" }));
      expect(downloadFfmpeg).toHaveBeenCalledTimes(1);
      const dialog = screen.getByRole("dialog", { name: "FFmpeg" });
      act(() =>
        ffmpegHandler!(
          ffmpegStatus(null, { state: "downloading", downloaded: 1, total: 4, bytesPerSec: null, etaSecs: null, fallback: false }),
        ),
      );
      expect(within(banner).getByText("Downloading FFmpeg — 25%")).toBeInTheDocument();
      expect(within(dialog).getByRole("progressbar", { name: "FFmpeg download" })).toBeInTheDocument();
      // A backdrop press does not close it; the button does, and the download goes on.
      await user.click(within(dialog).getByRole("button", { name: "Continue in the background" }));
      expect(screen.queryByRole("dialog", { name: "FFmpeg" })).toBeNull();
      // FFmpeg arrives: the banner goes, without a restart.
      act(() => ffmpegHandler!(ffmpegStatus(MANAGED)));
      expect(screen.queryByRole("region", { name: "FFmpeg" })).toBeNull();
    });

    it("shows no banner while FFmpeg is there or still being looked for", async () => {
      vi.mocked(getFfmpegState).mockResolvedValue(ffmpegStatus(null, { state: "checking" }));
      render(<App />);
      await screen.findByRole("heading", { name: "Library" });
      expect(screen.queryByRole("region", { name: "FFmpeg" })).toBeNull();
      expect(takeFfmpegOffer).not.toHaveBeenCalled();
    });

    it("an existing install shows the FFmpeg dialog once, as the backend says", async () => {
      vi.mocked(getFfmpegState).mockResolvedValue(missing);
      vi.mocked(takeFfmpegOffer).mockResolvedValue(true);
      render(<App />);
      const dialog = await screen.findByRole("dialog", { name: "FFmpeg" });
      expect(dialog).toHaveTextContent(/separate open-source program/);
      expect(takeFfmpegOffer).toHaveBeenCalledTimes(1);
    });

    it("no dialog when the offer was already made", async () => {
      vi.mocked(getFfmpegState).mockResolvedValue(missing);
      render(<App />);
      await screen.findByRole("region", { name: "FFmpeg" });
      await vi.waitFor(() => expect(takeFfmpegOffer).toHaveBeenCalledTimes(1));
      expect(screen.queryByRole("dialog", { name: "FFmpeg" })).toBeNull();
    });

    it("the header says FFmpeg is needed, with a button that opens the download", async () => {
      vi.mocked(getFfmpegState).mockResolvedValue(missing);
      vi.mocked(getStatus).mockResolvedValue({ state: "failed", message: "FFmpeg is needed to record" });
      const user = userEvent.setup();
      render(<App />);
      expect(await screen.findByText("FFmpeg is needed to record")).toBeInTheDocument();
      await user.click(screen.getByRole("button", { name: "Get FFmpeg" }));
      expect(screen.getByRole("dialog", { name: "FFmpeg" })).toBeInTheDocument();
    });

    it("a clip without a thumbnail says the thumbnail needs FFmpeg", async () => {
      vi.mocked(getFfmpegState).mockResolvedValue(missing);
      render(<App />);
      expect(await screen.findAllByText("Thumbnail needs FFmpeg")).toHaveLength(2);
    });
  });
});
