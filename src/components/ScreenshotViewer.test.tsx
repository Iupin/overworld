import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import type { Screenshot } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

vi.mock("../api", () => ({
  setScreenshotFavourite: vi.fn(),
  copyScreenshot: vi.fn(),
  revealScreenshot: vi.fn(),
  deleteScreenshots: vi.fn(),
}));

import { copyScreenshot, deleteScreenshots, revealScreenshot, setScreenshotFavourite } from "../api";
import ScreenshotViewer from "./ScreenshotViewer";

const shot: Screenshot = {
  id: 7,
  path: "D:\\Clips\\Ember Run\\Screenshots\\Sunset.png",
  gameId: "steam:1",
  gameName: "Ember Run",
  name: "Sunset",
  createdAt: 1_765_500_000,
  sizeBytes: 3_500_000,
  width: 2560,
  height: 1440,
  thumbnailPath: null,
  favourite: false,
};

function renderViewer(props: Partial<Parameters<typeof ScreenshotViewer>[0]> = {}) {
  const handlers = { onClose: vi.fn(), onChanged: vi.fn(), onDeleted: vi.fn() };
  const view = render(<ScreenshotViewer shot={shot} {...handlers} {...props} />);
  return { ...handlers, ...view };
}

describe("ScreenshotViewer", () => {
  beforeEach(() => {
    vi.mocked(setScreenshotFavourite).mockReset();
    vi.mocked(copyScreenshot).mockReset().mockResolvedValue(undefined);
    vi.mocked(revealScreenshot).mockReset().mockResolvedValue(undefined);
    vi.mocked(deleteScreenshots).mockReset();
  });

  it("shows the full image as a modal dialog with its name, game, size and the star, and takes the focus", () => {
    renderViewer();
    const dialog = screen.getByRole("dialog", { name: "Sunset" });
    expect(dialog).toHaveFocus();
    expect(screen.getByRole("img", { name: "Sunset" })).toHaveAttribute("src", `http://asset.localhost/${encodeURIComponent(shot.path)}?v=3500000`);
    expect(screen.getByRole("heading", { name: "Sunset" })).toBeInTheDocument();
    expect(screen.getByText(/Ember Run ·/)).toBeInTheDocument();
    expect(screen.getByText("2560 × 1440")).toBeInTheDocument();
    expect(screen.getByText("3.3 MB")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add Sunset to favourites" })).toBeInTheDocument();
  });

  it("closes on Escape and with Back", () => {
    const { onClose } = renderViewer();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("goes to the previous / next item with the arrows and the Left / Right keys, named for what they go to", () => {
    const onPrevious = vi.fn();
    const onNext = vi.fn();
    renderViewer({ onPrevious, onNext, previousLabel: "Previous clip", nextLabel: "Next screenshot" });
    fireEvent.click(screen.getByRole("button", { name: "Previous clip" }));
    fireEvent.click(screen.getByRole("button", { name: "Next screenshot" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(onPrevious).toHaveBeenCalledTimes(2);
    expect(onNext).toHaveBeenCalledTimes(2);
  });

  it("has no arrow at the ends, and the keys then do nothing", () => {
    const onNext = vi.fn();
    renderViewer({ onNext });
    expect(screen.queryByRole("button", { name: "Previous" })).not.toBeInTheDocument();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(onNext).not.toHaveBeenCalled();
  });

  it("does not go anywhere with the keys while a modifier is held or a menu is open", () => {
    const onNext = vi.fn();
    renderViewer({ onNext });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight", ctrlKey: true });
    const menu = document.createElement("div");
    menu.setAttribute("role", "menu");
    document.body.append(menu);
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    menu.remove();
    expect(onNext).not.toHaveBeenCalled();
  });

  it("puts the focus on the arrow it was reached with", () => {
    renderViewer({ onPrevious: () => {}, onNext: () => {}, arrivedBy: "next", nextLabel: "Next clip" });
    expect(screen.getByRole("button", { name: "Next clip" })).toHaveFocus();
  });

  it("stars it with the star, which is always there", async () => {
    vi.mocked(setScreenshotFavourite).mockResolvedValue({ ...shot, favourite: true });
    const { onChanged } = renderViewer();
    fireEvent.click(screen.getByRole("button", { name: "Add Sunset to favourites" }));
    await vi.waitFor(() => expect(onChanged).toHaveBeenCalledWith({ ...shot, favourite: true }));
  });

  it("copies the image and says so briefly", async () => {
    vi.useFakeTimers();
    try {
      renderViewer();
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Copy image" })));
      expect(copyScreenshot).toHaveBeenCalledWith(7);
      // Shown over the image, and said through the panel's status.
      expect(screen.getAllByText("Image copied")).toHaveLength(2);
      act(() => vi.advanceTimersByTime(3000));
      expect(screen.queryByText("Image copied")).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("says plainly when the image could not be copied", async () => {
    vi.mocked(copyScreenshot).mockRejectedValue({ kind: "io", message: "The clipboard is in use by another program" });
    renderViewer();
    fireEvent.click(screen.getByRole("button", { name: "Copy image" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not copy the image: The clipboard is in use by another program");
  });

  it("shows the file in its folder", () => {
    renderViewer();
    fireEvent.click(screen.getByRole("button", { name: "Show in folder" }));
    expect(revealScreenshot).toHaveBeenCalledWith(shot.path);
  });

  it("deletes after confirmation (Delete key or button) and hands over to its owner", async () => {
    vi.mocked(deleteScreenshots).mockResolvedValue([{ screenshotId: 7, deleted: true, reason: null, detail: null }]);
    const { onDeleted, onClose } = renderViewer();
    fireEvent.keyDown(document.activeElement!, { key: "Delete" });
    const confirm = screen.getByRole("group", { name: "Confirm delete" });
    expect(within(confirm).getByRole("button", { name: "Cancel" })).toHaveFocus();
    // Escape answers the question first.
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("group", { name: "Confirm delete" })).not.toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Confirm delete" })).getByRole("button", { name: "Delete" }));
    await vi.waitFor(() => expect(onDeleted).toHaveBeenCalledWith(7));
  });

  it("keeps the viewer and says why when the screenshot was not deleted", async () => {
    vi.mocked(deleteScreenshots).mockResolvedValue([{ screenshotId: 7, deleted: false, reason: "notRemoved", detail: "in use" }]);
    const { onDeleted } = renderViewer();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Confirm delete" })).getByRole("button", { name: "Delete" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not delete the screenshot: The screenshot was not deleted");
    expect(onDeleted).not.toHaveBeenCalled();
  });

  it("does not go to another item while the delete question is open", () => {
    const onNext = vi.fn();
    renderViewer({ onNext });
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    fireEvent.keyDown(document.body, { key: "ArrowRight" });
    expect(onNext).not.toHaveBeenCalled();
  });

  it("says plainly when the file cannot be shown", () => {
    renderViewer();
    fireEvent.error(screen.getByRole("img", { name: "Sunset" }));
    expect(screen.getByRole("alert")).toHaveTextContent(`This screenshot could not be shown: ${shot.path}`);
  });

  it("closes on a click on the empty background, not on the image", () => {
    const { onClose } = renderViewer();
    const img = screen.getByRole("img", { name: "Sunset" });
    fireEvent.pointerDown(img, { button: 0 });
    fireEvent.click(img);
    expect(onClose).not.toHaveBeenCalled();
    const dialog = screen.getByRole("dialog");
    fireEvent.pointerDown(dialog, { button: 0 });
    fireEvent.click(dialog);
    expect(onClose).toHaveBeenCalled();
  });
});
