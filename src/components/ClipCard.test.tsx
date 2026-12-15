import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { Clip } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));
vi.mock("../api", () => ({
  normaliseClip: vi.fn(async () => {}),
  normaliseQueue: vi.fn(async () => []),
  setOpenClip: vi.fn(async () => {}),
  onClipLoudness: vi.fn(async () => () => {}),
  // Game artwork for the icons: none cached (the default theme).
  getTheme: vi.fn(async () => ({ gameId: null, dominant: "#1b1d23", accent: "#7aa2f7", surface: "#111318", text: "#f2f2f2", heroPath: null, coverPath: null, logoPath: null })),
  deleteClip: vi.fn(),
  renameClip: vi.fn(),
  revealClip: vi.fn(),
  setClipTags: vi.fn(),
  setClipFavourite: vi.fn(),
}));

import { normaliseClip, setClipFavourite } from "../api";
import { receiveLoudnessEvent } from "../lib/loudness";
import { PREVIEW_DELAY_MS } from "../lib/preview";
import ClipCard from "./ClipCard";

const clip = (id: number, name: string): Clip => ({
  id,
  path: `D:\\Clips\\Game\\${name}.mp4`,
  gameId: "steam:1",
  gameName: "Game",
  name,
  createdAt: 1_765_500_000,
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: `C:\\Data\\thumbs\\${id}.jpg`,
  favourite: false,
  tags: [],
  tracks: [],
});

function renderCards(...clips: Clip[]) {
  return render(
    <>
      {clips.map((c) => (
        <ClipCard key={c.id} clip={c} allTags={[]} onOpen={() => {}} onChanged={() => {}} onDeleted={() => {}} />
      ))}
    </>,
  );
}

const thumb = (name: string) => screen.getByRole("button", { name: `Play ${name}` });
const previewIn = (name: string) =>
  screen.getByRole("article", { name }).querySelector<HTMLVideoElement>("video[data-preview]");

function hover(name: string, clientX = 0) {
  fireEvent.pointerEnter(thumb(name), { pointerType: "mouse", clientX });
  act(() => {
    vi.advanceTimersByTime(PREVIEW_DELAY_MS);
  });
}

describe("ClipCard hover preview", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("starts a muted preview after a short hover and lets go of it when the pointer leaves", () => {
    renderCards(clip(1, "Boss run"));
    fireEvent.pointerEnter(thumb("Boss run"), { pointerType: "mouse" });
    act(() => {
      vi.advanceTimersByTime(PREVIEW_DELAY_MS - 50);
    });
    expect(previewIn("Boss run")).toBeNull();
    act(() => {
      vi.advanceTimersByTime(50);
    });
    const video = previewIn("Boss run");
    expect(video).not.toBeNull();
    expect(video?.muted).toBe(true);
    expect(video?.getAttribute("src")).toBe(`http://asset.localhost/${encodeURIComponent("D:\\Clips\\Game\\Boss run.mp4")}?v=1000-30000`);
    // The thumbnail stays underneath until the video has a frame.
    expect(within(thumb("Boss run")).getByRole("presentation", { hidden: true })).toBeInTheDocument();

    fireEvent.pointerLeave(thumb("Boss run"));
    expect(previewIn("Boss run")).toBeNull();
    expect(video?.hasAttribute("src")).toBe(false);
  });

  it("previews a replaced file under a new URL (the same path, new bytes)", () => {
    // A replacing export puts the edit at the original's path: the webview must not reuse
    // the media it cached for the old file.
    const before = clip(1, "Boss run");
    const view = renderCards(before);
    hover("Boss run");
    const old = previewIn("Boss run")?.getAttribute("src");
    fireEvent.pointerLeave(thumb("Boss run"));
    view.rerender(
      <ClipCard clip={{ ...before, sizeBytes: 640, durationMs: 12_000 }} allTags={[]} onOpen={() => {}} onChanged={() => {}} onDeleted={() => {}} />,
    );
    hover("Boss run");
    const now = previewIn("Boss run")?.getAttribute("src");
    expect(now).toMatch(/\?v=640-12000$/);
    expect(now).not.toBe(old);
  });

  it("does not start when the pointer leaves before the delay", () => {
    renderCards(clip(1, "Boss run"));
    fireEvent.pointerEnter(thumb("Boss run"), { pointerType: "mouse" });
    fireEvent.pointerLeave(thumb("Boss run"));
    act(() => {
      vi.advanceTimersByTime(PREVIEW_DELAY_MS * 2);
    });
    expect(previewIn("Boss run")).toBeNull();
  });

  it("keeps at most one preview video alive", () => {
    renderCards(clip(1, "Boss run"), clip(2, "Chase"));
    hover("Boss run");
    expect(previewIn("Boss run")).not.toBeNull();
    hover("Chase");
    expect(previewIn("Chase")).not.toBeNull();
    expect(previewIn("Boss run")).toBeNull();
    expect(document.querySelectorAll("video")).toHaveLength(1);
  });

  it("scrubs to the pointer's position across the thumbnail", () => {
    renderCards(clip(1, "Boss run"));
    const button = thumb("Boss run");
    // The preview follows the pointer over the thumbnail's wrapper (the star and checkbox too).
    vi.spyOn(button.parentElement as HTMLElement, "getBoundingClientRect").mockReturnValue({ left: 100, width: 200, top: 0, height: 112 } as DOMRect);
    hover("Boss run", 100);
    const video = previewIn("Boss run") as HTMLVideoElement;
    Object.defineProperty(video, "readyState", { configurable: true, get: () => 4 });
    Object.defineProperty(video, "duration", { configurable: true, get: () => 30 });
    fireEvent.pointerMove(button, { clientX: 250 });
    act(() => {
      vi.advanceTimersByTime(20); // one animation frame
    });
    expect(video.currentTime).toBeCloseTo(22.5);
  });

  it("falls back to the thumbnail when the preview fails, and does not retry", () => {
    renderCards(clip(1, "Boss run"));
    hover("Boss run");
    fireEvent.error(previewIn("Boss run") as HTMLVideoElement);
    expect(previewIn("Boss run")).toBeNull();
    fireEvent.pointerLeave(thumb("Boss run"));
    hover("Boss run");
    expect(previewIn("Boss run")).toBeNull();
    expect(thumb("Boss run").querySelector("img")).not.toBeNull();
  });

  it("shows no preview when reduced motion is asked for", () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("reduce"), media: query }));
    try {
      renderCards(clip(1, "Boss run"));
      hover("Boss run");
      expect(previewIn("Boss run")).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("shows no preview while the window is hidden, and stops one when it hides", () => {
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    renderCards(clip(1, "Boss run"));
    hover("Boss run");
    expect(previewIn("Boss run")).toBeNull();
    fireEvent.pointerLeave(thumb("Boss run"));

    visibility.mockReturnValue("visible");
    hover("Boss run");
    expect(previewIn("Boss run")).not.toBeNull();
    visibility.mockReturnValue("hidden");
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(previewIn("Boss run")).toBeNull();
  });

  it("plays the preview when the card gets keyboard focus", () => {
    renderCards(clip(1, "Boss run"));
    const card = screen.getByRole("article", { name: "Boss run" });
    const matches = Element.prototype.matches;
    vi.spyOn(Element.prototype, "matches").mockImplementation(function (this: Element, selector: string) {
      return selector === ":focus-visible" ? this === card : matches.call(this, selector);
    });
    act(() => card.focus());
    act(() => {
      vi.advanceTimersByTime(PREVIEW_DELAY_MS);
    });
    const video = previewIn("Boss run");
    expect(video).not.toBeNull();
    expect(video?.autoplay).toBe(true);
    expect(video?.loop).toBe(true);
    act(() => card.blur());
    expect(previewIn("Boss run")).toBeNull();
  });

  it("stops the preview when the card is clicked", () => {
    renderCards(clip(1, "Boss run"));
    hover("Boss run");
    fireEvent.pointerDown(thumb("Boss run"));
    expect(previewIn("Boss run")).toBeNull();
  });
});

describe("ClipCard for a clip imported from Medal", () => {
  const menuFor = (c: Clip, onEdit?: () => void) => {
    render(<ClipCard clip={c} allTags={[]} onOpen={() => {}} onEdit={onEdit} onChanged={() => {}} onDeleted={() => {}} />);
    fireEvent.contextMenu(screen.getByRole("article", { name: c.name }));
    return screen.getByRole("menu");
  };

  it("carries the Imported from Medal mark", () => {
    render(<ClipCard clip={{ ...clip(5, "Old run"), origin: "medal" }} allTags={[]} onOpen={() => {}} onChanged={() => {}} onDeleted={() => {}} />);
    expect(within(screen.getByRole("article", { name: "Old run" })).getByText("Imported from Medal")).toBeInTheDocument();
  });

  it("has no Edit item, while an Overworld clip has one", () => {
    const imported = menuFor({ ...clip(5, "Old run"), origin: "medal" }, () => {});
    expect(within(imported).queryByRole("menuitem", { name: "Edit" })).not.toBeInTheDocument();
    expect(within(imported).getByRole("menuitem", { name: "Rename" })).toBeInTheDocument();
  });

  it("an Overworld clip has no mark and keeps Edit", () => {
    const own = menuFor(clip(6, "New run"), () => {});
    expect(within(own).getByRole("menuitem", { name: "Edit" })).toBeInTheDocument();
    expect(screen.queryByText("Imported from Medal")).not.toBeInTheDocument();
  });
});

describe("ClipCard loudness normalisation", () => {
  const withSound = (id: number, name: string): Clip => ({ ...clip(id, name), tracks: [{ index: 1, label: "Game", inMix: true }] });
  const menuFor = (c: Clip) => {
    render(<ClipCard clip={c} allTags={[]} onOpen={() => {}} onChanged={() => {}} onDeleted={() => {}} />);
    fireEvent.contextMenu(screen.getByRole("article", { name: c.name }));
    return screen.getByRole("menu");
  };
  afterEach(() => receiveLoudnessEvent({ clipId: 8, phase: "dropped", message: null, asked: false }));

  it("offers Normalise loudness for a clip not normalised yet and queues it when chosen", async () => {
    const menu = menuFor(withSound(8, "Quiet run"));
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Normalise loudness" }));
    await vi.waitFor(() => expect(normaliseClip).toHaveBeenCalledWith(8, false));
  });

  it("does not offer it for a normalised clip, or one without sound", () => {
    const normalised = menuFor({ ...withSound(8, "Done run"), loudness: { beforeLufs: -30, afterLufs: -23 } });
    expect(within(normalised).queryByRole("menuitem", { name: "Normalise loudness" })).not.toBeInTheDocument();
    fireEvent.keyDown(normalised, { key: "Escape" });
  });

  it("shows Normalising… while the clip is queued, and takes the item away meanwhile", () => {
    render(<ClipCard clip={withSound(8, "Busy run")} allTags={[]} onOpen={() => {}} onChanged={() => {}} onDeleted={() => {}} />);
    const card = screen.getByRole("article", { name: "Busy run" });
    expect(within(card).queryByText("Normalising…")).not.toBeInTheDocument();
    act(() => receiveLoudnessEvent({ clipId: 8, phase: "queued", message: null, asked: false }));
    expect(within(card).getByText("Normalising…")).toBeInTheDocument();
    fireEvent.contextMenu(card);
    expect(within(screen.getByRole("menu")).queryByRole("menuitem", { name: "Normalise loudness" })).not.toBeInTheDocument();
    act(() => receiveLoudnessEvent({ clipId: 8, phase: "done", message: null, asked: false }));
    expect(within(card).queryByText("Normalising…")).not.toBeInTheDocument();
  });
});

describe("ClipCard favourite star", () => {
  beforeEach(() => {
    vi.mocked(setClipFavourite).mockReset();
  });

  const renderOne = (c: Clip, over: { onOpen?: () => void; onChanged?: (c: Clip) => void } = {}) =>
    render(<ClipCard clip={c} allTags={[]} onOpen={over.onOpen ?? (() => {})} onChanged={over.onChanged ?? (() => {})} onDeleted={() => {}} />);
  const star = (name: string) =>
    within(screen.getByRole("article", { name })).getByRole("button", { name: /favourites$/ });

  it("is named for what it does and for its clip, with a tooltip, and no filled mark while not a favourite", () => {
    renderOne(clip(1, "Boss run"));
    const button = star("Boss run");
    expect(button).toHaveAccessibleName("Add Boss run to favourites");
    expect(button).toHaveAttribute("data-tip", "Add to favourites");
    expect(button).not.toHaveClass("is-on");
  });

  it("shows a favourite's filled star at all times", () => {
    renderOne({ ...clip(1, "Boss run"), favourite: true });
    const button = star("Boss run");
    expect(button).toHaveAccessibleName("Remove Boss run from favourites");
    expect(button).toHaveClass("is-on");
    expect(button).toHaveAttribute("data-tip", "Remove from favourites");
  });

  it("toggles the favourite without opening the clip, and hands the clip on", async () => {
    const onOpen = vi.fn();
    const onChanged = vi.fn();
    const starred = { ...clip(1, "Boss run"), favourite: true };
    vi.mocked(setClipFavourite).mockResolvedValue(starred);
    renderOne(clip(1, "Boss run"), { onOpen, onChanged });
    fireEvent.click(star("Boss run"));
    await vi.waitFor(() => expect(onChanged).toHaveBeenCalledWith(starred));
    expect(setClipFavourite).toHaveBeenCalledWith(1, true);
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("takes it away again", async () => {
    vi.mocked(setClipFavourite).mockResolvedValue(clip(1, "Boss run"));
    renderOne({ ...clip(1, "Boss run"), favourite: true });
    fireEvent.click(star("Boss run"));
    await vi.waitFor(() => expect(setClipFavourite).toHaveBeenCalledWith(1, false));
  });

  it("says when it could not be changed", async () => {
    vi.mocked(setClipFavourite).mockImplementation(async () => {
      throw { kind: "io", message: "database is locked" };
    });
    renderOne(clip(1, "Boss run"));
    fireEvent.click(star("Boss run"));
    expect(await screen.findByRole("alert")).toHaveTextContent("database is locked");
  });

  it("does not stop the hover preview when pressed", () => {
    vi.useFakeTimers();
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    try {
      renderOne(clip(1, "Boss run"));
      hover("Boss run");
      expect(previewIn("Boss run")).not.toBeNull();
      fireEvent.pointerDown(star("Boss run"));
      expect(previewIn("Boss run")).not.toBeNull();
    } finally {
      vi.useRealTimers();
      vi.restoreAllMocks();
    }
  });

  it("is in the context menu as Add to / Remove from favourites", async () => {
    vi.mocked(setClipFavourite).mockResolvedValue({ ...clip(1, "Boss run"), favourite: true });
    renderOne(clip(1, "Boss run"));
    fireEvent.contextMenu(screen.getByRole("article", { name: "Boss run" }));
    fireEvent.click(within(screen.getByRole("menu")).getByRole("menuitem", { name: "Add to favourites" }));
    await vi.waitFor(() => expect(setClipFavourite).toHaveBeenCalledWith(1, true));
  });

  it("offers Remove from favourites for a favourite", () => {
    renderOne({ ...clip(1, "Boss run"), favourite: true });
    fireEvent.contextMenu(screen.getByRole("article", { name: "Boss run" }));
    expect(within(screen.getByRole("menu")).getByRole("menuitem", { name: "Remove from favourites" })).toBeInTheDocument();
  });
});

describe("ClipCard selection", () => {
  function renderSelectable(over: { selected?: boolean; selecting?: boolean } = {}) {
    const onOpen = vi.fn();
    const onSelect = vi.fn();
    const onDeleteSelection = vi.fn();
    render(
      <ClipCard
        clip={clip(1, "Boss run")}
        allTags={[]}
        onOpen={onOpen}
        onChanged={() => {}}
        onDeleted={() => {}}
        selected={over.selected ?? false}
        selecting={over.selecting ?? false}
        onSelect={onSelect}
        onDeleteSelection={onDeleteSelection}
      />,
    );
    return { onOpen, onSelect, onDeleteSelection, card: screen.getByRole("article", { name: "Boss run" }) };
  }

  it("has a checkbox for the clip, checked when selected", () => {
    const { card } = renderSelectable({ selected: true, selecting: true });
    expect(within(card).getByRole("checkbox", { name: "Select Boss run" })).toBeChecked();
    expect(card).toHaveClass("is-selected", "is-selecting");
  });

  it("toggles with the checkbox, and selects a range with Shift on it", () => {
    const { card, onSelect } = renderSelectable();
    const box = within(card).getByRole("checkbox", { name: "Select Boss run" });
    fireEvent.click(box);
    fireEvent.click(box, { shiftKey: true });
    expect(onSelect.mock.calls).toEqual([[1, "toggle"], [1, "range"]]);
  });

  it("toggles once for a click anywhere in the checkbox's box, the box itself or around it", () => {
    for (const over of [{ selecting: true }, { selecting: false }]) {
      for (const ctrlKey of [false, true]) {
        const { card, onSelect } = renderSelectable(over);
        const box = within(card).getByRole("checkbox", { name: "Select Boss run" });
        const label = box.closest("label")!;
        fireEvent.click(label, { ctrlKey });
        expect(onSelect.mock.calls, `label, ${JSON.stringify({ ...over, ctrlKey })}`).toEqual([[1, "toggle"]]);
        onSelect.mockClear();
        fireEvent.click(box, { ctrlKey });
        expect(onSelect.mock.calls, `box, ${JSON.stringify({ ...over, ctrlKey })}`).toEqual([[1, "toggle"]]);
        cleanup();
      }
    }
  });

  it("asks to delete the whole selection on Delete while clips are selected", () => {
    const { card, onDeleteSelection } = renderSelectable({ selected: true, selecting: true });
    fireEvent.keyDown(card, { key: "Delete" });
    expect(onDeleteSelection).toHaveBeenCalledTimes(1);
    expect(within(card).queryByRole("group", { name: "Confirm delete" })).toBeNull();
    cleanup();
    // Without a selection it asks about this clip, as before.
    const single = renderSelectable();
    fireEvent.keyDown(single.card, { key: "Delete" });
    expect(single.onDeleteSelection).not.toHaveBeenCalled();
    expect(within(single.card).getByRole("group", { name: "Confirm delete" })).toBeInTheDocument();
  });

  it("toggles on Ctrl+click and selects a range on Shift+click, without opening", () => {
    const { onOpen, onSelect } = renderSelectable();
    fireEvent.click(thumb("Boss run"), { ctrlKey: true });
    fireEvent.click(thumb("Boss run"), { shiftKey: true });
    expect(onSelect.mock.calls).toEqual([[1, "toggle"], [1, "range"]]);
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("opens on a plain click without a selection, and toggles instead while one exists", () => {
    const first = renderSelectable();
    fireEvent.click(thumb("Boss run"));
    expect(first.onOpen).toHaveBeenCalledTimes(1);
    expect(first.onSelect).not.toHaveBeenCalled();
    cleanup();
    const second = renderSelectable({ selecting: true });
    fireEvent.click(within(second.card).getByRole("button", { name: "Play Boss run" }));
    expect(second.onOpen).not.toHaveBeenCalled();
    expect(second.onSelect).toHaveBeenCalledWith(1, "toggle");
  });

  it("toggles on a plain click on the card's empty space while a selection exists", () => {
    const { card, onSelect, onOpen } = renderSelectable({ selecting: true });
    fireEvent.click(card);
    expect(onSelect).toHaveBeenCalledWith(1, "toggle");
    expect(onOpen).not.toHaveBeenCalled();
  });
});
