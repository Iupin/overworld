import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import type { Clip } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));
vi.mock("../api", () => ({ setClipMix: vi.fn(), deleteClip: vi.fn(), revealClip: vi.fn() }));

import { deleteClip, revealClip, setClipMix } from "../api";
import Player from "./Player";

const clip: Clip = {
  id: 7,
  path: "D:\\Clips\\Hades\\Hades 2026-12-12 20-15-00.mp4",
  gameId: "steam:1145360",
  gameName: "Hades",
  name: "Hades 2026-12-12 20-15-00",
  createdAt: 1_765_570_500,
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: null,
  tags: [],
  tracks: [
    { index: 1, label: "Game", inMix: true },
    { index: 2, label: "Microphone", inMix: true },
  ],
};

const videoSrc = `http://asset.localhost/${encodeURIComponent(clip.path)}`;

// Holds the clip as Library does, so the Player sees the clip returned by setClipMix.
function Harness({ initial = clip, onClose = () => {} }: { initial?: Clip; onClose?: () => void }) {
  const [current, setCurrent] = useState(initial);
  return <Player clip={current} onClose={onClose} onChanged={setCurrent} />;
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

  it("plays the clip with controls and autoplay", () => {
    render(<Harness />);
    expect(video()).toHaveAttribute("controls");
    expect(video().autoplay).toBe(true);
    expect(video().getAttribute("src")).toMatch(new RegExp(`^${videoSrc.replace(/[.?]/g, "\\$&")}`));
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
});
