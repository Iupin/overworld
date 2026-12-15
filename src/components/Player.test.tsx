import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import type { Clip, ClipLoudnessEvent } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));
vi.mock("../api", () => ({
  normaliseClip: vi.fn(async () => {}),
  normaliseQueue: vi.fn(async () => []),
  setOpenClip: vi.fn(async () => {}),
  onClipLoudness: vi.fn(async () => () => {}),
  setClipMix: vi.fn(),
  deleteClip: vi.fn(),
  revealClip: vi.fn(),
  trimClip: vi.fn(),
  editorHasDraft: vi.fn(),
}));

import { deleteClip, editorHasDraft, normaliseClip, revealClip, setClipMix, setOpenClip, trimClip } from "../api";
import { receiveLoudnessEvent } from "../lib/loudness";
import { setWindowShown } from "../lib/visibility";
import Player, { NORMALISE_WAIT_MS } from "./Player";

const clip: Clip = {
  id: 7,
  path: "D:\\Clips\\Lantern Deep\\Lantern Deep 2026-12-12 20-15-00.mp4",
  gameId: "steam:4100010",
  gameName: "Lantern Deep",
  name: "Lantern Deep 2026-12-12 20-15-00",
  createdAt: 1_765_570_500,
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [
    { index: 1, label: "Game", inMix: true },
    { index: 2, label: "Microphone", inMix: true },
  ],
};

const videoSrc = `http://asset.localhost/${encodeURIComponent(clip.path)}`;

// Holds the clip as Library does, so the Player sees the clip returned by setClipMix.
function Harness({
  initial = clip,
  onClose = () => {},
  notice,
}: {
  initial?: Clip;
  onClose?: () => void;
  notice?: string | null;
}) {
  const [current, setCurrent] = useState(initial);
  return <Player clip={current} onClose={onClose} onChanged={setCurrent} onEdit={() => {}} notice={notice} />;
}

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const video = () => document.querySelector("video") as HTMLVideoElement;

// jsdom has no media playback; these stand in for the element's methods.
const pause = vi.fn();
const play = vi.fn();
const load = vi.fn();

function setPaused(paused: boolean) {
  Object.defineProperty(video(), "paused", { configurable: true, get: () => paused });
}

describe("Player", () => {
  beforeEach(() => {
    vi.mocked(setClipMix).mockReset();
    pause.mockReset();
    play.mockReset().mockResolvedValue(undefined);
    load.mockReset();
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(pause);
    vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(play);
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(load);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("says when the clip cannot be played, with its path, instead of a blank player", () => {
    render(<Harness />);
    expect(screen.queryByText(/could not be played/)).not.toBeInTheDocument();
    fireEvent.error(video());
    const message = screen.getByRole("alert");
    expect(message).toHaveTextContent("This clip could not be played");
    expect(message).toHaveTextContent(clip.path);
    expect(video()).not.toBeVisible();
  });

  it("plays the clip with autoplay under its own controls, not the browser's", () => {
    render(<Harness />);
    expect(video()).not.toHaveAttribute("controls");
    expect(video().autoplay).toBe(true);
    expect(video().getAttribute("src")).toMatch(new RegExp(`^${videoSrc.replace(/[.?]/g, "\\$&")}`));
    expect(screen.getByRole("group", { name: "Playback" })).toBeInTheDocument();
  });

  it("shows a tick box per track, ticked when in the mix", () => {
    render(<Harness initial={{ ...clip, tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }] }} />);
    expect(screen.getByRole("checkbox", { name: "Game" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Microphone" })).not.toBeChecked();
  });

  it("shows no audio list for a clip without tracks", () => {
    render(<Harness initial={{ ...clip, tracks: [] }} />);
    expect(screen.queryByRole("group", { name: "Audio in this clip" })).not.toBeInTheDocument();
  });

  it("unticking Microphone calls setClipMix with the remaining track", async () => {
    vi.mocked(setClipMix).mockResolvedValue({
      ...clip,
      tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }],
    });
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    expect(setClipMix).toHaveBeenCalledWith(7, [1]);
    await vi.waitFor(() => expect(screen.getByRole("checkbox", { name: "Microphone" })).toBeEnabled());
    expect(screen.getByRole("checkbox", { name: "Microphone" })).not.toBeChecked();
  });

  it("marks the switches unavailable while the mix is updating, without taking focus away", async () => {
    const pending = deferred<Clip>();
    vi.mocked(setClipMix).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    render(<Harness />);
    const mic = screen.getByRole("checkbox", { name: "Microphone" });
    const game = screen.getByRole("checkbox", { name: "Game" });
    await user.click(mic);

    // Disabled elements lose keyboard focus; aria-disabled keeps it where the user is.
    expect(mic).toHaveFocus();
    expect(mic).toBeEnabled();
    expect(mic).toHaveAttribute("aria-disabled", "true");
    expect(game).toHaveAttribute("aria-disabled", "true");
    expect(mic).not.toBeChecked();
    expect(screen.getByText("Updating mix…")).toBeInTheDocument();

    // Activating a switch meanwhile does nothing: no second remix, no change shown.
    await user.click(game);
    await user.keyboard(" ");
    expect(setClipMix).toHaveBeenCalledTimes(1);
    expect(game).toBeChecked();
    expect(mic).not.toBeChecked();

    await act(async () => pending.resolve({ ...clip, tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }] }));
    expect(screen.queryByText("Updating mix…")).not.toBeInTheDocument();
    expect(game).toHaveAttribute("aria-disabled", "false");
    // The re-render with the updated clip does not pull focus back to the dialog.
    expect(game).toHaveFocus();
  });

  it("shows an error from setClipMix and reverts the tick", async () => {
    vi.mocked(setClipMix).mockRejectedValue({ kind: "ffmpeg", message: "remix failed" });
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("remix failed");
    expect(screen.getByRole("checkbox", { name: "Microphone" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Microphone" })).toBeEnabled();
  });

  it("releases the file while the mix is updating", async () => {
    const pending = deferred<Clip>();
    vi.mocked(setClipMix).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    render(<Harness />);
    setPaused(false);
    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    expect(video()).not.toHaveAttribute("src");
    expect(pause).toHaveBeenCalled();
    expect(load).toHaveBeenCalled();
    await act(async () => pending.resolve({ ...clip, tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }] }));
  });

  it("reloads the video at the same position after the mix changes", async () => {
    vi.mocked(setClipMix).mockResolvedValue({
      ...clip,
      tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }],
    });
    const user = userEvent.setup();
    render(<Harness />);
    const before = video().getAttribute("src");
    expect(before).toMatch(/\?v=1000-30000-0$/);
    video().currentTime = 12.5;
    setPaused(false);

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-1$/));

    video().currentTime = 0;
    fireEvent.loadedMetadata(video());
    expect(video().currentTime).toBe(12.5);
    expect(play).toHaveBeenCalled();
  });

  it("loads the rewritten file under a new URL after every mix change", async () => {
    // The asset protocol resolves the path and ignores the query, so `?v=` only defeats
    // the WebView's cache of the old file.
    vi.mocked(setClipMix)
      .mockResolvedValueOnce({ ...clip, tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }] })
      .mockResolvedValueOnce(clip);
    const user = userEvent.setup();
    render(<Harness />);
    const seen = [video().getAttribute("src")];

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-1$/));
    seen.push(video().getAttribute("src"));
    await vi.waitFor(() => expect(screen.getByRole("checkbox", { name: "Microphone" })).toBeEnabled());

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-2$/));
    seen.push(video().getAttribute("src"));

    expect(new Set(seen).size).toBe(3);
    for (const src of seen) expect(src?.split("?")[0]).toBe(videoSrc);
    expect(setClipMix).toHaveBeenNthCalledWith(1, 7, [1]);
    expect(setClipMix).toHaveBeenNthCalledWith(2, 7, [1, 2]);
  });

  it("never asks for an old file's URL once the clip's file was replaced", async () => {
    // A replacing export (or a remix) leaves new bytes at the same path; a freshly opened
    // Player starts its counter at 0 again, so the clip's own version must differ.
    const first = render(<Player clip={clip} onClose={() => {}} onChanged={() => {}} />);
    const old = video().getAttribute("src");
    first.unmount();
    render(<Player clip={{ ...clip, sizeBytes: 640, durationMs: 12_000 }} onClose={() => {}} onChanged={() => {}} />);
    expect(video().getAttribute("src")).toBe(`${videoSrc}?v=640-12000-0`);
    expect(video().getAttribute("src")).not.toBe(old);
  });

  it("restores the same source and position when the mix change fails", async () => {
    vi.mocked(setClipMix).mockRejectedValue({ kind: "ffmpeg", message: "remix failed" });
    const user = userEvent.setup();
    render(<Harness />);
    const before = video().getAttribute("src");
    video().currentTime = 7;
    setPaused(false);

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    await screen.findByRole("alert");
    expect(video().getAttribute("src")).toBe(before);
    expect(screen.getByRole("checkbox", { name: "Microphone" })).toBeChecked();

    video().currentTime = 0;
    fireEvent.loadedMetadata(video());
    expect(video().currentTime).toBe(7);
  });

  it("keeps a paused video paused after the reload", async () => {
    vi.mocked(setClipMix).mockResolvedValue({
      ...clip,
      tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }],
    });
    const user = userEvent.setup();
    render(<Harness />);
    video().currentTime = 3;
    setPaused(true);

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-1$/));
    pause.mockClear();
    fireEvent.loadedMetadata(video());
    expect(pause).toHaveBeenCalled();
    expect(play).not.toHaveBeenCalled();
    expect(video().currentTime).toBe(3);
  });

  it("keeps the video's box mounted and the same size through a mix change, with a pending note", async () => {
    const pending = deferred<Clip>();
    vi.mocked(setClipMix).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    render(<Harness />);
    const frame = screen.getByTestId("video-frame");
    const before = { className: frame.className, style: frame.getAttribute("style") };
    const videoBefore = video();

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    expect(screen.getByTestId("video-frame")).toBe(frame);
    expect(frame.className).toBe(before.className);
    expect(frame.getAttribute("style")).toBe(before.style);
    expect(frame).toBeVisible();
    expect(video()).toBe(videoBefore);
    expect(within(frame).getByRole("status")).toHaveTextContent("Updating mix…");
    // The toggled switch shows it is waiting; every switch stays where it was.
    expect(screen.getByRole("checkbox", { name: "Microphone" })).toHaveAttribute("aria-busy", "true");
    expect(screen.getByRole("checkbox", { name: "Game" })).toHaveAttribute("aria-busy", "false");

    await act(async () => pending.resolve({ ...clip, tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }] }));
    expect(screen.getByTestId("video-frame")).toBe(frame);
    expect(frame.getAttribute("style")).toBe(before.style);
    expect(screen.queryByText("Updating mix…")).not.toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Microphone" })).toHaveAttribute("aria-busy", "false");
  });

  describe("the held last frame", () => {
    // jsdom cannot draw: give the video a size and the canvas a context that accepts a frame.
    function drawable() {
      Object.defineProperty(video(), "videoWidth", { configurable: true, get: () => 1920 });
      Object.defineProperty(video(), "videoHeight", { configurable: true, get: () => 1080 });
      vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
        drawImage: vi.fn(),
      } as unknown as CanvasRenderingContext2D);
    }
    const hold = () => document.querySelector("canvas.ow-video-hold") as HTMLCanvasElement;
    const remixed = { ...clip, tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }] };

    afterEach(() => {
      vi.useRealTimers();
    });

    it("stays up for a remix that takes long, and goes once the new file has loaded", async () => {
      const pending = deferred<Clip>();
      vi.mocked(setClipMix).mockReturnValue(pending.promise);
      render(<Harness />);
      drawable();
      vi.useFakeTimers();
      fireEvent.click(screen.getByRole("checkbox", { name: "Microphone" }));
      expect(hold()).toBeVisible();

      // A long clip: the remix runs far longer than any fixed limit.
      act(() => vi.advanceTimersByTime(60_000));
      expect(hold()).toBeVisible();

      await act(async () => pending.resolve(remixed));
      expect(hold()).toBeVisible();
      fireEvent.loadedMetadata(video());
      fireEvent.loadedData(video());
      expect(hold()).not.toBeVisible();
    });

    it("keeps the frame's box and shows the error inside it when the remixed file fails to load", async () => {
      vi.mocked(setClipMix).mockResolvedValue(remixed);
      render(<Harness />);
      drawable();
      const frame = screen.getByTestId("video-frame");
      const style = frame.getAttribute("style");
      fireEvent.click(screen.getByRole("checkbox", { name: "Microphone" }));
      await vi.waitFor(() => expect(screen.queryByText("Updating mix…")).not.toBeInTheDocument());

      fireEvent.error(video());
      expect(frame).toBeVisible();
      expect(frame.getAttribute("style")).toBe(style);
      expect(within(frame).getByRole("alert")).toHaveTextContent("This clip could not be played");
      expect(hold()).toBeVisible();
    });
  });

  it("keeps the box at the clip's own shape once the video reported it", async () => {
    vi.mocked(setClipMix).mockResolvedValue(clip);
    const user = userEvent.setup();
    render(<Harness />);
    Object.defineProperty(video(), "videoWidth", { configurable: true, get: () => 2560 });
    Object.defineProperty(video(), "videoHeight", { configurable: true, get: () => 1080 });
    fireEvent.loadedMetadata(video());
    const frame = screen.getByTestId("video-frame");
    expect(frame.style.getPropertyValue("--ratio")).toBe(String(2560 / 1080));
    // The source goes away for the remix; the shape stays.
    Object.defineProperty(video(), "videoWidth", { configurable: true, get: () => 0 });
    Object.defineProperty(video(), "videoHeight", { configurable: true, get: () => 0 });
    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    expect(frame.style.getPropertyValue("--ratio")).toBe(String(2560 / 1080));
  });

  it("labels a failed mix change as such even while the delete confirmation is open", async () => {
    vi.mocked(setClipMix).mockRejectedValue({ kind: "ffmpeg", message: "remix failed" });
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("button", { name: "Delete" }));
    expect(screen.getByRole("group", { name: "Confirm delete" })).toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not change the audio: remix failed");
  });

  it("labels a failed delete as a delete error", async () => {
    vi.mocked(deleteClip).mockReset().mockRejectedValue({ kind: "io", message: "file is in use" });
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("button", { name: "Delete" }));
    await user.click(within(screen.getByRole("group", { name: "Confirm delete" })).getByRole("button", { name: "Delete" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not delete the clip: file is in use");
  });

  it("shows the clip in its folder", async () => {
    vi.mocked(revealClip).mockReset().mockResolvedValue(undefined);
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("button", { name: "Show in folder" }));
    expect(revealClip).toHaveBeenCalledWith(7);
  });

  it("closes on Escape and on the close button", async () => {
    const onClose = vi.fn();
    const user = userEvent.setup();
    render(<Harness onClose={onClose} />);
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  describe("clicking empty space", () => {
    const dialog = () => screen.getByRole("dialog");
    const stage = () => document.querySelector(".ow-player-stage") as HTMLElement;

    it("closes on a plain click on the background around the video and panels", async () => {
      const onClose = vi.fn();
      const user = userEvent.setup();
      render(<Harness onClose={onClose} />);
      await user.click(dialog());
      expect(onClose).toHaveBeenCalledTimes(1);
      await user.click(stage());
      expect(onClose).toHaveBeenCalledTimes(2);
    });

    it("does not close on the video, the panels, the title or a right click", async () => {
      const onClose = vi.fn();
      const user = userEvent.setup();
      render(<Harness onClose={onClose} />);
      await user.click(video());
      await user.click(screen.getByTestId("video-frame"));
      await user.click(screen.getByRole("complementary", { name: "Clip details" }));
      await user.click(screen.getByRole("heading", { name: clip.name }));
      await user.click(document.querySelector(".ow-player-head") as HTMLElement);
      await user.pointer({ keys: "[MouseRight]", target: dialog() });
      await user.keyboard("{Control>}");
      await user.click(dialog());
      await user.keyboard("{/Control}");
      expect(onClose).not.toHaveBeenCalled();
    });

    it("does not close when a press starts elsewhere and ends on empty space", async () => {
      const onClose = vi.fn();
      const user = userEvent.setup();
      render(<Harness onClose={onClose} />);
      // A drag from the video (e.g. its scrubber) or a text selection ending outside.
      await user.pointer([
        { keys: "[MouseLeft>]", target: video() },
        { target: dialog() },
        { keys: "[/MouseLeft]", target: dialog() },
      ]);
      await user.pointer([
        { keys: "[MouseLeft>]", target: screen.getByRole("heading", { name: clip.name }) },
        { target: stage() },
        { keys: "[/MouseLeft]", target: stage() },
      ]);
      // And the reverse: starting on empty space and ending on a panel.
      await user.pointer([
        { keys: "[MouseLeft>]", target: dialog() },
        { target: screen.getByRole("complementary", { name: "Clip details" }) },
        { keys: "[/MouseLeft]", target: screen.getByRole("complementary", { name: "Clip details" }) },
      ]);
      expect(onClose).not.toHaveBeenCalled();
    });

    it("first dismisses an open delete confirmation", async () => {
      const onClose = vi.fn();
      const user = userEvent.setup();
      render(<Harness onClose={onClose} />);
      await user.click(screen.getByRole("button", { name: "Delete" }));
      expect(screen.getByRole("group", { name: "Confirm delete" })).toBeInTheDocument();
      await user.click(dialog());
      expect(screen.queryByRole("group", { name: "Confirm delete" })).toBeNull();
      expect(onClose).not.toHaveBeenCalled();
      await user.click(dialog());
      expect(onClose).toHaveBeenCalledTimes(1);
    });

    it("does not close while a context menu is open", async () => {
      const onClose = vi.fn();
      const user = userEvent.setup();
      render(<Harness onClose={onClose} />);
      const menu = document.createElement("div");
      menu.setAttribute("role", "menu");
      document.body.append(menu);
      try {
        await user.click(dialog());
        expect(onClose).not.toHaveBeenCalled();
      } finally {
        menu.remove();
      }
    });
  });
  describe("its own control bar", () => {
    const playback = () => screen.getByRole("group", { name: "Playback" });

    it("plays and pauses from its button, following the video", async () => {
      const user = userEvent.setup();
      render(<Harness />);
      setPaused(true);
      await user.click(within(playback()).getByRole("button", { name: "Play" }));
      expect(play).toHaveBeenCalledTimes(1);
      setPaused(false);
      fireEvent.play(video());
      await user.click(within(playback()).getByRole("button", { name: "Pause" }));
      expect(pause).toHaveBeenCalledTimes(1);
      setPaused(true);
      fireEvent.pause(video());
      expect(within(playback()).getByRole("button", { name: "Play" })).toBeInTheDocument();
    });

    it("toggles play by a click on the video and by Space, but not Space on a control", async () => {
      const user = userEvent.setup();
      render(<Harness />);
      setPaused(true);
      await user.click(video());
      expect(play).toHaveBeenCalledTimes(1);
      setPaused(false);
      await user.click(video());
      expect(pause).toHaveBeenCalledTimes(1);

      setPaused(true);
      screen.getByRole("dialog").focus();
      await user.keyboard(" ");
      expect(play).toHaveBeenCalledTimes(2);

      // Space on a slider (a trim handle, the position) belongs to the slider.
      screen.getByRole("slider", { name: "Trim start" }).focus();
      await user.keyboard(" ");
      screen.getByRole("slider", { name: "Position" }).focus();
      await user.keyboard(" ");
      expect(play).toHaveBeenCalledTimes(2);

      // Space on a track switch toggles the switch only.
      vi.mocked(setClipMix).mockReturnValue(new Promise(() => {}));
      screen.getByRole("checkbox", { name: "Game" }).focus();
      await user.keyboard(" ");
      expect(play).toHaveBeenCalledTimes(2);
    });

    it("shows the time and the length", () => {
      render(<Harness />);
      const time = screen.getByTestId("player-time");
      expect(time).toHaveTextContent("0:00 / 0:30");
      video().currentTime = 3.6;
      fireEvent.timeUpdate(video());
      expect(time).toHaveTextContent("0:03 / 0:30");
      Object.defineProperty(video(), "duration", { configurable: true, get: () => 31.5 });
      fireEvent.durationChange(video());
      expect(time).toHaveTextContent("0:03 / 0:31");
    });

    it("sets the volume and mutes", async () => {
      const user = userEvent.setup();
      render(<Harness />);
      const volume = screen.getByRole("slider", { name: "Volume" });
      fireEvent.change(volume, { target: { value: "0.4" } });
      expect(video().volume).toBeCloseTo(0.4);
      await user.click(screen.getByRole("button", { name: "Mute" }));
      expect(video().muted).toBe(true);
      fireEvent.volumeChange(video());
      await user.click(screen.getByRole("button", { name: "Unmute" }));
      expect(video().muted).toBe(false);
      // Turning the volume up unmutes, as a player does.
      video().muted = true;
      fireEvent.volumeChange(video());
      fireEvent.change(volume, { target: { value: "0.7" } });
      expect(video().muted).toBe(false);
    });

    it("goes full screen with the bar, and Escape leaves full screen before it closes the player", async () => {
      const request = vi.fn().mockResolvedValue(undefined);
      const exit = vi.fn().mockResolvedValue(undefined);
      Object.defineProperty(HTMLElement.prototype, "requestFullscreen", { configurable: true, value: request });
      Object.defineProperty(document, "exitFullscreen", { configurable: true, value: exit });
      let full: Element | null = null;
      Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => full });
      const onClose = vi.fn();
      const user = userEvent.setup();
      try {
        render(<Harness onClose={onClose} />);
        await user.click(screen.getByRole("button", { name: "Full screen" }));
        expect(request).toHaveBeenCalledTimes(1);
        const screenBox = request.mock.contexts[0] as HTMLElement;
        expect(screenBox).toContainElement(video());
        expect(screenBox).toContainElement(playback());

        full = screenBox;
        fireEvent(document, new Event("fullscreenchange"));
        await user.keyboard("{Escape}");
        expect(exit).toHaveBeenCalledTimes(1);
        expect(onClose).not.toHaveBeenCalled();
        await user.click(screen.getByRole("button", { name: "Exit full screen" }));
        expect(exit).toHaveBeenCalledTimes(2);

        full = null;
        fireEvent(document, new Event("fullscreenchange"));
        // A double click on the video also goes full screen.
        await user.dblClick(video());
        expect(request).toHaveBeenCalledTimes(2);
      } finally {
        delete (HTMLElement.prototype as { requestFullscreen?: unknown }).requestFullscreen;
        delete (document as { exitFullscreen?: unknown }).exitFullscreen;
        delete (document as { fullscreenElement?: unknown }).fullscreenElement;
      }
    });

    it("pauses when the window is hidden to the tray", () => {
      render(<Harness />);
      setPaused(false);
      act(() => setWindowShown(false));
      expect(pause).toHaveBeenCalled();
    });
  });

  describe("the timeline", () => {
    // 30 s over 300 px: 10 px per second.
    function measure() {
      const track = screen.getByTestId("player-timeline");
      vi.spyOn(track, "getBoundingClientRect").mockReturnValue({ left: 0, width: 300, top: 0, height: 20, right: 300, bottom: 20, x: 0, y: 0, toJSON: () => ({}) });
      return track;
    }
    const startHandle = () => screen.getByRole("slider", { name: "Trim start" });
    const endHandle = () => screen.getByRole("slider", { name: "Trim end" });
    const trimButton = () => screen.queryByRole("button", { name: /^Trim to / });

    it("seeks where it is clicked and can be scrubbed", () => {
      render(<Harness />);
      const track = measure();
      fireEvent.pointerDown(track, { button: 0, clientX: 125, pointerId: 1 });
      expect(video().currentTime).toBeCloseTo(12.5);
      fireEvent.pointerMove(track, { buttons: 1, clientX: 200, pointerId: 1 });
      expect(video().currentTime).toBeCloseTo(20);
      fireEvent.pointerUp(track, { clientX: 200, pointerId: 1 });
      fireEvent.pointerMove(track, { buttons: 0, clientX: 50, pointerId: 1 });
      expect(video().currentTime).toBeCloseTo(20);
    });

    it("has a position slider that the keyboard moves 5 s at a time", async () => {
      const user = userEvent.setup();
      render(<Harness />);
      const position = screen.getByRole("slider", { name: "Position" });
      video().currentTime = 10;
      fireEvent.timeUpdate(video());
      expect(position).toHaveAttribute("aria-valuetext", "0:10 of 0:30");
      position.focus();
      await user.keyboard("{ArrowRight}");
      expect(video().currentTime).toBeCloseTo(15);
      await user.keyboard("{ArrowLeft}{ArrowLeft}{ArrowLeft}{ArrowLeft}");
      expect(video().currentTime).toBe(0);
      await user.keyboard("{End}");
      expect(video().currentTime).toBeCloseTo(30);
    });

    it("has two labelled handles at the ends of the clip", () => {
      render(<Harness />);
      expect(startHandle()).toHaveAttribute("aria-valuemin", "0");
      expect(startHandle()).toHaveAttribute("aria-valuenow", "0");
      expect(startHandle()).toHaveAttribute("aria-valuetext", "0:00.00");
      expect(endHandle()).toHaveAttribute("aria-valuenow", "30");
      expect(endHandle()).toHaveAttribute("aria-valuemax", "30");
      expect(endHandle()).toHaveAttribute("aria-valuetext", "0:30.00");
      expect(startHandle()).toHaveAttribute("tabindex", "0");
      expect(trimButton()).toBeNull();
    });

    it("moves a handle by keyboard 0.1 s, or 1 s with Shift, and shows its frame", async () => {
      const user = userEvent.setup();
      render(<Harness />);
      startHandle().focus();
      await user.keyboard("{ArrowRight}");
      expect(startHandle()).toHaveAttribute("aria-valuenow", "0.1");
      expect(video().currentTime).toBeCloseTo(0.1);
      await user.keyboard("{Shift>}{ArrowRight}{ArrowRight}{/Shift}");
      expect(startHandle()).toHaveAttribute("aria-valuenow", "2.1");
      expect(video().currentTime).toBeCloseTo(2.1);
      endHandle().focus();
      await user.keyboard("{Shift>}{ArrowLeft}{/Shift}");
      expect(endHandle()).toHaveAttribute("aria-valuenow", "29");
      expect(video().currentTime).toBeCloseTo(29);
      await user.keyboard("{Home}");
      // The end stops 1 s after the start.
      expect(endHandle()).toHaveAttribute("aria-valuenow", "3.1");
      expect(startHandle()).toHaveAttribute("aria-valuemax", "2.1");
    });

    it("drags a handle, showing its frame, within the clip and the minimum span", () => {
      render(<Harness />);
      measure();
      const end = endHandle();
      fireEvent.pointerDown(end, { button: 0, clientX: 300, pointerId: 4 });
      fireEvent.pointerMove(end, { buttons: 1, clientX: 180, pointerId: 4 });
      expect(end).toHaveAttribute("aria-valuenow", "18");
      expect(video().currentTime).toBeCloseTo(18);
      fireEvent.pointerMove(end, { buttons: 1, clientX: 450, pointerId: 4 });
      expect(end).toHaveAttribute("aria-valuenow", "30");
      fireEvent.pointerMove(end, { buttons: 1, clientX: 120, pointerId: 4 });
      fireEvent.pointerUp(end, { clientX: 120, pointerId: 4 });
      expect(end).toHaveAttribute("aria-valuenow", "12");

      const start = startHandle();
      fireEvent.pointerDown(start, { button: 0, clientX: 0, pointerId: 5 });
      fireEvent.pointerMove(start, { buttons: 1, clientX: 290, pointerId: 5 });
      fireEvent.pointerUp(start, { clientX: 290, pointerId: 5 });
      expect(start).toHaveAttribute("aria-valuenow", "11");
      expect(trimButton()).toHaveTextContent("Trim to 0:01");
    });

    it("puts a dragged handle back on Escape", () => {
      const onClose = vi.fn();
      render(<Harness onClose={onClose} />);
      measure();
      fireEvent.pointerDown(startHandle(), { button: 0, clientX: 0, pointerId: 6 });
      fireEvent.pointerMove(startHandle(), { buttons: 1, clientX: 80, pointerId: 6 });
      expect(startHandle()).toHaveAttribute("aria-valuenow", "8");
      fireEvent.keyDown(startHandle(), { key: "Escape" });
      expect(startHandle()).toHaveAttribute("aria-valuenow", "0");
      expect(onClose).not.toHaveBeenCalled();
    });

    it("offers Trim with the selected length and Reset once a handle moved, and hides them again", async () => {
      const user = userEvent.setup();
      render(<Harness />);
      startHandle().focus();
      await user.keyboard("{Shift>}{ArrowRight}{ArrowRight}{ArrowRight}{/Shift}");
      expect(trimButton()).toHaveTextContent("Trim to 0:27");
      endHandle().focus();
      await user.keyboard("{Shift>}{ArrowLeft}{/Shift}");
      expect(trimButton()).toHaveTextContent("Trim to 0:26");
      await user.click(screen.getByRole("button", { name: "Reset the trim" }));
      expect(trimButton()).toBeNull();
      expect(startHandle()).toHaveAttribute("aria-valuenow", "0");
      expect(endHandle()).toHaveAttribute("aria-valuenow", "30");
      // A handle moved back to its end: nothing to trim.
      startHandle().focus();
      await user.keyboard("{ArrowRight}");
      expect(trimButton()).not.toBeNull();
      await user.keyboard("{ArrowLeft}");
      expect(trimButton()).toBeNull();
    });

    it("plays from the start handle and stops at the end handle once they moved", async () => {
      const user = userEvent.setup();
      render(<Harness />);
      startHandle().focus();
      await user.keyboard("{Shift>}{ArrowRight}{ArrowRight}{ArrowRight}{ArrowRight}{/Shift}");
      endHandle().focus();
      await user.keyboard("{End}{Shift>}" + "{ArrowLeft}".repeat(20) + "{/Shift}");
      expect(endHandle()).toHaveAttribute("aria-valuenow", "10");
      video().currentTime = 25;
      setPaused(true);
      await user.click(screen.getByRole("button", { name: "Play" }));
      expect(video().currentTime).toBe(4);
      expect(play).toHaveBeenCalled();

      setPaused(false);
      fireEvent.play(video());
      video().currentTime = 10.02;
      fireEvent.timeUpdate(video());
      expect(pause).toHaveBeenCalled();
      expect(video().currentTime).toBe(10);

      // Inside the selection play goes on from where it is.
      setPaused(true);
      fireEvent.pause(video());
      video().currentTime = 6;
      play.mockClear();
      await user.click(screen.getByRole("button", { name: "Play" }));
      expect(video().currentTime).toBe(6);
      expect(play).toHaveBeenCalledTimes(1);
    });
  });

  describe("trimming", () => {
    const trimButton = () => screen.getByRole("button", { name: /^Trim to / });
    const trimmed: Clip = { ...clip, durationMs: 12_400, sizeBytes: 400, thumbnailPath: "D:\\thumbs\\new.jpg" };

    async function selectFourToSixteen(user: ReturnType<typeof userEvent.setup>) {
      screen.getByRole("slider", { name: "Trim start" }).focus();
      await user.keyboard("{Shift>}{ArrowRight}{ArrowRight}{ArrowRight}{ArrowRight}{/Shift}");
      screen.getByRole("slider", { name: "Trim end" }).focus();
      await user.keyboard("{Shift>}" + "{ArrowLeft}".repeat(14) + "{/Shift}");
    }

    beforeEach(() => {
      vi.mocked(trimClip).mockReset();
      vi.mocked(editorHasDraft).mockReset().mockResolvedValue(false);
    });

    it("trims to the selection without asking when there is no draft, then shows the shorter clip", async () => {
      const pending = deferred<Clip>();
      vi.mocked(trimClip).mockReturnValue(pending.promise);
      const user = userEvent.setup();
      render(<Harness />);
      await selectFourToSixteen(user);
      expect(trimButton()).toHaveTextContent("Trim to 0:12");
      await user.click(trimButton());

      expect(trimClip).toHaveBeenCalledWith(7, 4000, 16_000);
      expect(screen.queryByRole("group", { name: "Confirm trim" })).toBeNull();
      // Busy: the file is let go, everything that would touch it waits.
      expect(within(screen.getByTestId("video-frame")).getByRole("status")).toHaveTextContent("Trimming…");
      expect(video()).not.toHaveAttribute("src");
      for (const name of ["Game", "Microphone"]) {
        expect(screen.getByRole("checkbox", { name })).toHaveAttribute("aria-disabled", "true");
      }
      expect(screen.getByRole("button", { name: "Edit" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "Show in folder" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "Delete" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "Play" })).toBeDisabled();
      expect(trimButton()).toHaveAttribute("aria-disabled", "true");
      expect(screen.getByRole("slider", { name: "Trim start" })).toHaveAttribute("aria-disabled", "true");
      // A second press does nothing.
      await user.click(trimButton());
      expect(trimClip).toHaveBeenCalledTimes(1);
      // Track switches do nothing meanwhile.
      await user.click(screen.getByRole("checkbox", { name: "Game" }));
      expect(setClipMix).not.toHaveBeenCalled();

      await act(async () => pending.resolve(trimmed));
      expect(screen.queryByText("Trimming…")).not.toBeInTheDocument();
      expect(video().getAttribute("src")).toBe(`${videoSrc}?v=400-12400-1`);
      // The same clip, shorter, handles back at the ends.
      expect(screen.queryByRole("button", { name: /^Trim to / })).toBeNull();
      expect(screen.getByRole("slider", { name: "Trim end" })).toHaveAttribute("aria-valuenow", "12.4");
      expect(screen.getByTestId("player-time")).toHaveTextContent("/ 0:12");
      expect(screen.getByText("0:12", { selector: "dd" })).toBeInTheDocument();
      expect(screen.getByText("Trimmed. The clip is now 0:12 long.")).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Show in folder" })).toBeEnabled();
    });

    it("loads the trimmed file from its start", async () => {
      vi.mocked(trimClip).mockResolvedValue(trimmed);
      const user = userEvent.setup();
      render(<Harness />);
      await selectFourToSixteen(user);
      video().currentTime = 9;
      setPaused(true);
      await user.click(trimButton());
      await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/-1$/));
      fireEvent.loadedMetadata(video());
      expect(video().currentTime).toBe(0);
    });

    it("asks once when the clip has an Editor draft, and trims only on confirm", async () => {
      vi.mocked(editorHasDraft).mockResolvedValue(true);
      vi.mocked(trimClip).mockResolvedValue(trimmed);
      const user = userEvent.setup();
      render(<Harness notice="Your edit is kept as a draft; Edit picks it up again." />);
      await selectFourToSixteen(user);
      await user.click(trimButton());
      expect(editorHasDraft).toHaveBeenCalledWith(7);
      const confirm = await screen.findByRole("group", { name: "Confirm trim" });
      expect(confirm).toHaveTextContent("This clip has unfinished edits in the Editor. Trimming discards them.");
      expect(trimClip).not.toHaveBeenCalled();

      await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
      expect(screen.queryByRole("group", { name: "Confirm trim" })).toBeNull();
      expect(trimClip).not.toHaveBeenCalled();

      await user.click(trimButton());
      await user.click(within(await screen.findByRole("group", { name: "Confirm trim" })).getByRole("button", { name: "Trim" }));
      expect(trimClip).toHaveBeenCalledTimes(1);
      expect(trimClip).toHaveBeenCalledWith(7, 4000, 16_000);
      // The draft is gone: its note goes too.
      await vi.waitFor(() => expect(screen.queryByText(/kept as a draft/)).not.toBeInTheDocument());
    });

    it("shows a failed trim and keeps the clip, its position and the handles", async () => {
      vi.mocked(trimClip).mockRejectedValue({ kind: "invalidInput", message: "[trim-busy] The library is busy." });
      const user = userEvent.setup();
      render(<Harness />);
      const before = video().getAttribute("src");
      await selectFourToSixteen(user);
      video().currentTime = 7;
      setPaused(true);
      await user.click(trimButton());
      expect(await screen.findByRole("alert")).toHaveTextContent("Could not trim the clip: The library is busy.");
      expect(video().getAttribute("src")).toBe(before);
      expect(trimButton()).toHaveTextContent("Trim to 0:12");
      expect(trimButton()).not.toHaveAttribute("aria-disabled", "true");
      video().currentTime = 0;
      fireEvent.loadedMetadata(video());
      expect(video().currentTime).toBe(7);
    });

    it("keeps the audio switches still while the draft question is open", async () => {
      vi.mocked(editorHasDraft).mockResolvedValue(true);
      const user = userEvent.setup();
      render(<Harness />);
      await selectFourToSixteen(user);
      await user.click(trimButton());
      await screen.findByRole("group", { name: "Confirm trim" });
      for (const name of ["Game", "Microphone"]) {
        expect(screen.getByRole("checkbox", { name })).toHaveAttribute("aria-disabled", "true");
      }
      await user.click(screen.getByRole("checkbox", { name: "Game" }));
      expect(setClipMix).not.toHaveBeenCalled();
    });

    it("trims the handles as they are when the draft check answers, not as they were when Trim was pressed", async () => {
      const draft = deferred<boolean>();
      vi.mocked(editorHasDraft).mockReturnValue(draft.promise);
      vi.mocked(trimClip).mockResolvedValue(trimmed);
      const user = userEvent.setup();
      render(<Harness />);
      await selectFourToSixteen(user);
      await user.click(trimButton());
      // The end handle moves while the check runs.
      screen.getByRole("slider", { name: "Trim end" }).focus();
      await user.keyboard("{Shift>}{ArrowLeft}{/Shift}");
      await act(async () => draft.resolve(false));
      expect(trimClip).toHaveBeenCalledWith(7, 4000, 15_000);
    });

    it("moves the focus into the draft question, and Escape closes the question, not the player", async () => {
      vi.mocked(editorHasDraft).mockResolvedValue(true);
      const onClose = vi.fn();
      const user = userEvent.setup();
      render(<Harness onClose={onClose} />);
      await selectFourToSixteen(user);
      await user.click(trimButton());
      const confirm = await screen.findByRole("group", { name: "Confirm trim" });
      expect(within(confirm).getByRole("button", { name: "Cancel" })).toHaveFocus();
      await user.keyboard("{Escape}");
      expect(screen.queryByRole("group", { name: "Confirm trim" })).toBeNull();
      expect(onClose).not.toHaveBeenCalled();
      expect(trimClip).not.toHaveBeenCalled();
      expect(trimButton()).toHaveFocus();
      await user.keyboard("{Escape}");
      expect(onClose).toHaveBeenCalledTimes(1);
    });

    it("shows a trim whose library update failed as trimmed, with the file reloaded", async () => {
      vi.mocked(trimClip).mockRejectedValue({
        kind: "io",
        message:
          "[trim-library] The clip was trimmed, but Overworld could not update it in the library, so its length and size there are the old ones (database is locked)",
      });
      const user = userEvent.setup();
      render(<Harness />);
      await selectFourToSixteen(user);
      await user.click(trimButton());
      const alert = await screen.findByRole("alert");
      expect(alert).toHaveTextContent(/^The clip was trimmed, but Overworld could not update it in the library/);
      expect(alert).not.toHaveTextContent("Could not trim");
      // The file changed: it is loaded again, from its start, with the handles at the ends.
      expect(video().getAttribute("src")).toMatch(/-1$/);
      expect(screen.queryByRole("button", { name: /^Trim to / })).toBeNull();
    });

    it("says so when an audio change started during the draft check, instead of dropping the press", async () => {
      const draft = deferred<boolean>();
      vi.mocked(editorHasDraft).mockReturnValue(draft.promise);
      vi.mocked(setClipMix).mockReturnValue(new Promise(() => {}));
      const user = userEvent.setup();
      render(<Harness />);
      await selectFourToSixteen(user);
      await user.click(trimButton());
      // An audio switch is pressed while the check runs.
      await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
      await act(async () => draft.resolve(false));
      expect(trimClip).not.toHaveBeenCalled();
      expect(screen.getByRole("alert")).toHaveTextContent(
        "Could not trim the clip: an audio change started first. Press Trim again when it has finished.",
      );
    });

    it("cannot trim while the mix is being updated", async () => {
      vi.mocked(setClipMix).mockReturnValue(new Promise(() => {}));
      const user = userEvent.setup();
      render(<Harness />);
      await selectFourToSixteen(user);
      await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
      expect(trimButton()).toHaveAttribute("aria-disabled", "true");
      await user.click(trimButton());
      expect(editorHasDraft).not.toHaveBeenCalled();
      expect(trimClip).not.toHaveBeenCalled();
    });
  });
});

describe("Player for a clip imported from Medal", () => {
  const imported: Clip = { ...clip, origin: "medal" };

  it("shows the mark and hides the audio switches and Edit; quick trim stays", () => {
    render(<Harness initial={imported} />);
    expect(screen.getByText("Imported from Medal")).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Audio in this clip" })).not.toBeInTheDocument();
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Show in folder" })).toBeInTheDocument();
  });

  it("an Overworld clip has no mark and keeps Edit", () => {
    render(<Harness />);
    expect(screen.queryByText("Imported from Medal")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Edit" })).toBeInTheDocument();
  });
});

describe("Player loudness", () => {
  const loudness = (phase: ClipLoudnessEvent["phase"], message: string | null = null) =>
    act(() => receiveLoudnessEvent({ clipId: 7, phase, message, asked: true }));
  const facts = () => screen.getByRole("region", { name: "Details" });

  beforeEach(() => {
    vi.mocked(normaliseClip).mockReset().mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
  });
  afterEach(() => {
    loudness("dropped");
    vi.restoreAllMocks();
  });

  it("shows a normalised clip's loudness before and after, with no button", () => {
    render(<Harness initial={{ ...clip, loudness: { beforeLufs: -31.2, afterLufs: -23 } }} />);
    expect(within(facts()).getByText("−31.2 LUFS → −23.0 LUFS")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Normalise" })).not.toBeInTheDocument();
  });

  it("normalises on request: lets go of the file, waits for the job, then plays the new file", async () => {
    const user = userEvent.setup();
    render(<Harness />);
    expect(within(facts()).getByText("Not normalised")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Normalise" }));
    expect(normaliseClip).toHaveBeenCalledWith(7, true);
    expect(video()).not.toHaveAttribute("src");
    expect(screen.getByText("Normalising loudness…")).toBeInTheDocument();
    // Other rewrites wait meanwhile.
    expect(screen.getByRole("button", { name: "Edit" })).toBeDisabled();
    loudness("queued");
    loudness("running");
    expect(video()).not.toHaveAttribute("src");
    loudness("done");
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-1$/));
    expect(screen.queryByText("Normalising loudness…")).not.toBeInTheDocument();
  });

  it("says why when normalising failed, and plays the clip as it was", async () => {
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("button", { name: "Normalise" }));
    loudness("failed", "[normalise-check] The result was not as expected; the clip was not changed.");
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Could not normalise the loudness: The result was not as expected; the clip was not changed.",
    );
    expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-0$/);
  });

  it("ends the wait when the clip is in use elsewhere: plays it again, unlocks the controls and says why", async () => {
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("button", { name: "Normalise" }));
    loudness("queued");
    loudness("running");
    loudness("queued", "This clip is in use; it will be normalised later.");
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-0$/));
    expect(screen.queryByText("Normalising loudness…")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Edit" })).toBeEnabled();
    expect(screen.getByText("This clip is in use; it will be normalised later.")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("says why when the job was given up (e.g. no room on the drive)", async () => {
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("button", { name: "Normalise" }));
    const why = "There is not enough free space on the clip's drive to normalise it: it needs 2.3 GB free, 1.0 GB is.";
    loudness("dropped", why);
    expect(await screen.findByText(why)).toBeInTheDocument();
    expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-0$/);
    expect(screen.getByRole("button", { name: "Edit" })).toBeEnabled();
  });

  it("stops waiting when no answer comes, and plays the clip again", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
      render(<Harness />);
      await user.click(screen.getByRole("button", { name: "Normalise" }));
      expect(screen.getByText("Normalising loudness…")).toBeInTheDocument();
      await act(async () => {
        vi.advanceTimersByTime(NORMALISE_WAIT_MS);
      });
      await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1000-30000-0$/));
      expect(screen.queryByText("Normalising loudness…")).not.toBeInTheDocument();
      expect(screen.getByText(/taking longer than expected/)).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Edit" })).toBeEnabled();
      // The player has the file again: the backend is told, so the job waits for it to close
      // instead of counting on the release (N3).
      expect(setOpenClip).toHaveBeenLastCalledWith(7);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does nothing when its wait ends after it was closed or replaced by another clip's Player (F3)", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
      // Closed during the wait.
      const closed = render(<Harness />);
      await user.click(screen.getByRole("button", { name: "Normalise" }));
      closed.unmount();
      // Replaced during the wait (the Library keys the Player on the clip).
      const props = { onClose: () => {}, onChanged: () => {}, onEdit: () => {} };
      const other = { ...clip, id: 8, name: "Other" };
      const replaced = render(<Player key={7} clip={clip} {...props} />);
      await user.click(screen.getByRole("button", { name: "Normalise" }));
      replaced.rerender(<Player key={8} clip={other} {...props} />);
      vi.mocked(setOpenClip).mockClear();
      await act(async () => {
        vi.advanceTimersByTime(NORMALISE_WAIT_MS);
      });
      await act(async () => {});
      // The backend's open clip stays what the Library said (no take-back for clip 7).
      expect(setOpenClip).not.toHaveBeenCalled();
      expect(screen.queryByText(/taking longer than expected/)).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows a clip queued in the background as waiting, and still lets the user start it now", async () => {
    render(<Harness />);
    loudness("queued");
    expect(within(facts()).getByText("Waiting to normalise")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Normalise" })).toBeEnabled();
  });

  it("offers nothing for a clip without sound", () => {
    render(<Harness initial={{ ...clip, tracks: [] }} />);
    expect(within(facts()).queryByText("Loudness")).not.toBeInTheDocument();
    render(<Harness initial={{ ...clip, tracks: [], loudness: { beforeLufs: null, afterLufs: null } }} />);
    expect(screen.getByText("No sound")).toBeInTheDocument();
  });
});
