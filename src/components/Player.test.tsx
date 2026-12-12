import { beforeEach, describe, expect, it, vi } from "vitest";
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

describe("Player", () => {
  beforeEach(() => {
    vi.mocked(setClipMix).mockReset();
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

  it("reloads the video at the same position after the mix changes", async () => {
    vi.mocked(setClipMix).mockResolvedValue({
      ...clip,
      tracks: [clip.tracks[0], { ...clip.tracks[1], inMix: false }],
    });
    const user = userEvent.setup();
    render(<Harness />);
    const before = video().getAttribute("src");
    video().currentTime = 12.5;

    await user.click(screen.getByRole("checkbox", { name: "Microphone" }));
    await vi.waitFor(() => expect(video().getAttribute("src")).not.toBe(before));
    expect(video().getAttribute("src")).toMatch(/\?v=\d+$/);

    video().currentTime = 0;
    fireEvent.loadedMetadata(video());
    expect(video().currentTime).toBe(12.5);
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
