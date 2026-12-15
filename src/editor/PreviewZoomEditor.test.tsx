// Zoom editing in the preview and the inspector's mini-map, through the Editor. jsdom has no
// layout: the preview frame and the mini-map get a fixed 400x225 box here.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Clip } from "../types";
import type { EditorMedia, EditProject } from "./types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));
vi.mock("./api", () => ({
  openEditor: vi.fn(),
  closeEditor: vi.fn(),
  saveEditorDraft: vi.fn(),
  discardEditorDraft: vi.fn(),
  exportEdit: vi.fn(),
  cancelEditorExport: vi.fn(),
  onEditorExportProgress: vi.fn(),
}));

import { closeEditor, discardEditorDraft, openEditor, saveEditorDraft } from "./api";
import Editor from "./Editor";

const clip: Clip = {
  id: 7,
  path: "D:\\Clips\\Run\\Run 2026-12-12 20-15-00.mp4",
  gameId: "steam:1",
  gameName: "Ember Run",
  name: "Run 2026-12-12 20-15-00",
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

const media = (project: EditProject | null = null): EditorMedia => ({
  clipId: 7,
  durationS: 30,
  width: 1920,
  height: 1080,
  fps: 30,
  videoPath: clip.path,
  tracks: [
    { index: 1, label: "Game", audioPath: "C:\\cache\\7\\track1.m4a", peaks: [] },
    { index: 2, label: "Microphone", audioPath: "C:\\cache\\7\\track2.m4a", peaks: [] },
  ],
  filmstrip: null,
  project,
});

const threeSegments: EditProject = {
  version: 1,
  clipId: 7,
  segments: [
    { id: "a", start: 0, end: 10, speed: 1 },
    { id: "b", start: 10, end: 20, speed: 1 },
    { id: "c", start: 20, end: 30, speed: 1 },
  ],
  zoom: [{ id: "k1", t: 5, scale: 2, cx: 0.5, cy: 0.5 }],
  audio: [
    { index: 1, included: true, gainDb: 0 },
    { index: 2, included: true, gainDb: 0 },
  ],
};


async function open(project: EditProject | null = null) {
  vi.mocked(openEditor).mockResolvedValue(media(project));
  render(<Editor clip={clip} onClose={() => {}} />);
  await screen.findByRole("group", { name: "Playback" });
}


const X = () => screen.getByRole("slider", { name: "X" });
const frame = () => document.querySelector(".ow-editor-frame") as HTMLElement;
const map = () => document.querySelector(".ow-insp-map") as HTMLElement;

describe("Zoom editing", () => {
  beforeEach(() => {
    vi.mocked(closeEditor).mockReset().mockResolvedValue(undefined);
    vi.mocked(saveEditorDraft).mockReset().mockResolvedValue(undefined);
    vi.mocked(discardEditorDraft).mockReset().mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
    const rect = HTMLElement.prototype.getBoundingClientRect;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.matches(".ow-editor-frame, .ow-insp-map")) return DOMRect.fromRect({ x: 0, y: 0, width: 400, height: 225 });
      return rect.call(this);
    });
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  async function selectKeyframe() {
    await open(threeSegments);
    const kf = screen.getByRole("slider", { name: /^Zoom keyframe 1/ });
    fireEvent.pointerDown(kf, { button: 0, clientX: 5 * 40, pointerId: 1 });
    fireEvent.pointerUp(kf, { clientX: 5 * 40, pointerId: 1 });
  }

  it("selecting a keyframe shows it: the playhead goes to it and the preview can edit it", async () => {
    await open(threeSegments);
    fireEvent(screen.getByRole("slider", { name: /^Zoom keyframe 1/ }), new MouseEvent("contextmenu", { bubbles: true }));
    expect(screen.getByTestId("editor-time")).toHaveTextContent("0:05.00");
    expect(frame()).toHaveClass("is-zoom-editing");
  });

  it("pans by dragging the picture, one undo step; Escape mid-drag puts the view back", async () => {
    await selectKeyframe();
    expect(frame()).toHaveClass("is-zoom-editing");
    expect(X()).toHaveValue("50");
    fireEvent.pointerDown(frame(), { button: 0, clientX: 200, clientY: 100, pointerId: 2 });
    fireEvent.pointerMove(frame(), { buttons: 1, clientX: 240, clientY: 100, pointerId: 2 });
    expect(X()).toHaveValue("45"); // 0.5 - 40 / (400 * 2)
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(X()).toHaveValue("50");
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
    // the keyframe stays selected (Escape went to the drag, not to the selection)
    expect(screen.getByRole("region", { name: "Zoom keyframe" })).toBeInTheDocument();

    fireEvent.pointerDown(frame(), { button: 0, clientX: 200, clientY: 100, pointerId: 2 });
    fireEvent.pointerMove(frame(), { buttons: 1, clientX: 220, clientY: 100, pointerId: 2 });
    fireEvent.pointerMove(frame(), { buttons: 1, clientX: 240, clientY: 100, pointerId: 2 });
    fireEvent(frame(), new PointerEvent("lostpointercapture", { pointerId: 2 }));
    fireEvent.pointerMove(frame(), { buttons: 0, clientX: 300, clientY: 100, pointerId: 2 });
    expect(X()).toHaveValue("45");
    await userEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(X()).toHaveValue("50");
  });

  it("is off once the playhead leaves the keyframe (the picture no longer shows it)", async () => {
    await selectKeyframe();
    expect(frame()).toHaveClass("is-zoom-editing");
    fireEvent.keyDown(document, { key: "ArrowRight" });
    expect(frame()).not.toHaveClass("is-zoom-editing");
    fireEvent.pointerDown(frame(), { button: 0, clientX: 200, clientY: 100, pointerId: 2 });
    fireEvent.pointerMove(frame(), { buttons: 1, clientX: 240, clientY: 100, pointerId: 2 });
    fireEvent.pointerUp(frame(), { clientX: 240, clientY: 100, pointerId: 2 });
    expect(X()).toHaveValue("50");
  });

  it("the mini-map drags the view; Escape puts it back", async () => {
    await selectKeyframe();
    // the view rectangle (half the map at 2x) sits in the middle; grab it and move it left
    fireEvent.pointerDown(map(), { button: 0, clientX: 200, clientY: 112, pointerId: 3 });
    fireEvent.pointerMove(map(), { buttons: 1, clientX: 160, clientY: 112, pointerId: 3 });
    expect(X()).toHaveValue("40");
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(X()).toHaveValue("50");
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
  });
});
