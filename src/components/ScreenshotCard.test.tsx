import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Screenshot } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

vi.mock("../api", () => ({
  getTheme: vi.fn(async () => ({ gameId: null, dominant: "#1b1d23", accent: "#7aa2f7", surface: "#111318", text: "#f2f2f2", heroPath: null, coverPath: null, logoPath: null })),
  renameScreenshot: vi.fn(),
  setScreenshotFavourite: vi.fn(),
  copyScreenshot: vi.fn(),
  revealScreenshot: vi.fn(),
  deleteScreenshots: vi.fn(),
}));

import { copyScreenshot, deleteScreenshots, renameScreenshot, revealScreenshot, setScreenshotFavourite } from "../api";
import ScreenshotCard from "./ScreenshotCard";
import ToastHost from "./ToastHost";

const shot: Screenshot = {
  id: 7,
  path: "D:\\Clips\\Ember Run\\Screenshots\\Ember Run 2026-12-12 20-15-00.png",
  gameId: "steam:1",
  gameName: "Ember Run",
  name: "Sunset",
  createdAt: 1_765_500_000,
  sizeBytes: 2_000_000,
  width: 2560,
  height: 1440,
  thumbnailPath: "C:\\Data\\thumbs\\shot-7.jpg",
  favourite: false,
};

function renderCard(over: Partial<Screenshot> = {}, props: Partial<Parameters<typeof ScreenshotCard>[0]> = {}) {
  const handlers = { onOpen: vi.fn(), onChanged: vi.fn(), onDeleted: vi.fn(), onSelect: vi.fn(), onDeleteSelection: vi.fn() };
  render(
    <>
      <ScreenshotCard shot={{ ...shot, ...over }} {...handlers} {...props} />
      <ToastHost />
    </>,
  );
  return handlers;
}

const card = () => screen.getByRole("article", { name: "Sunset" });

describe("ScreenshotCard", () => {
  beforeEach(() => {
    vi.mocked(renameScreenshot).mockReset();
    vi.mocked(setScreenshotFavourite).mockReset();
    vi.mocked(copyScreenshot).mockReset().mockResolvedValue(undefined);
    vi.mocked(revealScreenshot).mockReset().mockResolvedValue(undefined);
    vi.mocked(deleteScreenshots).mockReset();
  });

  it("shows the thumbnail, never the full PNG, with a camera badge, the game, the date and the size", () => {
    renderCard();
    const img = within(card()).getByRole("button", { name: "Open Sunset" }).querySelector("img");
    expect(img).toHaveAttribute("src", `http://asset.localhost/${encodeURIComponent(shot.thumbnailPath!)}?v=2000000`);
    expect(document.querySelector(`img[src*="${encodeURIComponent(".png")}"]`)).toBeNull();
    expect(within(card()).getByTestId("screenshot-badge")).toHaveTextContent("Screenshot");
    expect(within(card()).getByText("Ember Run")).toBeInTheDocument();
    expect(within(card()).getByText("2560 × 1440")).toBeInTheDocument();
  });

  it("shows a neutral placeholder until the thumbnail exists", () => {
    renderCard({ thumbnailPath: null });
    expect(within(card()).getByRole("button", { name: "Open Sunset" }).querySelector("img")).toBeNull();
    expect(card().querySelector(".ow-thumb-fallback")).not.toBeNull();
  });

  it("opens from the thumbnail and with Enter on the card", () => {
    const { onOpen } = renderCard();
    fireEvent.click(screen.getByRole("button", { name: "Open Sunset" }));
    card().focus();
    fireEvent.keyDown(card(), { key: "Enter" });
    expect(onOpen.mock.calls).toEqual([[7], [7]]);
  });

  it("offers Open, Rename, Favourite, Copy image, Show in folder and Delete, and nothing for videos", () => {
    renderCard();
    fireEvent.contextMenu(screen.getByRole("button", { name: "Open Sunset" }));
    const menu = screen.getByRole("menu");
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual([
      "Open",
      "Rename",
      "Add to favourites",
      "Copy image",
      "Show in folder",
      "Delete",
    ]);
  });

  it("renames inline on Enter, and shows the backend's error in plain words", async () => {
    const user = userEvent.setup();
    const { onChanged } = renderCard();
    vi.mocked(renameScreenshot).mockRejectedValueOnce({ kind: "invalidInput", message: "A file with that name already exists" });
    await user.click(screen.getByRole("button", { name: "Sunset" }));
    const input = screen.getByRole("textbox", { name: "Screenshot name" });
    await user.clear(input);
    await user.type(input, "Dusk{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("A file with that name already exists");
    // The field closed with the old name; the reason stays.
    expect(screen.queryByRole("textbox", { name: "Screenshot name" })).not.toBeInTheDocument();
    expect(onChanged).not.toHaveBeenCalled();
    vi.mocked(renameScreenshot).mockResolvedValueOnce({ ...shot, name: "Dusk" });
    await user.click(screen.getByRole("button", { name: "Sunset" }));
    await user.clear(screen.getByRole("textbox", { name: "Screenshot name" }));
    await user.type(screen.getByRole("textbox", { name: "Screenshot name" }), "Dusk{Enter}");
    expect(renameScreenshot).toHaveBeenLastCalledWith(7, "Dusk");
    await vi.waitFor(() => expect(onChanged).toHaveBeenCalledWith({ ...shot, name: "Dusk" }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("renames when the field loses the focus, and Escape keeps the old name", async () => {
    const user = userEvent.setup();
    const { onChanged } = renderCard();
    vi.mocked(renameScreenshot).mockResolvedValue({ ...shot, name: "Dusk" });
    await user.click(screen.getByRole("button", { name: "Sunset" }));
    await user.keyboard("{Control>}a{/Control}Dawn{Escape}");
    expect(screen.queryByRole("textbox", { name: "Screenshot name" })).not.toBeInTheDocument();
    expect(renameScreenshot).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Sunset" }));
    await user.keyboard("{Control>}a{/Control}Dusk");
    await user.tab();
    expect(renameScreenshot).toHaveBeenCalledTimes(1);
    expect(renameScreenshot).toHaveBeenCalledWith(7, "Dusk");
    await vi.waitFor(() => expect(onChanged).toHaveBeenCalledWith({ ...shot, name: "Dusk" }));
  });

  it("stars it with the star", async () => {
    vi.mocked(setScreenshotFavourite).mockResolvedValue({ ...shot, favourite: true });
    const { onChanged } = renderCard();
    fireEvent.click(screen.getByRole("button", { name: "Add Sunset to favourites" }));
    await vi.waitFor(() => expect(onChanged).toHaveBeenCalledWith({ ...shot, favourite: true }));
    expect(setScreenshotFavourite).toHaveBeenCalledWith(7, true);
  });

  it("copies the image and says so briefly", async () => {
    renderCard();
    fireEvent.contextMenu(screen.getByRole("button", { name: "Open Sunset" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Copy image" }));
    expect(copyScreenshot).toHaveBeenCalledWith(7);
    expect(await screen.findByText("Image copied")).toBeInTheDocument();
  });

  it("says why the image could not be copied", async () => {
    vi.mocked(copyScreenshot).mockRejectedValue({ kind: "io", message: "The clipboard is in use by another program" });
    renderCard();
    fireEvent.contextMenu(screen.getByRole("button", { name: "Open Sunset" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Copy image" }));
    expect(await screen.findByText("Could not copy the image")).toBeInTheDocument();
    expect(screen.getByText("The clipboard is in use by another program")).toBeInTheDocument();
  });

  it("shows the file in its folder", () => {
    renderCard();
    fireEvent.click(within(card()).getByRole("button", { name: "Show in folder" }));
    expect(revealScreenshot).toHaveBeenCalledWith(shot.path);
  });

  it("deletes only after confirmation", async () => {
    vi.mocked(deleteScreenshots).mockResolvedValue([{ screenshotId: 7, deleted: true, reason: null, detail: null }]);
    const { onDeleted } = renderCard();
    fireEvent.click(within(card()).getByRole("button", { name: "Delete" }));
    expect(deleteScreenshots).not.toHaveBeenCalled();
    const confirm = within(card()).getByRole("group", { name: "Confirm delete" });
    expect(confirm).toHaveTextContent("Delete this screenshot?");
    fireEvent.click(within(confirm).getByRole("button", { name: "Delete" }));
    await vi.waitFor(() => expect(onDeleted).toHaveBeenCalledWith(7));
    expect(deleteScreenshots).toHaveBeenCalledWith([7]);
  });

  it("keeps the card and says why when the screenshot was not deleted", async () => {
    vi.mocked(deleteScreenshots).mockResolvedValue([{ screenshotId: 7, deleted: false, reason: "notRemoved", detail: "the file is in use" }]);
    const { onDeleted } = renderCard();
    fireEvent.click(within(card()).getByRole("button", { name: "Delete" }));
    await act(async () => fireEvent.click(within(within(card()).getByRole("group", { name: "Confirm delete" })).getByRole("button", { name: "Delete" })));
    expect(await screen.findByRole("alert")).toHaveTextContent("The screenshot was not deleted: it could not go to the Recycle Bin (the file is in use).");
    expect(onDeleted).not.toHaveBeenCalled();
  });

  it("asks to delete with the Delete key, or asks about the selection while items are selected", () => {
    const first = renderCard();
    card().focus();
    fireEvent.keyDown(card(), { key: "Delete" });
    expect(within(card()).getByRole("group", { name: "Confirm delete" })).toBeInTheDocument();
    expect(first.onDeleteSelection).not.toHaveBeenCalled();
  });

  it("asks about the selection with the Delete key while items are selected", () => {
    const { onDeleteSelection } = renderCard({}, { selecting: true });
    fireEvent.keyDown(card(), { key: "Delete" });
    expect(onDeleteSelection).toHaveBeenCalled();
  });

  it("selects with Ctrl+click, Shift+click and its checkbox, and a plain click toggles while selecting", () => {
    const { onSelect, onOpen } = renderCard({}, { selecting: true });
    fireEvent.click(screen.getByRole("button", { name: "Open Sunset" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Select Sunset" }));
    fireEvent.click(screen.getByRole("button", { name: "Open Sunset" }), { shiftKey: true });
    expect(onSelect.mock.calls).toEqual([
      [7, "toggle"],
      [7, "toggle"],
      [7, "range"],
    ]);
    expect(onOpen).not.toHaveBeenCalled();
  });
});
