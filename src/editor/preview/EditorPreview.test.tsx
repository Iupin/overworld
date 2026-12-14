import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { StrictMode } from "react";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

import { createProject } from "../model/project";
import { createEditorStore } from "../model/store";
import { EditorProvider } from "../model/useEditor";
import type { EditorMedia } from "../types";
import EditorPreview from "./EditorPreview";
import { releasePreviewSource, restorePreviewSource } from "./release";

const media: EditorMedia = {
  clipId: 1,
  durationS: 10,
  width: 1280,
  height: 720,
  fps: 30,
  videoPath: "C:\\clips\\a.mp4",
  tracks: [{ index: 1, label: "Game", audioPath: "C:\\cache\\1.m4a", peaks: [] }],
  filmstrip: null,
  project: null,
};

/** The clip's file facts (the library's), which version the video's URL. */
const version = { sizeBytes: 1000, durationMs: 10_000 };

const video = () => document.querySelector("video") as HTMLVideoElement;

describe("EditorPreview", () => {
  const load = vi.fn();
  beforeEach(() => {
    load.mockReset();
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(load);
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  const mount = () => {
    const store = createEditorStore(media, createProject(media));
    const view = render(
      <EditorProvider store={store}>
        <EditorPreview media={media} clip={version} />
      </EditorProvider>,
    );
    return { store, view };
  };

  it("lets go of the source files while released and takes them back", () => {
    const { store } = mount();
    expect(video().getAttribute("src")).toContain("asset.localhost");
    act(() => store.dispatch({ type: "setPlaying", playing: true }));
    act(() => releasePreviewSource(store));
    expect(video().hasAttribute("src")).toBe(false);
    expect(store.getState().playing).toBe(false);
    expect(load).toHaveBeenCalled(); // the track's <audio> dropped its file
    act(() => restorePreviewSource(store));
    expect(video().getAttribute("src")).toContain("asset.localhost");
  });

  it("loads the video under a URL versioned by the clip file's size and length", () => {
    // A replacing export puts the edit at the original's path; reopening the editor on it
    // must not get the old video from the webview's cache.
    const { view } = mount();
    const base = `http://asset.localhost/${encodeURIComponent(media.videoPath)}`;
    expect(video().getAttribute("src")).toBe(`${base}?v=1000-10000`);
    view.unmount();
    const store = createEditorStore(media, createProject(media));
    render(
      <EditorProvider store={store}>
        <EditorPreview media={media} clip={{ sizeBytes: 640, durationMs: 4_000 }} />
      </EditorProvider>,
    );
    expect(video().getAttribute("src")).toBe(`${base}?v=640-4000`);
    act(() => releasePreviewSource(store));
    act(() => restorePreviewSource(store));
    expect(video().getAttribute("src")).toBe(`${base}?v=640-4000`);
  });

  it("releases the video when it unmounts", () => {
    const { view } = mount();
    const v = video();
    load.mockReset();
    view.unmount();
    expect(v.hasAttribute("src")).toBe(false);
    expect(load.mock.instances).toContain(v);
  });

  it("keeps its video under StrictMode's double mount (and releases it on the real unmount)", () => {
    const store = createEditorStore(media, createProject(media));
    const view = render(
      <StrictMode>
        <EditorProvider store={store}>
          <EditorPreview media={media} clip={version} />
        </EditorProvider>
      </StrictMode>,
    );
    const v = video();
    expect(v.getAttribute("src")).toContain("asset.localhost");
    view.unmount();
    expect(v.hasAttribute("src")).toBe(false);
  });

  it("under StrictMode, a released source stays released", () => {
    const store = createEditorStore(media, createProject(media));
    act(() => releasePreviewSource(store));
    render(
      <StrictMode>
        <EditorProvider store={store}>
          <EditorPreview media={media} clip={version} />
        </EditorProvider>
      </StrictMode>,
    );
    expect(video().hasAttribute("src")).toBe(false);
  });
});
