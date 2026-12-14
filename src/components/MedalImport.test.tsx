import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ImportPreview, ImportProgress, ImportSummary } from "../types";

let progressHandler: ((p: ImportProgress) => void) | null = null;
vi.mock("../api", () => ({
  medalDetect: vi.fn(),
  medalImportPreview: vi.fn(),
  medalImportStart: vi.fn(),
  medalImportCancel: vi.fn(async () => {}),
  pickFolder: vi.fn(),
  onMedalImportProgress: vi.fn(async (h: (p: ImportProgress) => void) => {
    progressHandler = h;
    return () => {
      progressHandler = null;
    };
  }),
}));

import { medalDetect, medalImportCancel, medalImportPreview, medalImportStart, onMedalImportProgress, pickFolder } from "../api";
import MedalImport, { resetMedalImportSession } from "./MedalImport";

const preview: ImportPreview = {
  folder: "D:\\Medal",
  indexFound: true,
  clips: 5,
  edits: 2,
  newClips: 4,
  newEdits: 1,
  games: 2,
  totalBytes: 2 * 1024 ** 3,
  freeBytes: 50 * 1024 ** 3,
  neededBytes: 4 * 1024 ** 3,
  alreadyImported: 1,
  cloudOnly: 3,
  missing: 0,
  skipped: [{ file: "late.mp4", reason: "still being written by Medal" }],
};

const summary: ImportSummary = {
  imported: 3,
  total: 5,
  edits: 2,
  importedEdits: 1,
  alreadyImported: 1,
  skipped: [{ file: "late.mp4", reason: "still being written by Medal" }],
  failed: [{ file: "big.mp4", reason: "could not be copied" }],
  cloudOnly: 3,
  missing: 0,
  indexFound: true,
  cancelled: false,
  notStarted: 0,
};

function deferred<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

describe("Import from Medal", () => {
  beforeEach(() => {
    vi.mocked(medalDetect).mockReset().mockResolvedValue("D:\\Medal");
    vi.mocked(medalImportPreview).mockReset().mockResolvedValue(preview);
    vi.mocked(medalImportStart).mockReset();
    vi.mocked(medalImportCancel).mockClear();
    vi.mocked(pickFolder).mockReset();
  });
  afterEach(() => {
    progressHandler = null;
    resetMedalImportSession();
  });

  it("is a labelled modal dialog that starts with Medal's folder filled in", async () => {
    render(<MedalImport onClose={() => {}} />);
    const dialog = screen.getByRole("dialog", { name: "Import from Medal" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
    const field = await screen.findByRole("textbox", { name: "Medal clips folder" });
    await waitFor(() => expect(field).toHaveValue("D:\\Medal"));
    expect(screen.getByText(/Found from Medal's settings/)).toBeInTheDocument();
    expect(screen.getByText(/Nothing in Medal's folder is changed/)).toBeInTheDocument();
  });

  it("lets the user browse or paste when Medal is not found", async () => {
    vi.mocked(medalDetect).mockResolvedValue(null);
    vi.mocked(pickFolder).mockResolvedValue("E:\\Old Medal");
    render(<MedalImport onClose={() => {}} />);
    expect(await screen.findByText(/Medal's folder was not found/)).toBeInTheDocument();
    const next = screen.getByRole("button", { name: "Next" });
    expect(next).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Browse" }));
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Medal clips folder" })).toHaveValue("E:\\Old Medal"));
    fireEvent.change(screen.getByRole("textbox", { name: "Medal clips folder" }), { target: { value: "F:\\Pasted" } });
    fireEvent.click(next);
    await waitFor(() => expect(medalImportPreview).toHaveBeenCalledWith("F:\\Pasted"));
  });

  it("previews counts, skipped files and the cloud-only advice", async () => {
    render(<MedalImport onClose={() => {}} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "Next" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    const region = await screen.findByRole("region", { name: "Import preview" });
    expect(within(region).getByText("4 new clips from 2 games (2.0 GB)")).toBeInTheDocument();
    expect(within(region).getByText("5 clips, of which 2 edits from Medal's Edits folder (1 new).")).toBeInTheDocument();
    expect(within(region).getByText(/3 clips are only in Medal's cloud and will not be imported/)).toBeInTheDocument();
    expect(screen.getByText("late.mp4")).toBeInTheDocument();
    expect(screen.getByText("still being written by Medal")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Import 4 clips" })).toBeEnabled();
  });

  it("shows a folder that cannot be used as an error and stays on the first step", async () => {
    vi.mocked(medalImportPreview).mockRejectedValue({ kind: "invalidInput", message: "[import-folder] That folder is inside the clips folder." });
    render(<MedalImport onClose={() => {}} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "Next" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("That folder is inside the clips folder.");
    expect(screen.getByRole("textbox", { name: "Medal clips folder" })).toBeInTheDocument();
  });

  it("imports with progress and Cancel, then keeps the summary until closed", async () => {
    const run = deferred<ImportSummary>();
    vi.mocked(medalImportStart).mockReturnValue(run.promise);
    const onClose = vi.fn();
    render(<MedalImport onClose={onClose} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "Next" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    fireEvent.click(await screen.findByRole("button", { name: "Import 4 clips" }));
    await waitFor(() => expect(medalImportStart).toHaveBeenCalledWith("D:\\Medal", true));
    expect(screen.getByText(/While a game is being recorded, copying runs at low priority/)).toBeInTheDocument();
    await waitFor(() => expect(progressHandler).not.toBeNull());

    act(() => progressHandler!({ done: 1, total: 4, bytesDone: 512 * 1024 ** 2, bytesTotal: 2 * 1024 ** 3 }));
    const bar = screen.getByRole("progressbar", { name: "Import progress" });
    expect(bar).toHaveAttribute("aria-valuenow", "25");
    expect(screen.getByText("Copying clip 2 of 4")).toBeInTheDocument();
    // Escape does not close the dialog during an import.
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel import" }));
    expect(medalImportCancel).toHaveBeenCalled();

    await act(async () => run.resolve(summary));
    const result = await screen.findByRole("heading", { name: "Imported 3 of 5 clips" });
    expect(result).toBeInTheDocument();
    const lists = screen.getByRole("region", { name: "Import summary" });
    expect(within(lists).getByText("5 clips, of which 2 edits from Medal's Edits folder (1 imported).")).toBeInTheDocument();
    expect(within(lists).getByText("1 already imported.")).toBeInTheDocument();
    expect(within(lists).getByText("1 skipped:")).toBeInTheDocument();
    expect(within(lists).getByText("1 failed:")).toBeInTheDocument();
    expect(within(lists).getByText("could not be copied")).toBeInTheDocument();
    expect(within(lists).getByText(/3 clips are only in Medal's cloud and were not imported — download them in Medal, then run the import again/)).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalled();
  });

  it("closes with Escape before and after an import", async () => {
    const onClose = vi.fn();
    render(<MedalImport onClose={onClose} />);
    await screen.findByRole("textbox", { name: "Medal clips folder" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps focus inside the dialog", async () => {
    render(
      <>
        <button type="button">outside</button>
        <MedalImport onClose={() => {}} />
      </>,
    );
    await waitFor(() => expect(screen.getByRole("button", { name: "Next" })).toBeEnabled());
    const dialog = screen.getByRole("dialog");
    expect(dialog.contains(document.activeElement)).toBe(true);
    for (let i = 0; i < 6; i++) {
      fireEvent.keyDown(dialog, { key: "Tab" });
      expect(dialog.contains(document.activeElement)).toBe(true);
    }
  });

  it("shows a refused import (no space, busy) as an error on the preview", async () => {
    vi.mocked(medalImportStart).mockRejectedValue({ kind: "invalidInput", message: "[import-busy] An import is already running." });
    render(<MedalImport onClose={() => {}} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "Next" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    fireEvent.click(await screen.findByRole("button", { name: "Import 4 clips" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("An import is already running.");
    expect(screen.getByRole("button", { name: "Import 4 clips" })).toBeInTheDocument();
  });

  async function startImport() {
    await waitFor(() => expect(screen.getByRole("button", { name: "Next" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    fireEvent.click(await screen.findByRole("button", { name: "Import 4 clips" }));
  }

  it("still finishes when progress cannot be followed", async () => {
    vi.mocked(onMedalImportProgress).mockRejectedValueOnce(new Error("no events"));
    vi.mocked(medalImportStart).mockResolvedValue(summary);
    render(<MedalImport onClose={() => {}} />);
    await startImport();
    expect(await screen.findByRole("heading", { name: "Imported 3 of 5 clips" })).toBeInTheDocument();
  });

  it("comes back to a running import when opened again, and shows its summary", async () => {
    const run = deferred<ImportSummary>();
    vi.mocked(medalImportStart).mockReturnValue(run.promise);
    const first = render(<MedalImport onClose={() => {}} />);
    await startImport();
    await waitFor(() => expect(progressHandler).not.toBeNull());
    // Settings goes away (navigation) while the import runs.
    first.unmount();
    act(() => progressHandler!({ done: 2, total: 4, bytesDone: 1024 ** 3, bytesTotal: 2 * 1024 ** 3 }));
    render(<MedalImport onClose={() => {}} />);
    expect(screen.getByRole("progressbar", { name: "Import progress" })).toHaveAttribute("aria-valuenow", "50");
    expect(screen.getByRole("button", { name: "Cancel import" })).toBeInTheDocument();
    expect(medalImportStart).toHaveBeenCalledTimes(1);
    await act(async () => run.resolve(summary));
    expect(await screen.findByRole("heading", { name: "Imported 3 of 5 clips" })).toBeInTheDocument();
  });

  it("keeps a summary that arrived while closed until it is seen", async () => {
    const run = deferred<ImportSummary>();
    vi.mocked(medalImportStart).mockReturnValue(run.promise);
    const first = render(<MedalImport onClose={() => {}} />);
    await startImport();
    first.unmount();
    await act(async () => run.resolve(summary));
    const onClose = vi.fn();
    const again = render(<MedalImport onClose={onClose} />);
    expect(await screen.findByRole("heading", { name: "Imported 3 of 5 clips" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    again.unmount();
    render(<MedalImport onClose={() => {}} />);
    expect(await screen.findByRole("textbox", { name: "Medal clips folder" })).toBeInTheDocument();
  });
});
