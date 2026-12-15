import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Clip } from "../types";
import type { EditorExportProgress, EditorMedia } from "./types";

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

import {
  cancelEditorExport,
  closeEditor,
  discardEditorDraft,
  exportEdit,
  onEditorExportProgress,
  openEditor,
  saveEditorDraft,
} from "./api";
import Editor from "./Editor";
import { formatEta } from "./ExportDialog";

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
  tags: ["boss", "clutch"],
  tracks: [
    { index: 1, label: "Game", inMix: true },
    { index: 2, label: "Microphone", inMix: true },
  ],
};

const media: EditorMedia = {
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
  project: {
    version: 1,
    clipId: 7,
    segments: [{ id: "a", start: 0, end: 20, speed: 1 }],
    zoom: [],
    audio: [
      { index: 1, included: true, gainDb: 0 },
      { index: 2, included: false, gainDb: 0 },
    ],
  },
};

let progress: ((p: EditorExportProgress) => void) | null = null;

async function openDialog(onExported = vi.fn()) {
  render(<Editor clip={clip} onClose={() => {}} onExported={onExported} />);
  await screen.findByRole("group", { name: "Playback" });
  await userEvent.click(screen.getByRole("button", { name: "Export" }));
  return { dialog: screen.getByRole("dialog", { name: "Export the edit" }), onExported };
}
const nameField = (d: HTMLElement) => within(d).getByRole("textbox", { name: "Name" });

describe("Export dialog", () => {
  beforeEach(() => {
    vi.mocked(openEditor).mockReset().mockResolvedValue(media);
    vi.mocked(closeEditor).mockReset().mockResolvedValue(undefined);
    vi.mocked(saveEditorDraft).mockReset().mockResolvedValue(undefined);
    vi.mocked(exportEdit).mockReset();
    vi.mocked(cancelEditorExport).mockReset().mockResolvedValue(undefined);
    vi.mocked(onEditorExportProgress)
      .mockReset()
      .mockImplementation(async (h) => {
        progress = h;
        return () => {
          progress = null;
        };
      });
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("proposes a name, switches it when replacing (unless typed), and summarises the result", async () => {
    const { dialog } = await openDialog();
    expect(nameField(dialog)).toHaveValue("Run 2026-12-12 20-15-00 (edited)");
    expect(nameField(dialog)).toHaveFocus();
    expect(dialog).toHaveTextContent("New length0:20.00 (was 0:30.00)");
    expect(dialog).toHaveTextContent("AudioGame");
    expect(dialog).toHaveTextContent("Kept: boss, clutch");
    const replace = within(dialog).getByRole("switch", { name: "Replace the original clip" });
    await userEvent.click(replace);
    expect(nameField(dialog)).toHaveValue("Run 2026-12-12 20-15-00");
    expect(dialog).toHaveTextContent("moved to the Recycle Bin once the export has succeeded");
    expect(within(dialog).getByRole("button", { name: "Export and replace" })).toBeEnabled();
    await userEvent.click(replace);
    expect(nameField(dialog)).toHaveValue("Run 2026-12-12 20-15-00 (edited)");
    await userEvent.clear(nameField(dialog));
    await userEvent.type(nameField(dialog), "Best bit");
    await userEvent.click(replace);
    expect(nameField(dialog)).toHaveValue("Best bit");
  });

  it("says the name becomes the file's name, and shows the cleaned name when characters are removed", async () => {
    const { dialog } = await openDialog();
    const field = nameField(dialog);
    expect(field).toHaveAccessibleDescription(/also its file name/);
    expect(dialog).not.toHaveTextContent("It will be saved as");
    await userEvent.clear(field);
    await userEvent.type(field, "Boss: round 2?");
    expect(field).toHaveAccessibleDescription(/It will be saved as “Boss round 2”/);
  });

  it("needs a name", async () => {
    const { dialog } = await openDialog();
    await userEvent.clear(nameField(dialog));
    expect(within(dialog).getByRole("alert")).toHaveTextContent("Enter a name for the clip.");
    expect(within(dialog).getByRole("button", { name: "Export" })).toBeDisabled();
    fireEvent.submit(nameField(dialog).closest("form")!);
    expect(exportEdit).not.toHaveBeenCalled();
  });

  it("keeps the editor's shortcuts off while open, and Escape closes it", async () => {
    const { dialog } = await openDialog();
    fireEvent.keyDown(document, { key: "End" });
    expect(screen.getByTestId("editor-time")).toHaveTextContent("0:00.00");
    fireEvent.keyDown(nameField(dialog), { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Export the edit" })).not.toBeInTheDocument();
    fireEvent.keyDown(document, { key: "End" });
    expect(screen.getByTestId("editor-time")).toHaveTextContent("0:20.00");
  });

  it("exports with progress and hands over the result", async () => {
    let finish!: (c: Clip) => void;
    vi.mocked(exportEdit).mockReturnValue(new Promise((r) => (finish = r)));
    const { dialog, onExported } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    expect(exportEdit).toHaveBeenCalledWith(expect.objectContaining({ clipId: 7 }), "Run 2026-12-12 20-15-00 (edited)", false, expect.any(Number));
    expect(nameField(dialog)).toBeDisabled();
    expect(within(dialog).getByRole("status")).toHaveTextContent("Starting");
    act(() => progress?.({ clipId: 7, fraction: 0.42, etaS: 11.2 }));
    act(() => progress?.({ clipId: 99, fraction: 0.9, etaS: 1 })); // another clip's: ignored
    expect(within(dialog).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "42");
    expect(within(dialog).getByRole("status")).toHaveTextContent("42% · about 12 s left");
    const result = { ...clip, id: 8, name: "Run 2026-12-12 20-15-00 (edited)" };
    await act(async () => finish(result));
    expect(onExported).toHaveBeenCalledWith(result, { replaced: false, notNormalised: false });
  });

  it("exports under StrictMode too (its effects run twice in development)", async () => {
    let finish!: (c: Clip) => void;
    vi.mocked(exportEdit).mockReturnValue(new Promise((r) => (finish = r)));
    const onExported = vi.fn();
    render(
      <StrictMode>
        <Editor clip={clip} onClose={() => {}} onExported={onExported} />
      </StrictMode>,
    );
    await screen.findByRole("group", { name: "Playback" });
    await userEvent.click(screen.getByRole("button", { name: "Export" }));
    const dialog = screen.getByRole("dialog", { name: "Export the edit" });
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    await waitFor(() => expect(exportEdit).toHaveBeenCalledTimes(1));
    act(() => progress?.({ clipId: 7, fraction: 0.5, etaS: null }));
    expect(within(dialog).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "50");
    const result = { ...clip, id: 8 };
    await act(async () => finish(result));
    expect(onExported).toHaveBeenCalledWith(result, { replaced: false, notNormalised: false });
  });

  it("shows a failure inline and leaves the project as it was", async () => {
    vi.mocked(exportEdit).mockRejectedValue({ kind: "ffmpeg", message: "The encoder could not start." });
    const { dialog, onExported } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("The export failed");
    expect(alert).toHaveTextContent("The encoder could not start.");
    expect(nameField(dialog)).toBeEnabled();
    expect(onExported).not.toHaveBeenCalled();
    expect(screen.getByText("/ 0:20.00")).toBeInTheDocument();
  });

  it("says plainly when another export is running", async () => {
    vi.mocked(exportEdit).mockRejectedValue({ kind: "invalidInput", message: "[export-busy] Wait for another export to finish first." });
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Another export is running");
  });

  it("says the clips folder is being moved (not that another export runs) when a move blocks it", async () => {
    vi.mocked(exportEdit).mockRejectedValue({
      kind: "invalidInput",
      message: "[export-folder-moving] The clips folder is being moved. Export when the move has finished.",
    });
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("The clips folder is being moved");
    expect(alert).toHaveTextContent("Export when the move has finished.");
    expect(alert).not.toHaveTextContent("Another export is running");
    expect(alert).not.toHaveTextContent("The export failed");
    expect(alert).not.toHaveTextContent("[");
  });

  it("cancels: asks the backend, then says nothing changed", async () => {
    let fail!: (e: unknown) => void;
    vi.mocked(exportEdit).mockReturnValue(new Promise((_, r) => (fail = r)));
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel export" }));
    // one cancel, naming this export's ticket
    const ticket = vi.mocked(exportEdit).mock.calls[0][3];
    expect(cancelEditorExport).toHaveBeenCalledTimes(1);
    expect(cancelEditorExport).toHaveBeenCalledWith(ticket);
    expect(within(dialog).getByRole("status")).toHaveTextContent("Cancelling");
    await act(async () => fail({ kind: "invalidInput", message: "the export was cancelled" }));
    await waitFor(() => expect(within(dialog).getByRole("status")).toHaveTextContent("Export cancelled. Nothing was changed."));
    expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument();
  });

  it("exports replacing the original with that choice", async () => {
    vi.mocked(exportEdit).mockResolvedValue({ ...clip, durationMs: 20_000 });
    const { dialog, onExported } = await openDialog();
    await userEvent.click(within(dialog).getByRole("switch", { name: "Replace the original clip" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Export and replace" }));
    expect(exportEdit).toHaveBeenCalledWith(expect.anything(), "Run 2026-12-12 20-15-00", true, expect.any(Number));
    await waitFor(() => expect(onExported).toHaveBeenCalledWith(expect.objectContaining({ id: 7 }), { replaced: true, notNormalised: false }));
  });

  it("says a draft was restored; one Discard changes (next to it) asks first", async () => {
    render(<Editor clip={clip} onClose={() => {}} />);
    await screen.findByRole("group", { name: "Playback" });
    const notice = screen.getByText("Draft restored").closest("[role=status]") as HTMLElement;
    // The notice only tells; the header's own button discards (never two of the same side by side).
    expect(within(notice).queryByRole("button", { name: "Discard changes" })).not.toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Discard changes" })).toHaveLength(1);
    await userEvent.click(screen.getByRole("button", { name: "Discard changes" }));
    const confirm = screen.getByRole("alertdialog", { name: "Discard your changes?" });
    await userEvent.click(within(confirm).getByRole("button", { name: "Keep editing" }));
    expect(screen.getByText("/ 0:20.00")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Discard changes" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Discard changes" }));
    expect(screen.getByText("/ 0:30.00")).toBeInTheDocument();
    expect(screen.queryByText("Draft restored")).not.toBeInTheDocument();
  });

  it("says Finishing near the end rather than sitting at 99%", async () => {
    vi.mocked(exportEdit).mockReturnValue(new Promise(() => {}));
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    act(() => progress?.({ clipId: 7, fraction: 0.995, etaS: 0 }));
    expect(within(dialog).getByRole("status")).toHaveTextContent("Finishing");
  });

  it("shows normalising the loudness as the export's last, labelled phase", async () => {
    vi.mocked(exportEdit).mockReturnValue(new Promise(() => {}));
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    act(() => progress?.({ clipId: 7, fraction: 0.85, etaS: null, normalising: true }));
    expect(within(dialog).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "85");
    expect(within(dialog).getByRole("status")).toHaveTextContent("Normalising the loudness… 85%");
    act(() => progress?.({ clipId: 7, fraction: 0.995, etaS: null, normalising: true }));
    expect(within(dialog).getByRole("status")).toHaveTextContent("Normalising the loudness… 99%");
  });

  it("hands over that an export whose normalising phase ran came back not normalised", async () => {
    let finish!: (c: Clip) => void;
    vi.mocked(exportEdit).mockReturnValue(new Promise((r) => (finish = r)));
    const { dialog, onExported } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    act(() => progress?.({ clipId: 7, fraction: 0.85, etaS: null, normalising: true }));
    const result = { ...clip, id: 8, loudness: null };
    await act(async () => finish(result));
    expect(onExported).toHaveBeenCalledWith(result, { replaced: false, notNormalised: true });
  });

  it("a replace that could not recycle the original: kept as a new clip, said as such, then opens it", async () => {
    const message =
      '[export-kept-as-new] [clip 42] The original could not be moved to the Recycle Bin. The edit was saved as a new clip, "Run (2)".';
    vi.mocked(exportEdit).mockRejectedValue({ kind: "io", message });
    const onClose = vi.fn();
    render(<Editor clip={clip} onClose={onClose} />);
    await screen.findByRole("group", { name: "Playback" });
    await userEvent.click(screen.getByRole("button", { name: "Export" }));
    const dialog = screen.getByRole("dialog", { name: "Export the edit" });
    await userEvent.click(within(dialog).getByRole("switch", { name: "Replace the original clip" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Export and replace" }));
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("Saved as a new clip");
    expect(alert).toHaveTextContent('The edit was saved as a new clip, "Run (2)".');
    expect(alert).not.toHaveTextContent("[");
    expect(within(dialog).queryByRole("button", { name: "Export and replace" })).not.toBeInTheDocument();
    vi.mocked(discardEditorDraft).mockClear();
    await userEvent.click(within(dialog).getByRole("button", { name: "Open the new clip" }));
    await waitFor(() =>
      expect(onClose).toHaveBeenCalledWith({
        draftKept: false,
        keptAsNew: { message: 'The original could not be moved to the Recycle Bin. The edit was saved as a new clip, "Run (2)".', clipId: 42 },
      }),
    );
    // the backend drops the draft too; asking again is harmless
    expect(discardEditorDraft).toHaveBeenCalledWith(7);
  });

  it("matches the backend's markers: busy, cancelled, nothing to export (and never shows them)", async () => {
    const { dialog } = await openDialog();
    vi.mocked(exportEdit).mockRejectedValueOnce({ kind: "invalidInput", message: "[export-busy] Wait for another export to finish first." });
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    let alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("Another export is running");
    expect(alert).toHaveTextContent("Wait for another export to finish first.");
    expect(alert).not.toHaveTextContent("[");

    vi.mocked(exportEdit).mockRejectedValueOnce({ kind: "invalidInput", message: "[export-unchanged] Nothing has changed yet — there is nothing to export." });
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    await waitFor(() => expect(within(dialog).getByRole("alert")).toHaveTextContent("Nothing to export"));
    alert = within(dialog).getByRole("alert");
    expect(alert).toHaveTextContent("Nothing has changed yet — there is nothing to export.");

    // cancelled by the backend (e.g. from elsewhere): the quiet note, no error
    vi.mocked(exportEdit).mockRejectedValueOnce({ kind: "invalidInput", message: "[export-cancelled] The export was cancelled." });
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    await waitFor(() => expect(within(dialog).getByRole("status")).toHaveTextContent("Export cancelled. Nothing was changed."));
    expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument();
  });

  it("Cancel while the export is still starting stops it before the render (nothing is released or replaced)", async () => {
    let subscribed!: (stop: () => void) => void;
    vi.mocked(onEditorExportProgress).mockReturnValue(new Promise((r) => (subscribed = r)));
    vi.mocked(exportEdit).mockResolvedValue({ ...clip, id: 8 });
    const { dialog, onExported } = await openDialog();
    await userEvent.click(within(dialog).getByRole("switch", { name: "Replace the original clip" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Export and replace" }));
    expect(within(dialog).getByRole("status")).toHaveTextContent("Starting");
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel export" }));
    await act(async () => subscribed(() => {}));
    expect(exportEdit).not.toHaveBeenCalled();
    expect(onExported).not.toHaveBeenCalled();
    expect(within(dialog).getByRole("status")).toHaveTextContent("Export cancelled. Nothing was changed.");
    expect(document.querySelector("video")?.getAttribute("src")).toContain("asset.localhost"); // never released
    // back to the form, focus on the Export button
    expect(within(dialog).getByRole("button", { name: "Export and replace" })).toHaveFocus();
  });

  it("Cancel just after the export was asked for (before the backend runs it) still stops it, with one call", async () => {
    // The backend remembers a cancel for a ticket that has not started yet and stops that
    // export as soon as it starts; this export registers a moment after it was asked for.
    let asked: number | null = null;
    vi.mocked(exportEdit).mockImplementation(
      (_p, _n, _r, ticket) =>
        new Promise<Clip>((resolve, reject) => {
          setTimeout(() => (asked === ticket ? reject({ kind: "invalidInput", message: "[export-cancelled] The export was cancelled." }) : resolve({ ...clip, id: 8 })), 150);
        }),
    );
    vi.mocked(cancelEditorExport).mockImplementation(async (ticket) => {
      asked = ticket;
    });
    const { dialog, onExported } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    await waitFor(() => expect(exportEdit).toHaveBeenCalled());
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel export" }));
    await waitFor(() => expect(within(dialog).getByRole("status")).toHaveTextContent("Export cancelled. Nothing was changed."), {
      timeout: 2000,
    });
    expect(onExported).not.toHaveBeenCalled();
    // no polling: one cancel, and none later
    await act(() => new Promise((r) => setTimeout(r, 400)));
    expect(cancelEditorExport).toHaveBeenCalledTimes(1);
    expect(cancelEditorExport).toHaveBeenCalledWith(vi.mocked(exportEdit).mock.calls[0][3]);
  });

  it("gives every export its own ticket, so a cancel of one can never stop the next", async () => {
    const fails: ((e: unknown) => void)[] = [];
    vi.mocked(exportEdit).mockImplementation(() => new Promise<Clip>((_, reject) => fails.push(reject)));
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel export" }));
    await act(async () => fails[0]({ kind: "invalidInput", message: "[export-cancelled] The export was cancelled." }));
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "Export" })).toBeEnabled());
    // The next export starts at once (e.g. a second Enter).
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    await waitFor(() => expect(exportEdit).toHaveBeenCalledTimes(2));
    const [first, second] = vi.mocked(exportEdit).mock.calls.map((c) => c[3]);
    expect(second).toBeGreaterThan(first);
    await act(() => new Promise((r) => setTimeout(r, 300)));
    // the only cancel was for the first export's ticket
    expect(vi.mocked(cancelEditorExport).mock.calls).toEqual([[first]]);
    expect(within(dialog).getByRole("button", { name: "Cancel export" })).toBeEnabled();
  });

  it("says until when Cancel works (a replace that has begun finishing completes)", async () => {
    vi.mocked(exportEdit).mockReturnValue(new Promise(() => {}));
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("switch", { name: "Replace the original clip" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Export and replace" }));
    expect(dialog).toHaveTextContent("Cancel works until the new clip is being saved");
    expect(dialog).toHaveTextContent("the original is in the Recycle Bin");
  });

  it("a double-click on Export starts one export and cannot cancel it", async () => {
    vi.mocked(exportEdit).mockReturnValue(new Promise(() => {}));
    const { dialog } = await openDialog();
    const exportButton = within(dialog).getByRole("button", { name: "Export" });
    await userEvent.dblClick(exportButton);
    fireEvent.submit(nameField(dialog).closest("form")!);
    expect(exportEdit).toHaveBeenCalledTimes(1);
    expect(cancelEditorExport).not.toHaveBeenCalled();
    // where Export was there is now a disabled "Exporting…"
    expect(within(dialog).getByRole("button", { name: "Exporting…" })).toBeDisabled();
  });

  it("gives Cancel export the focus when the export starts", async () => {
    vi.mocked(exportEdit).mockReturnValue(new Promise(() => {}));
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    expect(within(dialog).getByRole("button", { name: "Cancel export" })).toHaveFocus();
  });

  it("keeps focus in the dialog during the export (Tab from outside comes back in)", async () => {
    vi.mocked(exportEdit).mockReturnValue(new Promise(() => {}));
    const { dialog } = await openDialog();
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    act(() => (document.activeElement as HTMLElement | null)?.blur());
    await userEvent.tab();
    expect(dialog.contains(document.activeElement)).toBe(true);
  });

  it("closes itself after a success when no owner takes the result", async () => {
    vi.mocked(exportEdit).mockResolvedValue({ ...clip, id: 8 });
    render(<Editor clip={clip} onClose={() => {}} />);
    await screen.findByRole("group", { name: "Playback" });
    await userEvent.click(screen.getByRole("button", { name: "Export" }));
    const dialog = screen.getByRole("dialog", { name: "Export the edit" });
    await userEvent.click(within(dialog).getByRole("button", { name: "Export" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Export the edit" })).not.toBeInTheDocument());
  });

  it("formats the time left", () => {
    expect(formatEta(null)).toBeNull();
    expect(formatEta(0.4)).toBe("almost done");
    expect(formatEta(42.1)).toBe("about 43 s left");
    expect(formatEta(185)).toBe("about 3 min left");
  });
});
