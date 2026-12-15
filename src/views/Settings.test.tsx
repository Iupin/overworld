import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import type { About, AudioApp, Settings as AppSettings } from "../types";

vi.mock("../api", () => ({
  updateSettings: vi.fn(),
  suspendHotkey: vi.fn(async () => {}),
  resumeHotkey: vi.fn(async () => {}),
  moveClipsDir: vi.fn(),
  pickFolder: vi.fn(),
  listMicrophones: vi.fn(),
  listAudioApps: vi.fn(),
  getAbout: vi.fn(),
  startMicTest: vi.fn(),
  stopMicTest: vi.fn(),
  previewMicThreshold: vi.fn(async () => {}),
  onMicLevel: vi.fn(async () => () => {}),
  onMicTestEnded: vi.fn(async () => () => {}),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("../lib/hotkeyStatus", () => ({ useHotkeyStatus: vi.fn(() => ({ problem: null, screenshotProblem: null })) }));

import { open } from "@tauri-apps/plugin-dialog";
import {
  getAbout,
  listAudioApps,
  listMicrophones,
  moveClipsDir,
  pickFolder,
  resumeHotkey,
  startMicTest,
  stopMicTest,
  suspendHotkey,
  updateSettings,
} from "../api";
vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));
vi.mock("../lib/ffmpeg", async (real) => ({
  ...(await real<typeof import("../lib/ffmpeg")>()),
  downloadFfmpeg: vi.fn(),
  cancelFfmpeg: vi.fn(),
  pickCustomFfmpeg: vi.fn(),
  useManagedFfmpeg: vi.fn(),
}));
import Settings, { AUDIO_APPS_REFRESH_MS } from "./Settings";
import { FfmpegProvider } from "../components/Ffmpeg";
import { CUSTOM, MANAGED, ffmpegStatus } from "../components/Ffmpeg.fixtures";
import { downloadFfmpeg, pickCustomFfmpeg, useManagedFfmpeg, type FfmpegStatus } from "../lib/ffmpeg";
import { useHotkeyStatus } from "../lib/hotkeyStatus";

const base: AppSettings = {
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

const about = (legacyCapture: boolean): About => ({
  appVersion: "1.0.0",
  appLicense: "MIT License",
  thirdPartyNotices: "Third-party notices for Overworld",
  legacyCapture,
});

/** Holds the settings like App does, so returned values are shown. */
function Harness({ initial, onChange }: { initial: AppSettings; onChange?: (s: AppSettings) => void }) {
  const [settings, setSettings] = useState(initial);
  return (
    <Settings
      settings={settings}
      onChange={(s) => {
        setSettings(s);
        onChange?.(s);
      }}
    />
  );
}

function renderSettings(initial: AppSettings = base, onChange?: (s: AppSettings) => void) {
  return render(<Harness initial={initial} onChange={onChange} />);
}

/** Opens a section of the settings navigation. */
const openSection = (name: string) => fireEvent.click(screen.getByRole("tab", { name }));

/** The last settings object passed to updateSettings. */
const lastUpdate = () => vi.mocked(updateSettings).mock.calls.at(-1)?.[0] as AppSettings;

describe("Settings", () => {
  beforeEach(() => {
    // The backend echoes what it is given (lower-casing exe names like the real one, and
    // appending ".exe" to ignored names typed without it).
    vi.mocked(updateSettings)
      .mockReset()
      .mockImplementation(async (s) => ({
        ...s,
        ignoredExes: s.ignoredExes.map((x) => (x.toLowerCase().endsWith(".exe") ? x : `${x}.exe`).toLowerCase()),
        audio: { ...s.audio, allowedApps: s.audio.allowedApps.map((a) => a.toLowerCase()) },
      }));
    vi.mocked(moveClipsDir)
      .mockReset()
      .mockImplementation(async (dir) => ({ ...base, clipsDir: dir }));
    vi.mocked(pickFolder).mockReset().mockResolvedValue("E:\\NewClips");
    vi.mocked(listMicrophones).mockReset().mockResolvedValue([
      { id: "{mic-usb}", name: "USB Headset", isDefault: false },
      { id: "{mic-array}", name: "Microphone Array", isDefault: true },
    ]);
    vi.mocked(listAudioApps).mockReset().mockResolvedValue([
      { exe: "player.exe", name: "Music Player", playing: true },
      { exe: "discord.exe", name: "Discord", playing: false },
    ]);
    vi.mocked(getAbout).mockReset().mockResolvedValue(about(false));
    vi.mocked(open).mockReset();
    vi.mocked(suspendHotkey).mockReset().mockResolvedValue(undefined);
    vi.mocked(resumeHotkey).mockReset().mockResolvedValue(undefined);
  });

  it("changing the clip length to 60 calls updateSettings with clipSeconds 60", async () => {
    const onChange = vi.fn();
    const user = userEvent.setup();
    renderSettings(base, onChange);
    const length = screen.getByLabelText("Clip length (seconds)");
    await user.clear(length);
    await user.type(length, "60{Enter}");

    await vi.waitFor(() => expect(updateSettings).toHaveBeenCalledTimes(1));
    expect(lastUpdate()).toEqual({ ...base, clipSeconds: 60 });
    await vi.waitFor(() => expect(onChange).toHaveBeenCalledWith({ ...base, clipSeconds: 60 }));
    expect(screen.getByLabelText("Clip length")).toHaveValue("60");
  });

  it("clamps clip lengths outside 15 to 300 seconds", async () => {
    const user = userEvent.setup();
    renderSettings();
    const length = screen.getByLabelText("Clip length (seconds)");

    await user.clear(length);
    await user.type(length, "500");
    await user.tab();
    await vi.waitFor(() => expect(lastUpdate()?.clipSeconds).toBe(300));
    expect(length).toHaveValue(300);

    await user.clear(length);
    await user.type(length, "5{Enter}");
    await vi.waitFor(() => expect(lastUpdate().clipSeconds).toBe(15));
    expect(length).toHaveValue(15);
  });

  it("saves the clip length slider when released", async () => {
    renderSettings();
    const slider = screen.getByLabelText("Clip length");
    fireEvent.change(slider, { target: { value: "120" } });
    expect(updateSettings).not.toHaveBeenCalled();
    fireEvent.pointerUp(slider);
    await vi.waitFor(() => expect(lastUpdate()?.clipSeconds).toBe(120));
  });

  it("saves quality and start with Windows", async () => {
    const user = userEvent.setup();
    renderSettings();
    await user.click(screen.getByRole("radio", { name: "1080p" }));
    await vi.waitFor(() => expect(lastUpdate()?.maxHeight).toBe(1080));
    await user.click(screen.getByRole("radio", { name: "30 fps" }));
    await vi.waitFor(() => expect(lastUpdate().fps).toBe(30));
    await user.click(screen.getByRole("radio", { name: "High" }));
    await vi.waitFor(() => expect(lastUpdate().bitrate).toBe("high"));
    await user.click(screen.getByLabelText("Start with Windows"));
    await vi.waitFor(() => expect(lastUpdate().autostart).toBe(false));
    expect(lastUpdate()).toMatchObject({ maxHeight: 1080, fps: 30, bitrate: "high" });
  });

  it("describes the quality levels in words true for every encoder", () => {
    renderSettings();
    expect(screen.getByRole("radiogroup", { name: "Picture quality" })).toBeInTheDocument();
    expect(
      screen.getByText(
        "Higher keeps more detail and makes larger files. With NVIDIA and AMD graphics, calm scenes take less space than busy ones.",
      ),
    ).toBeInTheDocument();
  });

  it("notes that changing video settings during a game restarts the buffer", () => {
    renderSettings();
    expect(
      screen.getByText(
        "Changing these while a game is being recorded restarts the recording: the buffer starts again from then.",
      ),
    ).toBeInTheDocument();
  });

  it("shows the value updateSettings returns", async () => {
    vi.mocked(updateSettings).mockImplementation(async (s) => ({ ...s, maxHeight: 720 }));
    const user = userEvent.setup();
    renderSettings();
    await user.click(screen.getByRole("radio", { name: "2160p" }));
    await vi.waitFor(() => expect(screen.getByRole("radio", { name: "720p" })).toBeChecked());
  });

  it("keeps the old hotkey and shows the message when the hotkey is taken", async () => {
    vi.mocked(updateSettings).mockRejectedValue({
      kind: "hotkeyTaken",
      message: "Ctrl+Shift+S is already used by another program",
    });
    const onChange = vi.fn();
    renderSettings(base, onChange);
    openSection("Hotkey");
    const hotkey = screen.getByLabelText("Save hotkey");
    fireEvent.click(hotkey);
    fireEvent.keyDown(hotkey, { key: "s", code: "KeyS", ctrlKey: true, shiftKey: true });

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Ctrl+Shift+S is already used by another program",
    );
    expect(lastUpdate().hotkey).toBe("Ctrl+Shift+S");
    await vi.waitFor(() => expect(hotkey).toHaveValue("Alt+F10"));
    expect(onChange).not.toHaveBeenCalled();
    // The old hotkey was suspended for the recording and is registered again afterwards.
    expect(suspendHotkey).toHaveBeenCalledTimes(1);
    expect(resumeHotkey).toHaveBeenCalledTimes(1);
    expect(vi.mocked(resumeHotkey).mock.invocationCallOrder[0]).toBeGreaterThan(
      vi.mocked(updateSettings).mock.invocationCallOrder[0],
    );
  });

  it("shows why a saved mouse hotkey does not work", async () => {
    vi.mocked(useHotkeyStatus).mockReturnValue({
      problem: "The save hotkey Mouse4 does not work: Windows did not let Overworld watch the mouse.",
      screenshotProblem: null,
    });
    renderSettings({ ...base, hotkey: "Mouse4" });
    openSection("Hotkey");
    expect(screen.getByLabelText("Save hotkey")).toHaveValue("Mouse 4 (back thumb button)");
    expect(screen.getByRole("alert")).toHaveTextContent("Mouse4 does not work");
    vi.mocked(useHotkeyStatus).mockReturnValue({ problem: null, screenshotProblem: null });
  });

  describe("screenshot hotkey", () => {
    it("is empty by default and saves a recorded hotkey", async () => {
      renderSettings();
      openSection("Hotkey");
      const field = screen.getByLabelText("Screenshot hotkey");
      expect(field).toHaveValue("");
      expect(field).toHaveAttribute("placeholder", "Not set");
      expect(screen.queryByRole("button", { name: "Clear the screenshot hotkey" })).toBeNull();
      fireEvent.click(field);
      fireEvent.keyDown(field, { key: "F8" });
      await vi.waitFor(() => expect(lastUpdate()?.screenshotHotkey).toBe("F8"));
      expect(lastUpdate().hotkey).toBe("Alt+F10");
      await vi.waitFor(() => expect(field).toHaveValue("F8"));
    });

    it("clears with its button", async () => {
      const onChange = vi.fn();
      renderSettings({ ...base, screenshotHotkey: "Ctrl+Mouse4" }, onChange);
      openSection("Hotkey");
      expect(screen.getByLabelText("Screenshot hotkey")).toHaveValue("Ctrl+Mouse 4 (back thumb button)");
      fireEvent.click(screen.getByRole("button", { name: "Clear the screenshot hotkey" }));
      await vi.waitFor(() => expect(lastUpdate()?.screenshotHotkey).toBeNull());
      await vi.waitFor(() => expect(onChange).toHaveBeenCalledWith({ ...base, screenshotHotkey: null }));
    });

    it("refuses the save hotkey's combination, keeping the old one", async () => {
      renderSettings({ ...base, screenshotHotkey: "F8" });
      openSection("Hotkey");
      const field = screen.getByLabelText("Screenshot hotkey");
      fireEvent.click(field);
      fireEvent.keyDown(field, { key: "F10", altKey: true });
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "Alt+F10 is already the save hotkey. Choose a different combination for the screenshot hotkey.",
      );
      expect(updateSettings).not.toHaveBeenCalled();
      await vi.waitFor(() => expect(field).toHaveValue("F8"));
    });

    it("the save hotkey refuses the screenshot hotkey's combination", async () => {
      renderSettings({ ...base, screenshotHotkey: "Mouse5" });
      openSection("Hotkey");
      const field = screen.getByLabelText("Save hotkey");
      fireEvent.click(field);
      fireEvent.mouseDown(field, { button: 4 });
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "Mouse5 is already the screenshot hotkey. Choose a different combination for the save hotkey.",
      );
      expect(updateSettings).not.toHaveBeenCalled();
      await vi.waitFor(() => expect(field).toHaveValue("Alt+F10"));
    });

    it("shows the backend's refusal under its own field", async () => {
      vi.mocked(updateSettings).mockRejectedValue({
        kind: "hotkeyUnavailable",
        message: "The screenshot hotkey Mouse4 does not work: Windows did not let Overworld watch the mouse.",
      });
      renderSettings();
      openSection("Hotkey");
      const field = screen.getByLabelText("Screenshot hotkey");
      fireEvent.click(field);
      fireEvent.mouseDown(field, { button: 3 });
      expect(await screen.findByRole("alert")).toHaveTextContent("The screenshot hotkey Mouse4 does not work");
      await vi.waitFor(() => expect(field).toHaveValue(""));
    });

    it("shows why a saved screenshot hotkey does not work", () => {
      vi.mocked(useHotkeyStatus).mockReturnValue({
        problem: null,
        screenshotProblem: "The screenshot hotkey Mouse4 does not work: Windows did not let Overworld watch the mouse.",
      });
      renderSettings({ ...base, screenshotHotkey: "Mouse4" });
      openSection("Hotkey");
      expect(screen.getByRole("alert")).toHaveTextContent("The screenshot hotkey Mouse4 does not work");
      vi.mocked(useHotkeyStatus).mockReturnValue({ problem: null, screenshotProblem: null });
    });
  });

  it("records a thumb button as the new hotkey", async () => {
    renderSettings();
    openSection("Hotkey");
    const hotkey = screen.getByLabelText("Save hotkey");
    fireEvent.click(hotkey);
    fireEvent.mouseDown(hotkey, { button: 4, ctrlKey: true });
    await vi.waitFor(() => expect(lastUpdate()?.hotkey).toBe("Ctrl+Mouse5"));
    await vi.waitFor(() => expect(hotkey).toHaveValue("Ctrl+Mouse 5 (forward thumb button)"));
  });

  it("saves a new hotkey", async () => {
    renderSettings();
    openSection("Hotkey");
    const hotkey = screen.getByLabelText("Save hotkey");
    fireEvent.click(hotkey);
    expect(hotkey).toHaveAttribute("placeholder", "Press a key combination or mouse button…");
    fireEvent.keyDown(hotkey, { key: "F9" });
    await vi.waitFor(() => expect(lastUpdate()?.hotkey).toBe("F9"));
    await vi.waitFor(() => expect(hotkey).not.toHaveAttribute("aria-busy"));
    expect(hotkey).toHaveValue("F9");
  });

  it("leaving the Hotkey section while recording registers the old hotkey again", async () => {
    renderSettings();
    openSection("Hotkey");
    fireEvent.click(screen.getByLabelText("Save hotkey"));
    await vi.waitFor(() => expect(suspendHotkey).toHaveBeenCalledTimes(1));
    openSection("Recording");
    await vi.waitFor(() => expect(resumeHotkey).toHaveBeenCalledTimes(1));
    expect(updateSettings).not.toHaveBeenCalled();
  });

  it("moves the clips folder with the dialog answer", async () => {
    const onChange = vi.fn();
    const user = userEvent.setup();
    renderSettings(base, onChange);
    openSection("Storage");
    await user.click(screen.getByRole("button", { name: "Browse" }));
    const dialog = await screen.findByRole("group", { name: "Move existing clips to the new folder?" });
    await user.click(within(dialog).getByRole("button", { name: "Move clips" }));

    expect(moveClipsDir).toHaveBeenCalledWith("E:\\NewClips", true);
    await vi.waitFor(() =>
      expect(onChange).toHaveBeenCalledWith({ ...base, clipsDir: "E:\\NewClips" }),
    );
    expect(screen.getByText("E:\\NewClips")).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Move existing clips to the new folder?" })).toBeNull();
  });

  it("changes the clips folder without moving files when the answer is no", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Storage");
    await user.click(screen.getByRole("button", { name: "Browse" }));
    await user.click(await screen.findByRole("button", { name: "Don't move" }));
    expect(moveClipsDir).toHaveBeenCalledWith("E:\\NewClips", false);
  });

  it("does nothing when the folder change is cancelled", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Storage");
    await user.click(screen.getByRole("button", { name: "Browse" }));
    await user.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(moveClipsDir).not.toHaveBeenCalled();
    expect(screen.getByText("D:\\Clips")).toBeInTheDocument();
  });

  it("shows an error when moving the folder fails", async () => {
    vi.mocked(moveClipsDir).mockRejectedValue({ kind: "io", message: "E: is full" });
    const user = userEvent.setup();
    renderSettings();
    openSection("Storage");
    await user.click(screen.getByRole("button", { name: "Browse" }));
    await user.click(await screen.findByRole("button", { name: "Move clips" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("E: is full");
    expect(screen.getByText("D:\\Clips")).toBeInTheDocument();
  });

  it("shows game audio as always included, with no remove button", async () => {
    renderSettings();
    openSection("Audio");
    const row = screen.getByText("Game audio — always included").closest("li") as HTMLElement;
    expect(row).not.toBeNull();
    expect(within(row).queryByRole("button")).toBeNull();
  });

  it("picking a microphone calls updateSettings with its id", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Audio");
    await screen.findByRole("option", { name: "USB Headset" });
    await user.selectOptions(screen.getByLabelText("Microphone"), "USB Headset");
    await vi.waitFor(() => expect(lastUpdate()?.audio.microphone).toBe("{mic-usb}"));
    expect(screen.getByLabelText("Microphone")).toHaveValue("{mic-usb}");

    await user.selectOptions(screen.getByLabelText("Microphone"), "No microphone");
    await vi.waitFor(() => expect(lastUpdate().audio.microphone).toBeNull());
  });

  it("saves the microphone volume when the slider is released", async () => {
    renderSettings({ ...base, audio: { ...base.audio, microphone: "{mic-usb}" } });
    openSection("Audio");
    const volume = screen.getByLabelText("Microphone volume");
    fireEvent.change(volume, { target: { value: "40" } });
    fireEvent.keyUp(volume, { key: "ArrowLeft" });
    await vi.waitFor(() => expect(lastUpdate()?.audio.micVolume).toBe(40));
  });

  it("the microphone volume goes to 200 % with a mark at 100 % and a hint above it", async () => {
    renderSettings({ ...base, audio: { ...base.audio, microphone: "{mic-usb}" } });
    openSection("Audio");
    const volume = screen.getByLabelText("Microphone volume");
    expect(volume).toHaveAttribute("min", "0");
    expect(volume).toHaveAttribute("max", "200");
    expect(volume).toHaveAttribute("step", "1");
    expect(volume).toHaveAttribute("aria-valuetext", "100 %");
    expect(screen.getByText("100 %", { selector: ".ow-range-value" })).toBeInTheDocument();
    expect(screen.getByText("100 % — as recorded")).toBeInTheDocument();
    const hint = "Louder than your microphone delivers; a limiter prevents clipping";
    expect(screen.queryByText(hint)).not.toBeInTheDocument();

    fireEvent.change(volume, { target: { value: "150" } });
    expect(volume).toHaveAttribute("aria-valuetext", "150 %");
    expect(screen.getByText("150 %", { selector: ".ow-range-value" })).toBeInTheDocument();
    expect(screen.getByText(hint)).toBeInTheDocument();
    fireEvent.keyUp(volume, { key: "ArrowRight" });
    await vi.waitFor(() => expect(lastUpdate()?.audio.micVolume).toBe(150));

    fireEvent.change(volume, { target: { value: "200" } });
    fireEvent.pointerUp(volume);
    await vi.waitFor(() => expect(lastUpdate()?.audio.micVolume).toBe(200));

    fireEvent.change(volume, { target: { value: "100" } });
    expect(screen.queryByText(hint)).not.toBeInTheDocument();
  });

  it("shows a saved boosted microphone volume", () => {
    renderSettings({ ...base, audio: { ...base.audio, microphone: "{mic-usb}", micVolume: 180 } });
    openSection("Audio");
    expect(screen.getByLabelText("Microphone volume")).toHaveValue("180");
    expect(screen.getByText("180 %", { selector: ".ow-range-value" })).toBeInTheDocument();
    expect(screen.getByText("Louder than your microphone delivers; a limiter prevents clipping")).toBeInTheDocument();
  });

  it("switches noise suppression on and off", async () => {
    const user = userEvent.setup();
    renderSettings({ ...base, audio: { ...base.audio, microphone: "{mic-usb}" } });
    openSection("Audio");
    const suppression = screen.getByRole("checkbox", { name: "Noise suppression" });
    expect(suppression).not.toBeChecked();
    await user.click(suppression);
    await vi.waitFor(() => expect(lastUpdate()?.audio.micNoiseSuppression).toBe("on"));
    await vi.waitFor(() => expect(suppression).toBeChecked());
    await user.click(suppression);
    await vi.waitFor(() => expect(lastUpdate().audio.micNoiseSuppression).toBe("off"));
  });

  it("switches the noise gate on with the default threshold and saves a new threshold on release", async () => {
    const user = userEvent.setup();
    renderSettings({ ...base, audio: { ...base.audio, microphone: "{mic-usb}" } });
    openSection("Audio");
    const threshold = screen.getByRole("slider", { name: "Gate threshold" });
    expect(threshold).toBeDisabled();
    expect(threshold).toHaveValue("-45");
    expect(screen.getByText("-45 dB")).toBeInTheDocument();

    await user.click(screen.getByRole("checkbox", { name: "Noise gate" }));
    await vi.waitFor(() => expect(lastUpdate()?.audio.micNoiseGate).toEqual({ enabled: true, thresholdDb: -45 }));
    await vi.waitFor(() => expect(threshold).toBeEnabled());

    fireEvent.change(threshold, { target: { value: "-38" } });
    expect(threshold).toHaveAttribute("aria-valuetext", "-38 dB");
    expect(updateSettings).toHaveBeenCalledTimes(1);
    fireEvent.pointerUp(threshold);
    await vi.waitFor(() => expect(lastUpdate().audio.micNoiseGate).toEqual({ enabled: true, thresholdDb: -38 }));
  });

  it("offers the experimental surround recording, off by default, and saves it", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Audio");
    const surround = screen.getByRole("checkbox", {
      name: "Record surround devices channel by channel (experimental)",
    });
    expect(surround).not.toBeChecked();
    expect(
      screen.getByText(
        "For 5.1/7.1 and virtual-surround headsets whose clips are too quiet. Not yet tested on real hardware.",
      ),
    ).toBeInTheDocument();
    await user.click(surround);
    await vi.waitFor(() => expect(lastUpdate()?.audio.surroundCapture).toBe(true));
    await vi.waitFor(() => expect(surround).toBeChecked());
  });

  it("disables the microphone effects and the test without a microphone", () => {
    renderSettings();
    openSection("Audio");
    expect(screen.getByRole("checkbox", { name: "Noise suppression" })).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: "Noise gate" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Test microphone" })).toBeDisabled();
  });

  it("stops a running microphone test when another section is opened", async () => {
    vi.mocked(startMicTest).mockReset().mockResolvedValue(1);
    vi.mocked(stopMicTest).mockReset().mockResolvedValue(undefined);
    const user = userEvent.setup();
    renderSettings({ ...base, audio: { ...base.audio, microphone: "{mic-usb}" } });
    openSection("Audio");
    await user.click(screen.getByRole("button", { name: "Test microphone" }));
    await screen.findByRole("button", { name: "Stop test" });
    openSection("Games");
    expect(stopMicTest).toHaveBeenCalledTimes(1);
  });

  it("lists applications with sound as tick boxes, playing first, and ticks and unticks them", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Audio");
    const list = await screen.findByRole("list", { name: "Applications" });
    const rows = within(list).getAllByRole("checkbox");
    expect(rows.map((r) => r.closest("label")?.textContent)).toEqual([
      "Music Playerplayer.exeplaying",
      "Discorddiscord.exe",
    ]);
    expect(rows.every((r) => !(r as HTMLInputElement).checked)).toBe(true);
    expect(
      screen.getByText(
        "Game audio and the selected microphone are always recorded. Other applications are recorded only when switched on.",
      ),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("checkbox", { name: /Discord/ }));
    await vi.waitFor(() => expect(lastUpdate()?.audio.allowedApps).toEqual(["discord.exe"]));
    await vi.waitFor(() => expect(screen.getByRole("checkbox", { name: /Discord/ })).toBeChecked());

    await user.click(screen.getByRole("checkbox", { name: /Discord/ }));
    await vi.waitFor(() => expect(lastUpdate().audio.allowedApps).toEqual([]));
    await vi.waitFor(() => expect(screen.getByRole("checkbox", { name: /Discord/ })).not.toBeChecked());
  });

  it("keeps an allowed application without sound listed and ticked so it can be unticked", async () => {
    const user = userEvent.setup();
    renderSettings({ ...base, audio: { ...base.audio, allowedApps: ["teamspeak.exe"] } });
    openSection("Audio");
    const box = await screen.findByRole("checkbox", { name: /teamspeak\.exe/ });
    expect(box).toBeChecked();
    await user.click(box);
    await vi.waitFor(() => expect(lastUpdate()?.audio.allowedApps).toEqual([]));
  });

  it("refreshes the application list every few seconds and when the window gains focus", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      renderSettings();
      openSection("Audio");
      await vi.waitFor(() => expect(listAudioApps).toHaveBeenCalledTimes(1));
      await screen.findByRole("checkbox", { name: /Discord/ });
      vi.mocked(listAudioApps).mockResolvedValue([
        { exe: "discord.exe", name: "Discord", playing: true },
        { exe: "player.exe", name: "Music Player", playing: false },
      ]);
      await act(async () => {
        vi.advanceTimersByTime(AUDIO_APPS_REFRESH_MS);
      });
      await vi.waitFor(() => expect(listAudioApps).toHaveBeenCalledTimes(2));
      // The rows stay where they were; only the "playing" mark moves.
      await vi.waitFor(() =>
        expect(within(screen.getByRole("list", { name: "Applications" })).getAllByRole("checkbox").map((r) => r.closest("label")?.textContent)).toEqual([
          "Music Playerplayer.exe",
          "Discorddiscord.exeplaying",
        ]),
      );
      act(() => {
        window.dispatchEvent(new Event("focus"));
      });
      await vi.waitFor(() => expect(listAudioApps).toHaveBeenCalledTimes(3));
    } finally {
      vi.useRealTimers();
    }
  });

  it("sorts the application list again, playing first, when the Audio section is opened", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Audio");
    await screen.findByRole("checkbox", { name: /Discord/ });
    vi.mocked(listAudioApps).mockResolvedValue([
      { exe: "discord.exe", name: "Discord", playing: true },
      { exe: "player.exe", name: "Music Player", playing: false },
    ]);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await screen.findByText("playing", { selector: ".ow-chip-playing" });
    await vi.waitFor(() =>
      expect(within(screen.getByRole("list", { name: "Applications" })).getAllByRole("checkbox")[1].closest("label")).toHaveTextContent("playing"),
    );
    await user.click(screen.getByRole("tab", { name: "Games" }));
    await user.click(screen.getByRole("tab", { name: "Audio" }));
    await vi.waitFor(() =>
      expect(within(screen.getByRole("list", { name: "Applications" })).getAllByRole("checkbox")[0].closest("label")).toHaveTextContent("Discord"),
    );
  });

  it("keeps rows in place while the pointer is over the list, then drops gone ones", async () => {
    renderSettings();
    openSection("Audio");
    const list = await screen.findByRole("list", { name: "Applications" });
    await within(list).findByRole("checkbox", { name: /Discord/ });
    fireEvent.pointerEnter(list);
    vi.mocked(listAudioApps).mockResolvedValue([
      { exe: "chat.exe", name: "Chat", playing: true },
      { exe: "discord.exe", name: "Discord", playing: false },
    ]);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    const labels = () => within(list).getAllByRole("checkbox").map((r) => r.closest("label")?.textContent);
    // Music Player has gone silent but keeps its row; the new application goes last.
    await vi.waitFor(() => expect(labels()).toEqual(["Music Playerplayer.exe", "Discorddiscord.exe", "Chatchat.exe" + "playing"]));
    fireEvent.pointerLeave(list);
    await vi.waitFor(() => expect(labels()).toEqual(["Discorddiscord.exe", "Chatchat.exeplaying"]));
  });

  it("never lets a refresh overlap another, and pauses refreshing while the window is hidden", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const visibility = vi.spyOn(document, "visibilityState", "get");
    try {
      let finish!: (apps: AudioApp[]) => void;
      vi.mocked(listAudioApps).mockReturnValue(new Promise((r) => (finish = r)));
      renderSettings();
      expect(listAudioApps).toHaveBeenCalledTimes(1);
      await act(async () => {
        vi.advanceTimersByTime(AUDIO_APPS_REFRESH_MS * 2);
      });
      window.dispatchEvent(new Event("focus"));
      expect(listAudioApps).toHaveBeenCalledTimes(1); // the first is still running
      await act(async () => finish([]));

      visibility.mockReturnValue("hidden");
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      vi.mocked(listAudioApps).mockResolvedValue([]);
      await act(async () => {
        vi.advanceTimersByTime(AUDIO_APPS_REFRESH_MS * 3);
      });
      expect(listAudioApps).toHaveBeenCalledTimes(1);

      visibility.mockReturnValue("visible");
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      await vi.waitFor(() => expect(listAudioApps).toHaveBeenCalledTimes(2));
    } finally {
      visibility.mockRestore();
      vi.useRealTimers();
    }
  });

  it("keeps the typed executable in the field when it is rejected", async () => {
    vi.mocked(updateSettings).mockRejectedValueOnce({ kind: "invalidInput", message: '"a?b" is not a program name' });
    const user = userEvent.setup();
    renderSettings();
    openSection("Audio");
    const input = screen.getByLabelText("Executable name");
    await user.type(input, "a?b{Enter}");
    await screen.findByRole("alert");
    expect(input).toHaveValue("a?b");
  });

  it("keeps the typed program to ignore in the field when it is rejected", async () => {
    vi.mocked(updateSettings).mockRejectedValueOnce({ kind: "invalidInput", message: '".exe" is not a program name' });
    const user = userEvent.setup();
    renderSettings();
    openSection("Games");
    const input = screen.getByLabelText("Executable to ignore");
    await user.type(input, ".exe{Enter}");
    await screen.findByRole("alert");
    expect(input).toHaveValue(".exe");
  });

  it("moves between sections with the navigation and the arrow keys", async () => {
    const user = userEvent.setup();
    renderSettings();
    expect(screen.getByRole("tab", { name: "Recording" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tabpanel")).toHaveAccessibleName("Recording");
    expect(screen.queryByLabelText("Save hotkey")).toBeNull();

    await user.click(screen.getByRole("tab", { name: "Hotkey" }));
    expect(screen.getByLabelText("Save hotkey")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Hotkey" })).toHaveFocus();

    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("tab", { name: "Storage" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tab", { name: "Storage" })).toHaveFocus();
    expect(screen.getByRole("button", { name: "Browse" })).toBeInTheDocument();

    await user.keyboard("{Home}");
    expect(screen.getByRole("tab", { name: "Recording" })).toHaveFocus();
    await user.keyboard("{ArrowUp}");
    expect(screen.getByRole("tab", { name: "About" })).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByText("1.0.0")).toBeInTheDocument();
  });

  it("stops refreshing the application list when Settings closes", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const view = renderSettings();
      await vi.waitFor(() => expect(listAudioApps).toHaveBeenCalledTimes(1));
      view.unmount();
      await act(async () => {
        vi.advanceTimersByTime(AUDIO_APPS_REFRESH_MS * 3);
      });
      window.dispatchEvent(new Event("focus"));
      expect(listAudioApps).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("adds a typed exe name and ignores duplicates whatever their case", async () => {
    const user = userEvent.setup();
    renderSettings({ ...base, audio: { ...base.audio, allowedApps: ["discord.exe"] } });
    openSection("Audio");
    const name = screen.getByLabelText("Executable name");

    await user.type(name, "DISCORD.EXE");
    await user.click(screen.getByRole("button", { name: "Add executable" }));
    expect(updateSettings).not.toHaveBeenCalled();

    await user.clear(name);
    await user.type(name, "TeamSpeak.exe{Enter}");
    await vi.waitFor(() =>
      expect(lastUpdate()?.audio.allowedApps).toEqual(["discord.exe", "TeamSpeak.exe"]),
    );
    await vi.waitFor(() => expect(name).toHaveValue(""));
  });

  it("allows at most 6 applications", async () => {
    const six = ["a.exe", "b.exe", "c.exe", "d.exe", "e.exe", "f.exe"];
    renderSettings({ ...base, audio: { ...base.audio, allowedApps: six } });
    openSection("Audio");
    await screen.findByRole("checkbox", { name: /Discord/ });
    expect(screen.getByText("Up to 6 applications")).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: /Discord/ })).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: /a\.exe/ })).toBeEnabled();
    expect(screen.getByLabelText("Executable name")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Add executable" })).toBeDisabled();
  });

  it("shows that adding or removing audio sources restarts the buffer", () => {
    renderSettings();
    openSection("Audio");
    expect(
      screen.getByText(
        "Adding or removing the microphone or applications, or switching surround recording, while a game is running restarts the recording buffer.",
      ),
    ).toBeInTheDocument();
  });

  it("keeps applying changes after one that throws synchronously", async () => {
    vi.mocked(updateSettings).mockImplementationOnce(() => {
      throw new Error("invoke is not available");
    });
    const user = userEvent.setup();
    renderSettings();
    await user.click(screen.getByRole("radio", { name: "30 fps" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("invoke is not available");

    await user.click(screen.getByRole("radio", { name: "Low" }));
    await vi.waitFor(() => expect(updateSettings).toHaveBeenCalledTimes(2));
    await vi.waitFor(() => expect(screen.getByRole("radio", { name: "Low" })).toBeChecked());
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps a failed microphone list on screen after an unrelated change succeeds", async () => {
    vi.mocked(listMicrophones).mockRejectedValue({ kind: "audio", message: "audio service stopped" });
    const user = userEvent.setup();
    renderSettings();
    expect(await screen.findByRole("alert")).toHaveTextContent("audio service stopped");

    await user.click(screen.getByRole("radio", { name: "30 fps" }));
    await vi.waitFor(() => expect(screen.getByRole("radio", { name: "30 fps" })).toBeChecked());
    expect(screen.getByRole("alert")).toHaveTextContent("audio service stopped");
  });

  it("shows a failed update and a failed list separately", async () => {
    vi.mocked(listAudioApps).mockRejectedValue({ kind: "audio", message: "cannot list applications" });
    vi.mocked(updateSettings).mockRejectedValue({ kind: "io", message: "settings.json is locked" });
    const user = userEvent.setup();
    renderSettings();
    await screen.findByText(/cannot list applications/);
    await user.click(screen.getByRole("radio", { name: "30 fps" }));
    await screen.findByText(/settings.json is locked/);
    expect(screen.getAllByRole("alert")).toHaveLength(2);
  });

  it("clears the application list error once the list loads", async () => {
    vi.mocked(listAudioApps).mockRejectedValueOnce({ kind: "audio", message: "cannot list applications" });
    renderSettings();
    await screen.findByText(/cannot list applications/);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await vi.waitFor(() => expect(screen.queryByText(/cannot list applications/)).toBeNull());
    openSection("Audio");
    expect(await screen.findByRole("checkbox", { name: /Discord/ })).toBeInTheDocument();
  });

  it("disables the allowed applications and shows the legacy note when legacyCapture", async () => {
    vi.mocked(getAbout).mockResolvedValue(about(true));
    renderSettings({ ...base, audio: { ...base.audio, allowedApps: ["discord.exe"] } });
    openSection("Audio");
    expect(
      await screen.findByText("On this version of Windows, clips include all system sound."),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Executable name")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Add executable" })).toBeDisabled();
    expect(await screen.findByRole("checkbox", { name: /Discord/ })).toBeDisabled();
  });

  it("shows no legacy note and enables the applications otherwise", async () => {
    renderSettings();
    openSection("Audio");
    await screen.findByRole("checkbox", { name: /Discord/ });
    await vi.waitFor(() => expect(getAbout).toHaveBeenCalled());
    expect(screen.queryByText("On this version of Windows, clips include all system sound.")).toBeNull();
    expect(screen.getByLabelText("Executable name")).toBeEnabled();
  });

  it("adds a manually added game from the exe picker and removes it", async () => {
    vi.mocked(open).mockResolvedValue("C:\\Games\\Celeste\\Celeste.exe");
    const user = userEvent.setup();
    renderSettings();
    openSection("Games");
    await user.click(screen.getByRole("button", { name: "Add game" }));

    expect(open).toHaveBeenCalledWith({
      filters: [{ name: "Programs", extensions: ["exe"] }],
      multiple: false,
    });
    await vi.waitFor(() =>
      expect(lastUpdate()?.manualGames).toEqual(["C:\\Games\\Celeste\\Celeste.exe"]),
    );
    await user.click(await screen.findByRole("button", { name: "Remove C:\\Games\\Celeste\\Celeste.exe" }));
    await vi.waitFor(() => expect(lastUpdate().manualGames).toEqual([]));
  });

  it("adds nothing when the exe picker is cancelled", async () => {
    vi.mocked(open).mockResolvedValue(null);
    const user = userEvent.setup();
    renderSettings();
    openSection("Games");
    await user.click(screen.getByRole("button", { name: "Add game" }));
    await vi.waitFor(() => expect(open).toHaveBeenCalled());
    expect(updateSettings).not.toHaveBeenCalled();
  });

  it("turns the save sound off and on", async () => {
    const user = userEvent.setup();
    renderSettings();
    const sound = screen.getByLabelText("Play a sound when a clip is saved (or a save fails)");
    // Absent in settings from older versions: on.
    expect(sound).toBeChecked();
    await user.click(sound);
    await vi.waitFor(() => expect(lastUpdate()?.saveSound).toBe(false));
  });

  it("turns clip loudness normalisation off in Audio (absent in older settings: on)", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Audio");
    const normalise = await screen.findByRole("checkbox", { name: "Normalise clip loudness" });
    expect(normalise).toBeChecked();
    expect(normalise).toHaveAccessibleDescription(/same loudness in the background/);
    await user.click(normalise);
    await vi.waitFor(() => expect(lastUpdate()?.normaliseLoudness).toBe(false));
  });

  it("turns the in-game notification off and on", async () => {
    const user = userEvent.setup();
    renderSettings();
    const popup = screen.getByLabelText("Show a notification over the game when a clip is saved");
    // Absent in settings from older versions: on.
    expect(popup).toBeChecked();
    await user.click(popup);
    await vi.waitFor(() => expect(lastUpdate()?.ingameNotification).toBe(false));
  });

  it("adds and removes ignored executables", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Games");
    await user.type(screen.getByLabelText("Executable to ignore"), "launcher.exe");
    await user.click(screen.getByRole("button", { name: "Ignore" }));
    await vi.waitFor(() => expect(lastUpdate()?.ignoredExes).toEqual(["launcher.exe"]));

    await user.click(await screen.findByRole("button", { name: "Stop ignoring launcher.exe" }));
    await vi.waitFor(() => expect(lastUpdate().ignoredExes).toEqual([]));
  });

  it("shows the stored name of an ignored program typed without .exe, and the hint", async () => {
    const user = userEvent.setup();
    renderSettings();
    openSection("Games");
    expect(screen.getByText("Programs listed here are never treated as games.")).toBeInTheDocument();
    await user.type(screen.getByLabelText("Executable to ignore"), "Overlay{Enter}");
    expect(await screen.findByRole("button", { name: "Stop ignoring overlay.exe" })).toBeInTheDocument();
    expect(screen.getByText("overlay.exe")).toBeInTheDocument();
  });

  it("shows a rejected ignored entry inline, next to the field", async () => {
    vi.mocked(updateSettings).mockRejectedValueOnce({
      kind: "invalidInput",
      message: '".exe" is not a program name',
    });
    const user = userEvent.setup();
    renderSettings();
    openSection("Games");
    const input = screen.getByLabelText("Executable to ignore");
    await user.type(input, ".exe{Enter}");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent('".exe" is not a program name');
    expect(input.closest(".ow-field")).toContainElement(alert);
  });

  it("shows a rejected application entry inline", async () => {
    vi.mocked(updateSettings).mockRejectedValueOnce({ kind: "invalidInput", message: '"a?b" is not a program name' });
    const user = userEvent.setup();
    renderSettings();
    openSection("Audio");
    const input = screen.getByLabelText("Executable name");
    await user.type(input, "a?b{Enter}");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("is not a program name");
    expect(input.closest("fieldset")).toContainElement(alert);
  });

  it("applies quick successive changes on top of each other", async () => {
    const user = userEvent.setup();
    renderSettings();
    await user.click(screen.getByRole("radio", { name: "30 fps" }));
    await user.click(screen.getByRole("radio", { name: "Low" }));
    await vi.waitFor(() => expect(updateSettings).toHaveBeenCalledTimes(2));
    expect(lastUpdate()).toMatchObject({ fps: 30, bitrate: "low" });
  });

  it("shows an error from updateSettings", async () => {
    vi.mocked(updateSettings).mockRejectedValue({ kind: "io", message: "settings.json is locked" });
    const user = userEvent.setup();
    renderSettings();
    await user.click(screen.getByRole("radio", { name: "30 fps" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("settings.json is locked");
    expect(screen.getByRole("radio", { name: "60 fps" })).toBeChecked();
  });
});

describe("Settings: FFmpeg", () => {
  function renderWith(status: FfmpegStatus) {
    return render(
      <FfmpegProvider status={status} openDialog={() => {}}>
        <Harness initial={base} />
      </FfmpegProvider>,
    );
  }

  beforeEach(() => {
    vi.mocked(getAbout).mockReset().mockResolvedValue(about(false));
    vi.mocked(listMicrophones).mockReset().mockResolvedValue([]);
    vi.mocked(listAudioApps).mockReset().mockResolvedValue([]);
    vi.mocked(downloadFfmpeg).mockReset().mockResolvedValue(ffmpegStatus(null));
    vi.mocked(pickCustomFfmpeg).mockReset().mockResolvedValue(null);
    vi.mocked(useManagedFfmpeg).mockReset().mockResolvedValue(ffmpegStatus(MANAGED));
  });

  it("shows the standard download and offers the user's own file, without downloading by itself", async () => {
    const user = userEvent.setup();
    renderWith(ffmpegStatus(MANAGED));
    const group = screen.getByRole("group", { name: "FFmpeg" });
    expect(group).toHaveTextContent(`Standard download: ${MANAGED.path}`);
    expect(within(group).queryByRole("button", { name: "Download the standard build" })).toBeNull();
    await user.click(within(group).getByRole("button", { name: "Use my own ffmpeg.exe…" }));
    expect(pickCustomFfmpeg).toHaveBeenCalledTimes(1);
    expect(downloadFfmpeg).not.toHaveBeenCalled();
  });

  it("with the user's own file, offers the standard build back", async () => {
    const user = userEvent.setup();
    renderWith(ffmpegStatus(CUSTOM));
    const group = screen.getByRole("group", { name: "FFmpeg" });
    expect(group).toHaveTextContent(`Your own file: ${CUSTOM.path}`);
    await user.click(within(group).getByRole("button", { name: "Download the standard build" }));
    expect(useManagedFfmpeg).toHaveBeenCalledTimes(1);
  });

  it("says why the user's own file is not used, with the download offered", async () => {
    const notice = "Your own FFmpeg (D:\\Tools\\ffmpeg.exe) was not found. Recording and editing are off.";
    const user = userEvent.setup();
    renderWith(ffmpegStatus(null, { state: "idle" }, notice));
    const group = screen.getByRole("group", { name: "FFmpeg" });
    expect(group).toHaveTextContent("was not found");
    expect(group).toHaveTextContent("FFmpeg is not installed. Recording and editing are off until it is.");
    await user.click(within(group).getByRole("button", { name: "Download FFmpeg" }));
    expect(downloadFfmpeg).toHaveBeenCalledTimes(1);
  });

  it("shows a refused file's reason", async () => {
    vi.mocked(pickCustomFfmpeg).mockRejectedValue({
      kind: "ffmpeg",
      message: "D:\\x.exe cannot be used: this FFmpeg lacks what Overworld needs: filter gfxcapture.",
    });
    const user = userEvent.setup();
    renderWith(ffmpegStatus(MANAGED));
    await user.click(screen.getByRole("button", { name: "Use my own ffmpeg.exe…" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("lacks what Overworld needs: filter gfxcapture");
  });
});
