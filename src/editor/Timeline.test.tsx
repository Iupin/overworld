// The timeline and the inspector, driven through the Editor (store, preview and transport as in
// the app). jsdom has no layout: the lanes start at x = 0 and the view stays at its initial
// 40 px/s, so clientX / 40 is the timeline time under the pointer.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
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

const PPS = 40;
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

const total = () => screen.getByTestId("editor-time").nextSibling?.textContent;
const inspector = () => screen.getByRole("complementary", { name: "Inspector" });

async function open(project: EditProject | null = null) {
  vi.mocked(openEditor).mockResolvedValue(media(project));
  render(<Editor clip={clip} onClose={() => {}} />);
  await screen.findByRole("group", { name: "Playback" });
}

function drag(el: Element, fromX: number, toX: number, target: Element = el) {
  fireEvent.pointerDown(el, { button: 0, clientX: fromX, pointerId: 1 });
  fireEvent.pointerMove(target, { buttons: 1, clientX: (fromX + toX) / 2, pointerId: 1 });
  fireEvent.pointerMove(target, { buttons: 1, clientX: toX, pointerId: 1 });
  fireEvent.pointerUp(target, { clientX: toX, pointerId: 1 });
}

const lanes = () => document.querySelector(".ow-tl-view") as HTMLElement;

describe("Timeline", () => {
  beforeEach(() => {
    vi.mocked(closeEditor).mockReset().mockResolvedValue(undefined);
    vi.mocked(saveEditorDraft).mockReset().mockResolvedValue(undefined);
    vi.mocked(discardEditorDraft).mockReset().mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("has a Zoom lane, a Video lane and one audio lane per track, with headers", async () => {
    await open();
    expect(screen.getByRole("group", { name: "Zoom keyframes" })).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Video segments" })).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Game waveform" })).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Microphone waveform" })).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Include Game" })).toBeChecked();
    expect(screen.getByRole("slider", { name: "Microphone volume" })).toHaveValue("0");
    expect(screen.getByRole("toolbar", { name: "Timeline tools" })).toHaveTextContent("Length 0:30.00");
  });

  it("trims a segment's end by dragging its handle; the drag is one undo step", async () => {
    await open();
    const handle = screen.getByRole("slider", { name: "End of segment 1" });
    drag(handle, 30 * PPS, 25 * PPS, handle);
    expect(total()).toBe(" / 0:25.00");
    expect(screen.getByRole("toolbar", { name: "Timeline tools" })).toHaveTextContent("Length 0:25.00");
    // the preview shows the trimmed edge: the playhead sits on the segment's last frame
    expect(screen.getByTestId("editor-time")).toHaveTextContent("0:24.97");
    await userEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(total()).toBe(" / 0:30.00");
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
  });

  it("trims a start with ripple: the segment keeps its place and gets shorter", async () => {
    await open(threeSegments);
    const handle = screen.getByRole("slider", { name: "Start of segment 2" });
    drag(handle, 10 * PPS, 13 * PPS, handle);
    expect(total()).toBe(" / 0:27.00");
    expect(handle).toHaveAttribute("aria-valuenow", "13");
  });

  it("snaps a trimmed edge to the playhead's spot unless Alt is held", async () => {
    await open();
    fireEvent.keyDown(document, { key: "End" });
    for (let i = 0; i < 5; i++) fireEvent.keyDown(document, { key: "ArrowLeft", shiftKey: true });
    // playhead at 25 s; dragging the end to 25.1 s lands on 25 s
    const handle = screen.getByRole("slider", { name: "End of segment 1" });
    drag(handle, 30 * PPS, 25.1 * PPS, handle);
    expect(total()).toBe(" / 0:25.00");
    await userEvent.click(screen.getByRole("button", { name: "Undo" }));
    fireEvent.pointerDown(handle, { button: 0, clientX: 30 * PPS, pointerId: 1 });
    fireEvent.pointerMove(handle, { buttons: 1, clientX: 25.1 * PPS, pointerId: 1, altKey: true });
    fireEvent.pointerUp(handle, { clientX: 25.1 * PPS, pointerId: 1 });
    expect(total()).toBe(" / 0:25.10");
  });

  it("Escape cancels a trim drag: the edit and the playhead go back, nothing to undo, the selection stays", async () => {
    await open();
    const handle = screen.getByRole("slider", { name: "End of segment 1" });
    fireEvent.pointerDown(handle, { button: 0, clientX: 30 * PPS, pointerId: 1 });
    fireEvent.pointerMove(handle, { buttons: 1, clientX: 20 * PPS, pointerId: 1 });
    expect(total()).toBe(" / 0:20.00");
    fireEvent.keyDown(handle, { key: "Escape" });
    expect(total()).toBe(" / 0:30.00");
    expect(screen.getByTestId("editor-time")).toHaveTextContent("0:00.00");
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
    expect(screen.getByRole("button", { name: /^Segment 1:/ })).toHaveAttribute("aria-pressed", "true");
    // the pointer no longer trims
    fireEvent.pointerMove(handle, { buttons: 1, clientX: 10 * PPS, pointerId: 1 });
    fireEvent.pointerUp(handle, { clientX: 10 * PPS, pointerId: 1 });
    expect(total()).toBe(" / 0:30.00");
  });

  it("a drag whose release was missed (capture lost, or a move with no button) ends like a release", async () => {
    await open(threeSegments);
    const handle = screen.getByRole("slider", { name: "End of segment 1" });
    fireEvent.pointerDown(handle, { button: 0, clientX: 10 * PPS, pointerId: 1 });
    fireEvent.pointerMove(handle, { buttons: 1, clientX: 8 * PPS, pointerId: 1 });
    fireEvent(handle, new PointerEvent("lostpointercapture", { bubbles: true, pointerId: 1 }));
    expect(total()).toBe(" / 0:28.00");
    // hovering afterwards changes nothing
    fireEvent.pointerMove(handle, { buttons: 0, clientX: 5 * PPS, pointerId: 1 });
    expect(total()).toBe(" / 0:28.00");
    // the next drag is its own undo step
    fireEvent.pointerDown(handle, { button: 0, clientX: 8 * PPS, pointerId: 1 });
    fireEvent.pointerMove(handle, { buttons: 1, clientX: 7 * PPS, pointerId: 1 });
    fireEvent.pointerMove(handle, { buttons: 0, clientX: 6 * PPS, pointerId: 1 }); // the release was missed
    expect(total()).toBe(" / 0:27.00");
    await userEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(total()).toBe(" / 0:28.00");
  });

  it("focusing an off-screen segment scrolls the view to it (the lanes never scroll on their own)", async () => {
    await open(threeSegments);
    Object.defineProperty(lanes(), "clientWidth", { configurable: true, value: 424 }); // 10 s in view
    const third = screen.getByRole("button", { name: /^Segment 3:/ });
    act(() => third.focus());
    const x = Number(/translateX\((-?[\d.]+)px\)/.exec(third.style.transform)?.[1]);
    expect(x).toBeGreaterThanOrEqual(0);
    expect(x).toBeLessThanOrEqual(400);
    // the ruler and the lanes move together: the playhead line and its grip share one x
    const line = document.querySelector(".ow-tl-playhead") as HTMLElement;
    const grip = document.querySelector(".ow-tl-playhead-head") as HTMLElement;
    expect(line.style.transform).toBe(grip.style.transform);
    expect(lanes().scrollLeft).toBe(0);
  });

  it("focusing the playhead's grip while it is off-screen scrolls the view to it", async () => {
    await open(threeSegments);
    Object.defineProperty(lanes(), "clientWidth", { configurable: true, value: 424 }); // 10 s in view
    const frame = () => act(() => new Promise<void>((r) => setTimeout(r, 40)));
    const grip = screen.getByRole("slider", { name: "Playhead" });
    const gripX = () => Number(/translateX\((-?[\d.]+)px\)/.exec(grip.style.transform)?.[1]);
    fireEvent.keyDown(document, { key: "End" }); // 30 s
    await frame();
    fireEvent.wheel(lanes(), { deltaY: -5000 }); // scrolled back to the start: the playhead is out of view
    await frame();
    expect(gripX()).toBeGreaterThan(424);
    act(() => grip.focus());
    await frame();
    expect(gripX()).toBeGreaterThanOrEqual(0);
    expect(gripX()).toBeLessThanOrEqual(424);
  });

  it("the arrow keys move focus between segments", async () => {
    await open(threeSegments);
    const first = screen.getByRole("button", { name: /^Segment 1:/ });
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "ArrowRight" });
    expect(screen.getByRole("button", { name: /^Segment 2:/ })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(screen.getByRole("button", { name: /^Segment 3:/ })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(screen.getByRole("button", { name: /^Segment 2:/ })).toHaveFocus();
  });

  it("snaps a trimmed edge to another segment's source edge (closing a cut)", async () => {
    await open({
      ...threeSegments,
      segments: [
        { id: "a", start: 0, end: 8, speed: 1 },
        { id: "b", start: 12, end: 20, speed: 1 },
      ],
      zoom: [],
    });
    const handle = screen.getByRole("slider", { name: "Start of segment 2" });
    // segment 2 starts at 0:08 on the timeline; drag its start 3.9 s left: source 8.1, snaps to 8
    drag(handle, 8 * PPS, 4.1 * PPS, handle);
    expect(total()).toBe(" / 0:20.00");
  });

  it("nudges a handle by a frame with the arrow keys (not the playhead), one undo step per key run", async () => {
    await open();
    const handle = screen.getByRole("slider", { name: "End of segment 1" });
    act(() => handle.focus());
    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    fireEvent.keyUp(handle, { key: "ArrowLeft" });
    expect(total()).toBe(" / 0:29.90");
    fireEvent.keyDown(handle, { key: "ArrowLeft", shiftKey: true });
    fireEvent.keyUp(handle, { key: "ArrowLeft" });
    expect(total()).toBe(" / 0:28.90");
    await userEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(total()).toBe(" / 0:29.90");
  });

  it("clicks an empty spot to seek and clear the selection; selects a segment with a click", async () => {
    await open(threeSegments);
    const seg = document.querySelector('[data-segment="b"]') as HTMLElement;
    fireEvent.pointerDown(seg, { button: 0, clientX: 15 * PPS, pointerId: 1 });
    fireEvent.pointerUp(seg, { clientX: 15 * PPS, pointerId: 1 });
    expect(inspector()).toHaveTextContent("Segment 2 of 3");
    fireEvent.pointerDown(lanes(), { button: 0, clientX: 12 * PPS, pointerId: 1 });
    fireEvent.pointerUp(lanes(), { clientX: 12 * PPS, pointerId: 1 });
    expect(screen.getByTestId("editor-time")).toHaveTextContent("0:12.00");
    expect(inspector()).toHaveTextContent("Clip");
  });

  it("scrubs from the ruler", async () => {
    await open();
    const ruler = document.querySelector(".ow-tl-ruler") as HTMLElement;
    drag(ruler, 2 * PPS, 7.5 * PPS);
    expect(screen.getByTestId("editor-time")).toHaveTextContent("0:07.50");
  });

  it("selects, moves (one step) and deletes a zoom keyframe", async () => {
    await open(threeSegments);
    const kf = screen.getByRole("slider", { name: /Zoom keyframe 1/ });
    drag(kf, 5 * PPS, 8 * PPS, kf);
    expect(inspector()).toHaveTextContent("Zoom keyframe 1 of 1");
    expect(kf).toHaveAttribute("aria-valuenow", "8");
    expect(screen.getByTestId("editor-time")).toHaveTextContent("0:08.00");
    fireEvent.keyDown(document, { key: "Delete" });
    expect(screen.queryByRole("slider", { name: /Zoom keyframe/ })).not.toBeInTheDocument();
    fireEvent.keyDown(document, { key: "z", ctrlKey: true });
    fireEvent.keyDown(document, { key: "z", ctrlKey: true });
    expect(screen.getByRole("slider", { name: /Zoom keyframe 1/ })).toHaveAttribute("aria-valuenow", "5");
  });

  it("adds a zoom keyframe by double-clicking the Zoom lane", async () => {
    await open();
    const zoomLane = document.querySelector(".ow-tl-lane-zoom") as HTMLElement;
    fireEvent.doubleClick(zoomLane, { clientX: 4 * PPS });
    expect(screen.getByRole("slider", { name: /Zoom keyframe 1/ })).toHaveAttribute("aria-valuenow", "4");
    expect(inspector()).toHaveTextContent("Zoom keyframe 1 of 1");
  });

  it("adds a zoom keyframe by double-clicking the Zoom lane with a real pointer (its presses are captured by the lanes)", async () => {
    await open();
    const zoomLane = document.querySelector(".ow-tl-lane-zoom") as HTMLElement;
    // Each press seeks and captures the pointer on the lanes' view, so the browser sends the
    // clicks and the double-click to the view, not to the Zoom lane under the pointer.
    for (let i = 0; i < 2; i++) {
      fireEvent.pointerDown(zoomLane, { button: 0, clientX: 6 * PPS, pointerId: 1 });
      fireEvent.pointerUp(lanes(), { clientX: 6 * PPS, pointerId: 1 });
    }
    fireEvent.doubleClick(lanes(), { clientX: 6 * PPS });
    expect(screen.getByRole("slider", { name: /Zoom keyframe 1/ })).toHaveAttribute("aria-valuenow", "6");
    // a double-click pressed on a video segment adds nothing
    const seg = screen.getByRole("button", { name: /^Segment 1:/ });
    for (let i = 0; i < 2; i++) {
      fireEvent.pointerDown(seg, { button: 0, clientX: 12 * PPS, pointerId: 1 });
      fireEvent.pointerUp(lanes(), { clientX: 12 * PPS, pointerId: 1 });
    }
    fireEvent.doubleClick(lanes(), { clientX: 12 * PPS });
    expect(screen.getAllByRole("slider", { name: /Zoom keyframe/ })).toHaveLength(1);
  });

  it("splits and deletes from the toolbar; the last segment can't be deleted", async () => {
    await open();
    expect(screen.getByRole("button", { name: "Delete segment" })).toBeDisabled();
    fireEvent.keyDown(document, { key: "End" });
    for (let i = 0; i < 10; i++) fireEvent.keyDown(document, { key: "ArrowLeft", shiftKey: true });
    await userEvent.click(screen.getByRole("button", { name: "Split" }));
    expect(document.querySelectorAll("[data-segment]")).toHaveLength(2);
    fireEvent.pointerDown(document.querySelectorAll("[data-segment]")[1], { button: 0, clientX: 25 * PPS, pointerId: 1 });
    await userEvent.click(screen.getByRole("button", { name: "Delete segment" }));
    expect(document.querySelectorAll("[data-segment]")).toHaveLength(1);
    expect(total()).toBe(" / 0:20.00");
  });

  it("splits at the playhead, only inside the selected segment (else disabled, with the reason)", async () => {
    await open(threeSegments);
    const first = document.querySelector('[data-segment="a"]') as HTMLElement;
    fireEvent.pointerDown(first, { button: 0, clientX: 2 * PPS, pointerId: 1 });
    fireEvent.pointerUp(first, { clientX: 2 * PPS, pointerId: 1 });
    fireEvent.keyDown(document, { key: "End" }); // the playhead leaves segment 1
    const split = screen.getByRole("button", { name: "Split" });
    expect(split).toBeDisabled();
    expect(split).toHaveAccessibleDescription("Move the playhead into the selected segment to split it");
    const inspectorSplit = within(inspector()).getByRole("button", { name: "Split at playhead" });
    expect(inspectorSplit).toBeDisabled();
    expect(inspector()).toHaveTextContent("Move the playhead into the selected segment to split it");
    fireEvent.keyDown(document, { key: "s" });
    expect(document.querySelectorAll("[data-segment]")).toHaveLength(3);
    // the keyboard menu offers the split only when the playhead is in that segment
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "F10", shiftKey: true });
    expect(screen.queryByRole("menuitem", { name: /Split/ })).not.toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole("menu", { name: "Segment" }), { key: "Escape" });

    fireEvent.keyDown(document, { key: "Home" });
    fireEvent.keyDown(document, { key: "ArrowRight", shiftKey: true }); // 1 s, in segment 1
    expect(split).toBeEnabled();
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "F10", shiftKey: true });
    await userEvent.click(screen.getByRole("menuitem", { name: "Split at playhead" }));
    expect(document.querySelectorAll("[data-segment]")).toHaveLength(4);
  });

  it("has a context menu on a segment: speed presets, split here, delete", async () => {
    await open(threeSegments);
    const seg = document.querySelector('[data-segment="b"]') as HTMLElement;
    fireEvent.contextMenu(seg, { clientX: 15 * PPS, clientY: 300 });
    const menu = screen.getByRole("menu", { name: "Segment" });
    expect(within(menu).getAllByRole("menuitem").map((m) => m.textContent)).toEqual([
      "Split here",
      "Speed 0.25×",
      "Speed 0.5×",
      "Speed 1×",
      "Speed 2×",
      "Speed 4×",
      "Delete segment",
    ]);
    await userEvent.click(within(menu).getByRole("menuitem", { name: "Speed 2×" }));
    expect(total()).toBe(" / 0:25.00");
    fireEvent.contextMenu(seg, { clientX: 12 * PPS, clientY: 300 });
    await userEvent.click(screen.getByRole("menuitem", { name: "Split here" }));
    expect(document.querySelectorAll("[data-segment]")).toHaveLength(4);
  });

  it("opens a keyframe's menu from the keyboard and resets its zoom", async () => {
    await open(threeSegments);
    const kf = screen.getByRole("slider", { name: /Zoom keyframe 1/ });
    act(() => kf.focus());
    fireEvent.keyDown(kf, { key: "F10", shiftKey: true });
    await userEvent.click(screen.getByRole("menuitem", { name: "Reset zoom" }));
    const reset = screen.getByRole("slider", { name: "Zoom keyframe 1, no zoom" });
    expect(reset).toHaveAttribute("aria-valuemax", "30");
  });

  it("leaves a track out and changes its volume; double-click resets to 0 dB", async () => {
    await open();
    await userEvent.click(screen.getByRole("switch", { name: "Include Microphone" }));
    expect(screen.getByRole("img", { name: "Microphone waveform" })).toHaveClass("is-off");
    expect(inspector()).toHaveTextContent("Game (1 left out)");
    const volume = screen.getByRole("slider", { name: "Game volume" });
    fireEvent.change(volume, { target: { value: "-6" } });
    expect(volume).toHaveAttribute("aria-valuetext", "−6.0 dB");
    fireEvent.doubleClick(volume);
    expect(volume).toHaveAttribute("aria-valuetext", "0 dB");
    // the reset is one undo step (back to −6 dB), and Home resets from the keyboard
    await userEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(volume).toHaveAttribute("aria-valuetext", "−6.0 dB");
    act(() => volume.focus());
    fireEvent.keyDown(volume, { key: "Home" });
    expect(volume).toHaveAttribute("aria-valuetext", "0 dB");
    await userEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(volume).toHaveAttribute("aria-valuetext", "−6.0 dB");
  });

  it("toggles snapping", async () => {
    await open();
    const snap = screen.getByRole("button", { name: "Snapping" });
    expect(snap).toHaveAttribute("aria-pressed", "true");
    await userEvent.click(snap);
    expect(snap).toHaveAttribute("aria-pressed", "false");
  });
});

describe("Inspector", () => {
  beforeEach(() => {
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
    vi.mocked(saveEditorDraft).mockReset().mockResolvedValue(undefined);
    vi.mocked(closeEditor).mockReset().mockResolvedValue(undefined);
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("shows the clip's facts when nothing is selected", async () => {
    await open();
    expect(inspector()).toHaveTextContent("Resolution1920×1080");
    expect(inspector()).toHaveTextContent("Frame rate30 fps");
    expect(inspector()).toHaveTextContent("Original length0:30.00");
    expect(inspector()).toHaveTextContent("Edited length0:30.00");
  });

  it("sets a segment's speed with a preset and the slider (one step per drag)", async () => {
    await open(threeSegments);
    fireEvent.pointerDown(document.querySelector('[data-segment="a"]')!, { button: 0, clientX: 40, pointerId: 1 });
    const panel = inspector();
    expect(panel).toHaveTextContent("Source in0:00.00");
    expect(panel).toHaveTextContent("Source out0:10.00");
    await userEvent.click(within(panel).getByRole("button", { name: "0.5×" }));
    expect(panel).toHaveTextContent("On the timeline0:20.00");
    const slider = within(panel).getByRole("slider", { name: "Speed" });
    fireEvent.change(slider, { target: { value: "1.5" } });
    fireEvent.change(slider, { target: { value: "2" } });
    fireEvent.pointerUp(slider);
    expect(panel).toHaveTextContent("On the timeline0:05.00");
    fireEvent.keyDown(document, { key: "z", ctrlKey: true });
    expect(panel).toHaveTextContent("On the timeline0:20.00");
  });

  it("edits a keyframe's scale and position; Reset and Delete", async () => {
    await open(threeSegments);
    const kf = screen.getByRole("slider", { name: /Zoom keyframe 1/ });
    act(() => kf.focus());
    const panel = inspector();
    const scale = within(panel).getByRole("slider", { name: "Scale" });
    fireEvent.change(scale, { target: { value: "3" } });
    expect(scale).toHaveAttribute("aria-valuetext", "3×");
    const x = within(panel).getByRole("slider", { name: "X" });
    fireEvent.change(x, { target: { value: "90" } });
    expect(x).toHaveAttribute("aria-valuetext", "83%"); // clamped: the view stays inside the frame
    await userEvent.click(within(panel).getByRole("button", { name: "Reset" }));
    expect(scale).toHaveAttribute("aria-valuetext", "1×");
    await userEvent.click(within(panel).getByRole("button", { name: "Delete" }));
    expect(inspector()).toHaveTextContent("Clip");
  });
});
