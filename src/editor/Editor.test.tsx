import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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
}));

import { closeEditor, discardEditorDraft, openEditor, saveEditorDraft } from "./api";
import Editor from "./Editor";
import { FfmpegProvider } from "../components/Ffmpeg";
import { MANAGED, ffmpegStatus } from "../components/Ffmpeg.fixtures";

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

const time = () => screen.getByTestId("editor-time").textContent;
const exportButton = () => screen.getByRole("button", { name: "Export" });

describe("Editor", () => {
  beforeEach(() => {
    vi.mocked(openEditor).mockReset().mockResolvedValue(media());
    vi.mocked(closeEditor).mockReset().mockResolvedValue(undefined);
    vi.mocked(saveEditorDraft).mockReset().mockResolvedValue(undefined);
    vi.mocked(discardEditorDraft).mockReset().mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
  });

  afterEach(() => {
    cleanup(); // unmount while the media stubs are still in place
    vi.restoreAllMocks();
  });

  it("says it is preparing, then shows the preview, transport, inspector and timeline", async () => {
    render(<Editor clip={clip} onClose={() => {}} />);
    expect(screen.getByRole("status")).toHaveTextContent("Preparing the clip");
    expect(openEditor).toHaveBeenCalledWith(7);
    expect(await screen.findByRole("group", { name: "Playback" })).toBeInTheDocument();
    expect(screen.getByRole("complementary", { name: "Inspector" })).toBeInTheDocument();
    expect(screen.getByRole("slider", { name: "Playhead" })).toBeInTheDocument();
    expect(time()).toBe("0:00.00");
    expect(screen.getByText("/ 0:30.00")).toBeInTheDocument();
    const video = screen.getByTestId("editor-frame").querySelector("video") as HTMLVideoElement;
    expect(video.muted).toBe(true);
    // versioned by the clip file's size and length (a replaced file is never served from the cache)
    expect(video.getAttribute("src")).toBe(`http://asset.localhost/${encodeURIComponent(clip.path)}?v=${clip.sizeBytes}-${clip.durationMs}`);
  });

  it("shows the error with a retry when the clip cannot be opened", async () => {
    vi.mocked(openEditor).mockRejectedValueOnce({ kind: "ffmpeg", message: "no video stream" });
    render(<Editor clip={clip} onClose={() => {}} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not open the clip for editing: no video stream");
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("group", { name: "Playback" })).toBeInTheDocument();
    expect(openEditor).toHaveBeenCalledTimes(2);
  });

  it("says editing needs FFmpeg, offers it, and opens by itself once FFmpeg is there", async () => {
    vi.mocked(openEditor).mockRejectedValueOnce({ kind: "ffmpegMissing", message: "FFmpeg is needed for this." });
    const openDialog = vi.fn();
    const view = (status = ffmpegStatus(null)) => (
      <FfmpegProvider status={status} openDialog={openDialog}>
        <Editor clip={clip} onClose={() => {}} />
      </FfmpegProvider>
    );
    const { rerender } = render(view());
    expect(await screen.findByRole("alert")).toHaveTextContent("Editing needs FFmpeg, which is not installed yet.");
    await userEvent.click(screen.getByRole("button", { name: "Get FFmpeg" }));
    expect(openDialog).toHaveBeenCalledTimes(1);
    rerender(view(ffmpegStatus(MANAGED)));
    expect(await screen.findByRole("group", { name: "Playback" })).toBeInTheDocument();
    expect(openEditor).toHaveBeenCalledTimes(2);
  });

  it("keeps Export and Discard disabled until something changes; undo/redo follow", async () => {
    const onExport = vi.fn();
    render(<Editor clip={clip} onClose={() => {}} onExport={onExport} />);
    await screen.findByRole("group", { name: "Playback" });
    expect(exportButton()).toBeDisabled();
    // A disabled button gets no hover: the tip sits on a wrapper, and the reason is its description.
    expect(exportButton()).toHaveAccessibleDescription("Nothing to export yet — make a change first");
    expect(exportButton().closest("[data-tip]")).toHaveAttribute(
      "data-tip",
      "Nothing to export yet — make a change first",
    );
    expect(screen.getByRole("button", { name: "Discard changes" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();

    fireEvent.keyDown(document, { key: "End" });
    expect(time()).toBe("0:30.00");
    fireEvent.keyDown(document, { key: "ArrowLeft", shiftKey: true });
    fireEvent.keyDown(document, { key: "ArrowLeft", shiftKey: true });
    expect(time()).toBe("0:28.00");
    fireEvent.keyDown(document, { key: "s" });
    expect(exportButton()).toBeEnabled();
    expect(exportButton()).not.toHaveAccessibleDescription();
    expect(exportButton().closest("[data-tip]")).toBeNull();
    expect(screen.getByRole("button", { name: "Undo" })).toBeEnabled();

    await userEvent.click(exportButton());
    expect(onExport).toHaveBeenCalledTimes(1);
    expect((onExport.mock.calls[0][0] as EditProject).segments).toHaveLength(2);

    fireEvent.keyDown(document, { key: "z", ctrlKey: true });
    expect(exportButton()).toBeDisabled();
    fireEvent.keyDown(document, { key: "z", ctrlKey: true, shiftKey: true });
    expect(exportButton()).toBeEnabled();
    await userEvent.click(screen.getByRole("button", { name: "Discard changes" }));
    const confirm = screen.getByRole("alertdialog", { name: "Discard your changes?" });
    expect(exportButton()).toBeEnabled(); // nothing discarded until confirmed
    await userEvent.click(within(confirm).getByRole("button", { name: "Discard changes" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(exportButton()).toBeDisabled();
    fireEvent.keyDown(document, { key: "y", ctrlKey: true });
    expect(exportButton()).toBeDisabled(); // reset cleared redo
  });

  it("steps one source frame with the arrows and the transport buttons", async () => {
    render(<Editor clip={clip} onClose={() => {}} />);
    await screen.findByRole("group", { name: "Playback" });
    fireEvent.keyDown(document, { key: "ArrowRight" });
    fireEvent.keyDown(document, { key: "ArrowRight" });
    fireEvent.keyDown(document, { key: "ArrowRight" });
    expect(time()).toBe("0:00.10");
    await userEvent.click(screen.getByRole("button", { name: "Previous frame" }));
    expect(time()).toBe("0:00.07");
    fireEvent.keyDown(document, { key: "Home" });
    expect(time()).toBe("0:00.00");
  });

  it("toggles play with Space and the play button", async () => {
    render(<Editor clip={clip} onClose={() => {}} />);
    await screen.findByRole("group", { name: "Playback" });
    fireEvent.keyDown(document, { key: " " });
    expect(screen.getByRole("button", { name: "Pause" })).toBeInTheDocument();
    expect(HTMLMediaElement.prototype.play).toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Pause" }));
    expect(screen.getByRole("button", { name: "Play" })).toBeInTheDocument();
  });

  it("ignores shortcuts while typing in a field", async () => {
    render(
      <>
        <input aria-label="Name" />
        <Editor clip={clip} onClose={() => {}} />
      </>,
    );
    await screen.findByRole("group", { name: "Playback" });
    const input = screen.getByRole("textbox", { name: "Name" });
    fireEvent.keyDown(input, { key: "End" });
    fireEvent.keyDown(input, { key: "s" });
    expect(time()).toBe("0:00.00");
    expect(exportButton()).toBeDisabled();
  });

  it("selects a segment in the timeline, changes its speed and deletes nothing when it is the only one", async () => {
    render(<Editor clip={clip} onClose={() => {}} />);
    await screen.findByRole("group", { name: "Playback" });
    const segment = document.querySelector("[data-segment]") as HTMLElement;
    fireEvent.pointerDown(segment, { button: 0, clientX: 0 });
    fireEvent.pointerUp(segment, { button: 0, clientX: 0 });
    expect(screen.getByRole("complementary", { name: "Inspector" })).toHaveTextContent("Segment 1");
    await userEvent.click(screen.getByRole("button", { name: "2×" }));
    expect(screen.getByText("/ 0:15.00")).toBeInTheDocument();
    fireEvent.keyDown(document, { key: "Delete" });
    expect(document.querySelectorAll("[data-segment]")).toHaveLength(1);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.getByRole("complementary", { name: "Inspector" })).toHaveTextContent("Clip");
  });

  it("restores a saved draft", async () => {
    const draft: EditProject = {
      version: 1,
      clipId: 7,
      segments: [
        { id: "a", start: 0, end: 5, speed: 1 },
        { id: "b", start: 10, end: 20, speed: 2 },
      ],
      zoom: [],
      audio: [
        { index: 1, included: true, gainDb: 0 },
        { index: 2, included: false, gainDb: 0 },
      ],
    };
    vi.mocked(openEditor).mockResolvedValue(media(draft));
    render(<Editor clip={clip} onClose={() => {}} />);
    await screen.findByRole("group", { name: "Playback" });
    expect(screen.getByText("/ 0:10.00")).toBeInTheDocument();
    expect(document.querySelectorAll("[data-segment]")).toHaveLength(2);
    expect(exportButton()).toBeEnabled();
  });

  it("saves a pending change and says a draft is kept on Back; frees the media on leaving", async () => {
    const onClose = vi.fn();
    const { unmount } = render(<Editor clip={clip} onClose={onClose} />);
    await screen.findByRole("group", { name: "Playback" });
    fireEvent.keyDown(document, { key: "End" });
    fireEvent.keyDown(document, { key: "ArrowLeft", shiftKey: true });
    fireEvent.keyDown(document, { key: "s" });
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledWith({ draftKept: true }));
    expect(saveEditorDraft).toHaveBeenCalledTimes(1);
    expect(vi.mocked(saveEditorDraft).mock.calls[0][0].segments).toHaveLength(2);
    unmount();
    await waitFor(() => expect(closeEditor).toHaveBeenCalledWith(7));
  });

  it("does not leave silently when the draft cannot be saved: Stay keeps the edit, Leave says why", async () => {
    vi.mocked(saveEditorDraft).mockRejectedValue({ kind: "io", message: "disk full" });
    const onClose = vi.fn();
    render(<Editor clip={clip} onClose={onClose} />);
    await screen.findByRole("group", { name: "Playback" });
    fireEvent.keyDown(document, { key: "End" });
    fireEvent.keyDown(document, { key: "ArrowLeft", shiftKey: true });
    fireEvent.keyDown(document, { key: "s" });
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    const alert = await screen.findByText(/Your edit could not be saved as a draft: disk full/);
    expect(onClose).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Stay" }));
    expect(alert).not.toBeInTheDocument();
    expect(document.querySelectorAll("[data-segment]")).toHaveLength(2);
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    await userEvent.click(await screen.findByRole("button", { name: "Leave without saving" }));
    expect(onClose).toHaveBeenCalledWith({ draftKept: false, saveError: "disk full" });
  });

  it("clears the draft error once a later save succeeds", async () => {
    vi.mocked(saveEditorDraft).mockRejectedValueOnce({ kind: "io", message: "disk full" });
    const onClose = vi.fn();
    render(<Editor clip={clip} onClose={onClose} />);
    await screen.findByRole("group", { name: "Playback" });
    fireEvent.keyDown(document, { key: "End" });
    fireEvent.keyDown(document, { key: "ArrowLeft", shiftKey: true });
    fireEvent.keyDown(document, { key: "s" });
    // The autosave (after its delay) fails and says so.
    expect(await screen.findByText(/Could not keep the draft: disk full/, undefined, { timeout: 3000 })).toBeInTheDocument();
    // Back saves again, which works: the error goes and the draft is kept.
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledWith({ draftKept: true }));
    expect(screen.queryByText(/Could not keep the draft/)).not.toBeInTheDocument();
  });

  it("frees the media of an open that finishes after leaving", async () => {
    let resolveOpen!: (m: EditorMedia) => void;
    vi.mocked(openEditor).mockReturnValue(new Promise((r) => (resolveOpen = r)));
    const { unmount } = render(<Editor clip={clip} onClose={() => {}} />);
    unmount();
    await waitFor(() => expect(closeEditor).toHaveBeenCalledTimes(1));
    resolveOpen(media());
    await waitFor(() => expect(closeEditor).toHaveBeenCalledTimes(2));
  });

  it("closes without a draft when nothing changed", async () => {
    const onClose = vi.fn();
    render(<Editor clip={clip} onClose={onClose} />);
    await screen.findByRole("group", { name: "Playback" });
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledWith({ draftKept: false }));
    expect(saveEditorDraft).not.toHaveBeenCalled();
  });

  it("pauses when the window is hidden", async () => {
    const { setWindowShown } = await import("../lib/visibility");
    render(<Editor clip={clip} onClose={() => {}} />);
    await screen.findByRole("group", { name: "Playback" });
    fireEvent.keyDown(document, { key: " " });
    expect(screen.getByRole("button", { name: "Pause" })).toBeInTheDocument();
    act(() => setWindowShown(false));
    expect(screen.getByRole("button", { name: "Play" })).toBeInTheDocument();
    fireEvent.keyDown(document, { key: " " });
    expect(screen.getByRole("button", { name: "Play" })).toBeInTheDocument();
  });
});
