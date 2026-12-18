import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Game, Monitor, RecorderStatus, Settings } from "../types";

vi.mock("../api", () => ({
  ignoreCurrentGame: vi.fn(),
  saveClipNow: vi.fn(),
  updateSettings: vi.fn(),
  listMonitors: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

import { listMonitors, updateSettings } from "../api";
import Hero from "./Hero";

const ember: Game = {
  id: "steam:100",
  name: "Ember Run",
  installDir: "D:\\Games\\Ember Run",
  source: "steam",
  steamAppId: 100,
};

const desktopGame: Game = { id: "desktop", name: "Desktop", installDir: "", source: "manual", steamAppId: null };

const base: Settings = {
  setupComplete: true,
  clipsDir: "D:\\Clips",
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
};

const desktopOn: Settings = { ...base, desktopCapture: true };

const monitors: Monitor[] = [
  { id: "\\\\.\\DISPLAY1", name: "Display 1", width: 2560, height: 1440, primary: true },
  { id: "\\\\.\\DISPLAY2", name: "Display 2", width: 1920, height: 1080, primary: false },
];

const buffering = (game: Game, over: Partial<Extract<RecorderStatus, { state: "buffering" }>> = {}): RecorderStatus => ({
  state: "buffering",
  game,
  encoder: "nvenc",
  audio: true,
  micLive: false,
  missingAudio: [],
  ...over,
});

function renderHero(settings: Settings, status: RecorderStatus | null = { state: "idle" }) {
  const onSettingsChange = vi.fn();
  const view = render(
    <Hero status={status} statusError={null} settings={settings} theme={null} onSettingsChange={onSettingsChange} />,
  );
  return { onSettingsChange, ...view };
}

describe("Hero desktop capture", () => {
  beforeEach(() => {
    vi.mocked(listMonitors).mockReset().mockResolvedValue(monitors);
    vi.mocked(updateSettings)
      .mockReset()
      .mockImplementation(async (s) => s);
  });

  it("offers a Whole desktop switch, off by default, that saves at once", async () => {
    const { onSettingsChange } = renderHero(base);
    const toggle = screen.getByRole("switch", { name: "Whole desktop" });
    expect(toggle).not.toBeChecked();
    expect(screen.queryByRole("combobox", { name: "Screen to record" })).not.toBeInTheDocument();
    expect(listMonitors).not.toHaveBeenCalled();

    await userEvent.click(toggle);
    expect(updateSettings).toHaveBeenCalledWith({ ...base, desktopCapture: true });
    await waitFor(() => expect(onSettingsChange).toHaveBeenCalledWith({ ...base, desktopCapture: true }));
  });

  it("is operated from the keyboard", async () => {
    renderHero(desktopOn);
    const toggle = screen.getByRole("switch", { name: "Whole desktop" });
    expect(toggle).toBeChecked();
    toggle.focus();
    await userEvent.keyboard(" ");
    expect(updateSettings).toHaveBeenCalledWith({ ...desktopOn, desktopCapture: false });
  });

  it("shows the screen picker with two screens, labelled with size and the primary", async () => {
    const { onSettingsChange } = renderHero(desktopOn);
    const picker = await screen.findByRole("combobox", { name: "Screen to record" });
    const options = within(picker).getAllByRole("option").map((o) => o.textContent);
    expect(options).toEqual(["Display 1 — 2560 × 1440 (primary)", "Display 2 — 1920 × 1080"]);
    expect(picker).toHaveValue("\\\\.\\DISPLAY1");

    await userEvent.selectOptions(picker, "Display 2 — 1920 × 1080");
    expect(updateSettings).toHaveBeenCalledWith({ ...desktopOn, desktopMonitor: "\\\\.\\DISPLAY2" });
    await waitFor(() => expect(onSettingsChange).toHaveBeenCalled());
  });

  it("shows no picker with a single screen", async () => {
    vi.mocked(listMonitors).mockResolvedValue([monitors[0]]);
    renderHero(desktopOn);
    await waitFor(() => expect(listMonitors).toHaveBeenCalled());
    expect(screen.queryByRole("combobox", { name: "Screen to record" })).not.toBeInTheDocument();
  });

  it("keeps an unplugged choice and says it is not connected", async () => {
    renderHero({ ...desktopOn, desktopMonitor: "\\\\.\\DISPLAY9" });
    const picker = await screen.findByRole("combobox", { name: "Screen to record" });
    expect(within(picker).getByRole("option", { name: "Chosen screen (not connected)" })).toBeDisabled();
    expect(picker).toHaveValue("__missing__");
  });

  it("shows why a change was not saved", async () => {
    vi.mocked(updateSettings).mockRejectedValue({ kind: "io", message: "disk full" });
    const { onSettingsChange } = renderHero(base);
    await userEvent.click(screen.getByRole("switch", { name: "Whole desktop" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
    expect(onSettingsChange).not.toHaveBeenCalled();
  });

  it("titles a recording without a game Desktop and says Desktop in the status", () => {
    renderHero(desktopOn, buffering(desktopGame, { desktop: { monitorMissing: false } }));
    expect(screen.getByRole("heading", { name: "Desktop" })).toBeInTheDocument();
    expect(screen.getByText("Now recording")).toBeInTheDocument();
    expect(within(screen.getByRole("status")).getByText("Desktop")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Don't record this/ })).not.toBeInTheDocument();
  });

  it("titles it with the detected game and does not offer Don't record this", () => {
    renderHero(desktopOn, buffering(ember, { desktop: { monitorMissing: false } }));
    expect(screen.getByRole("heading", { name: "Ember Run" })).toBeInTheDocument();
    expect(within(screen.getByRole("status")).getByText("Desktop")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Don't record this/ })).not.toBeInTheDocument();
  });

  it("offers Don't record this for a game's window as before", () => {
    renderHero(base, buffering(ember));
    expect(screen.getByRole("button", { name: /Don't record this/ })).toBeInTheDocument();
    expect(within(screen.getByRole("status")).queryByText("Desktop")).not.toBeInTheDocument();
  });

  it("says when the chosen screen is missing and the primary is recorded", () => {
    renderHero(desktopOn, buffering(desktopGame, { desktop: { monitorMissing: true } }));
    expect(screen.getByText("Chosen screen not connected: recording the primary")).toBeInTheDocument();
  });

  it("names missing sound for the desktop, and app tracks it does not record separately", () => {
    renderHero(
      { ...desktopOn, audio: { ...desktopOn.audio, allowedApps: ["voice.exe"] } },
      buffering(desktopGame, { audio: false, desktop: { monitorMissing: false } }),
    );
    expect(screen.getByText("No sound")).toBeInTheDocument();
    expect(screen.queryByText("No game audio")).not.toBeInTheDocument();
    expect(screen.getByText("No separate app tracks")).toBeInTheDocument();
  });
});

describe("Hero capture interrupted chip", () => {
  beforeEach(() => {
    vi.mocked(listMonitors).mockReset().mockResolvedValue(monitors);
  });

  it("says the capture is interrupted while it is retried, as a warning", () => {
    renderHero(desktopOn, buffering(desktopGame, { interrupted: true, desktop: { monitorMissing: false } }));
    const chip = screen.getByText("Capture interrupted — retrying");
    expect(chip).toHaveClass("ow-chip", "ow-chip-warn");
  });

  it("shows nothing while the capture works, or from builds without the flag", () => {
    renderHero(base, buffering(ember, { interrupted: false }));
    expect(screen.queryByText("Capture interrupted — retrying")).not.toBeInTheDocument();
    renderHero(base, buffering(ember));
    expect(screen.queryByText("Capture interrupted — retrying")).not.toBeInTheDocument();
  });
});

describe("Hero muted-in-the-mixer chip", () => {
  beforeEach(() => {
    vi.mocked(listMonitors).mockReset().mockResolvedValue(monitors);
  });

  it("names the game when its sound is muted in the Windows volume mixer", () => {
    renderHero(base, buffering(ember, { mutedAudio: ["Game"] }));
    expect(screen.getByText("Ember Run is muted in the Windows volume mixer")).toBeInTheDocument();
  });

  it("names an allowed app by its program and the game in whole-desktop mode", () => {
    renderHero(base, buffering(ember, { mutedAudio: ["discord.exe"] }));
    expect(screen.getByText("discord.exe is muted in the Windows volume mixer")).toBeInTheDocument();
    renderHero(desktopOn, buffering(ember, { mutedAudio: ["System sound"], desktop: { monitorMissing: false } }));
    expect(screen.getAllByText("Ember Run is muted in the Windows volume mixer")).toHaveLength(1);
  });

  it("shows nothing while nothing is muted, and for statuses without the field", () => {
    renderHero(base, buffering(ember, { mutedAudio: [] }));
    renderHero(base, buffering(ember));
    expect(screen.queryByText(/muted in the Windows volume mixer/)).not.toBeInTheDocument();
  });
});
