import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import type { Clip } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));
vi.mock("../api", () => ({ setClipMix: vi.fn() }));

import { setClipMix } from "../api";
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

  it("disables the boxes and says so while the mix is updating", async () => {
    const pending = deferred<Clip>();
    vi.mocked(setClipMix).mockReturnValue(pending.promise);
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));

    expect(screen.getByRole("checkbox", { name: "Game" })).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: "Microphone" })).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: "Microphone" })).not.toBeChecked();
    expect(screen.getByText("Updating audio…")).toBeInTheDocument();

    await act(async () => pending.resolve({ ...clip, tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }] }));
    expect(screen.queryByText("Updating audio…")).not.toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Game" })).toBeEnabled();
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
    expect(before).toMatch(/\?v=0$/);
    video().currentTime = 12.5;
    setPaused(false);

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1$/));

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
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1$/));
    seen.push(video().getAttribute("src"));
    await vi.waitFor(() => expect(screen.getByRole("checkbox", { name: "Microphone" })).toBeEnabled());

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=2$/));
    seen.push(video().getAttribute("src"));

    expect(new Set(seen).size).toBe(3);
    for (const src of seen) expect(src?.split("?")[0]).toBe(videoSrc);
    expect(setClipMix).toHaveBeenNthCalledWith(1, 7, [1]);
    expect(setClipMix).toHaveBeenNthCalledWith(2, 7, [1, 2]);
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
    await vi.waitFor(() => expect(video().getAttribute("src")).toMatch(/\?v=1$/));
    pause.mockClear();
    fireEvent.loadedMetadata(video());
    expect(pause).toHaveBeenCalled();
    expect(play).not.toHaveBeenCalled();
    expect(video().currentTime).toBe(3);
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
});
