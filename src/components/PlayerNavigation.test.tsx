// The Player's previous / next clip arrows and keys, and its favourite star. (The order they
// follow is the Library's; see LibraryQol.test.tsx.)

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { useState } from "react";
import type { Clip } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));
vi.mock("../api", () => ({
  normaliseClip: vi.fn(async () => {}),
  normaliseQueue: vi.fn(async () => []),
  setOpenClip: vi.fn(async () => {}),
  onClipLoudness: vi.fn(async () => () => {}),
  setClipMix: vi.fn(),
  deleteClip: vi.fn(),
  revealClip: vi.fn(),
  trimClip: vi.fn(),
  editorHasDraft: vi.fn(async () => false),
  setClipFavourite: vi.fn(),
}));

import { setClipFavourite, trimClip } from "../api";
import Player from "./Player";

const clip: Clip = {
  id: 7,
  path: "D:\\Clips\\Lantern Deep\\Lantern Deep 2026-12-12 20-15-00.mp4",
  gameId: "steam:4100010",
  gameName: "Lantern Deep",
  name: "Lantern Deep 2026-12-12 20-15-00",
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

function Harness({
  onPrevious,
  onNext,
  arrivedBy,
  initial = clip,
}: {
  onPrevious?: () => void;
  onNext?: () => void;
  arrivedBy?: "previous" | "next";
  initial?: Clip;
}) {
  const [current, setCurrent] = useState(initial);
  return (
    <Player
      clip={current}
      onClose={() => {}}
      onChanged={setCurrent}
      onEdit={() => {}}
      onPrevious={onPrevious}
      onNext={onNext}
      arrivedBy={arrivedBy}
    />
  );
}

const previousButton = () => screen.queryByRole("button", { name: "Previous clip" });
const nextButton = () => screen.queryByRole("button", { name: "Next clip" });

beforeEach(() => {
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(async () => {});
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe("Player previous / next", () => {
  it("has no arrows without a clip on that side", () => {
    render(<Harness />);
    expect(previousButton()).toBeNull();
    expect(nextButton()).toBeNull();
  });

  it("goes to the previous and next clip with the arrows, which carry tooltips", async () => {
    const onPrevious = vi.fn();
    const onNext = vi.fn();
    const user = userEvent.setup();
    render(<Harness onPrevious={onPrevious} onNext={onNext} />);
    expect(previousButton()).toHaveAttribute("data-tip", "Previous clip");
    expect(nextButton()).toHaveAttribute("data-tip", "Next clip");
    await user.click(previousButton()!);
    await user.click(nextButton()!);
    expect(onPrevious).toHaveBeenCalledTimes(1);
    expect(onNext).toHaveBeenCalledTimes(1);
  });

  it("hides the arrow at the first or last clip (no wrap-around)", () => {
    render(<Harness onNext={() => {}} />);
    expect(previousButton()).toBeNull();
    expect(nextButton()).toBeInTheDocument();
  });

  it("goes with the plain Left and Right keys", () => {
    const onPrevious = vi.fn();
    const onNext = vi.fn();
    render(<Harness onPrevious={onPrevious} onNext={onNext} />);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowLeft" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(onPrevious).toHaveBeenCalledTimes(1);
    expect(onNext).toHaveBeenCalledTimes(1);
  });

  it("ignores the keys with a modifier", () => {
    const onNext = vi.fn();
    render(<Harness onNext={onNext} />);
    for (const mod of ["ctrlKey", "altKey", "shiftKey", "metaKey"]) {
      fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight", [mod]: true });
    }
    expect(onNext).not.toHaveBeenCalled();
  });

  it("leaves the keys to the timeline's handles and position, the sliders and the switches", async () => {
    const onNext = vi.fn();
    const onPrevious = vi.fn();
    const user = userEvent.setup();
    render(<Harness onNext={onNext} onPrevious={onPrevious} />);
    for (const name of ["Trim start", "Trim end", "Position"]) {
      const slider = screen.getByRole("slider", { name });
      slider.focus();
      await user.keyboard("{ArrowRight}{ArrowLeft}");
    }
    screen.getByRole("checkbox", { name: "Game" }).focus();
    await user.keyboard("{ArrowRight}");
    const volume = screen.getByRole("slider", { name: "Volume" });
    volume.focus();
    await user.keyboard("{ArrowLeft}");
    expect(onNext).not.toHaveBeenCalled();
    expect(onPrevious).not.toHaveBeenCalled();
  });

  it("does not go while a context menu or another dialog is open", () => {
    const onNext = vi.fn();
    render(
      <>
        <Harness onNext={onNext} />
        <div role="menu" aria-label="Some menu" />
      </>,
    );
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(onNext).not.toHaveBeenCalled();
  });

  it("does not go while the delete confirmation is open", async () => {
    const onNext = vi.fn();
    const user = userEvent.setup();
    render(<Harness onNext={onNext} />);
    await user.click(screen.getByRole("button", { name: "Delete" }));
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(onNext).not.toHaveBeenCalled();
    expect(nextButton()).toHaveAttribute("aria-disabled", "true");
  });

  it("refuses while the clip is busy (a trim runs), then goes again", async () => {
    let finish!: (c: Clip) => void;
    vi.mocked(trimClip).mockReturnValue(new Promise((resolve) => (finish = resolve)));
    const onNext = vi.fn();
    const user = userEvent.setup();
    render(<Harness onNext={onNext} />);
    screen.getByRole("slider", { name: "Trim start" }).focus();
    await user.keyboard("{Shift>}{ArrowRight}{ArrowRight}{/Shift}");
    await user.click(screen.getByRole("button", { name: /^Trim to / }));
    expect(nextButton()).toHaveAttribute("aria-disabled", "true");
    await user.click(nextButton()!);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(onNext).not.toHaveBeenCalled();
    await act(async () => finish({ ...clip, durationMs: 28_000 }));
    expect(nextButton()).not.toHaveAttribute("aria-disabled", "true");
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    expect(onNext).toHaveBeenCalledTimes(1);
  });

  it("asks before leaving a trim selection that was not applied", async () => {
    const onNext = vi.fn();
    const user = userEvent.setup();
    render(<Harness onNext={onNext} />);
    screen.getByRole("slider", { name: "Trim start" }).focus();
    await user.keyboard("{Shift>}{ArrowRight}{ArrowRight}{/Shift}");
    await user.click(nextButton()!);
    const ask = screen.getByRole("group", { name: "Leave the trim selection" });
    expect(ask).toHaveTextContent("Your trim selection is not applied");
    expect(onNext).not.toHaveBeenCalled();
    // Stay keeps everything as it was; the focus is on it.
    expect(within(ask).getByRole("button", { name: "Stay" })).toHaveFocus();
    await user.click(within(ask).getByRole("button", { name: "Stay" }));
    expect(screen.queryByRole("group", { name: "Leave the trim selection" })).toBeNull();
    expect(onNext).not.toHaveBeenCalled();
    // The key asks the same; going on goes.
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "ArrowRight" });
    await user.click(screen.getByRole("button", { name: "Go to the next clip" }));
    expect(onNext).toHaveBeenCalledTimes(1);
  });

  it("puts the focus on the arrow it arrived by and says which clip this is", async () => {
    render(<Harness onPrevious={() => {}} onNext={() => {}} arrivedBy="next" />);
    expect(nextButton()).toHaveFocus();
    expect(await screen.findByText(`Next clip: ${clip.name}`)).toBeInTheDocument();
  });

  it("shows the arrows at once when it arrived by one (the pointer is still over the video)", () => {
    vi.useFakeTimers();
    try {
      render(<Harness onPrevious={() => {}} onNext={() => {}} arrivedBy="next" />);
      const frame = screen.getByTestId("video-frame");
      expect(frame).toHaveClass("is-pointer-active");
      // They go when the pointer rests, as after any movement.
      act(() => {
        vi.advanceTimersByTime(2600);
      });
      expect(frame).not.toHaveClass("is-pointer-active");
    } finally {
      vi.useRealTimers();
    }
  });

  it("starts without them when opened from the grid", () => {
    render(<Harness onPrevious={() => {}} onNext={() => {}} />);
    expect(screen.getByTestId("video-frame")).not.toHaveClass("is-pointer-active");
  });

  it("focuses the player itself when it arrived at the last clip", () => {
    render(<Harness onPrevious={() => {}} arrivedBy="next" />);
    expect(screen.getByRole("dialog")).toHaveFocus();
  });
});

describe("Player favourite star", () => {
  beforeEach(() => {
    vi.mocked(setClipFavourite).mockReset();
  });

  it("toggles the clip's favourite and shows the new state", async () => {
    vi.mocked(setClipFavourite).mockResolvedValue({ ...clip, favourite: true });
    const user = userEvent.setup();
    render(<Harness />);
    const star = within(screen.getByTestId("video-frame")).getByRole("button", { name: `Add ${clip.name} to favourites` });
    expect(star).toHaveAttribute("data-tip", "Add to favourites");
    await user.click(star);
    expect(setClipFavourite).toHaveBeenCalledWith(7, true);
    expect(
      await within(screen.getByTestId("video-frame")).findByRole("button", { name: `Remove ${clip.name} from favourites` }),
    ).toHaveClass("is-on");
  });

  it("says when it could not be changed", async () => {
    vi.mocked(setClipFavourite).mockImplementation(async () => {
      throw { kind: "io", message: "database is locked" };
    });
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(within(screen.getByTestId("video-frame")).getByRole("button", { name: /to favourites$/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not change the favourite: database is locked");
  });

  it("is always shown over the video, not only while the pointer moves (the thumbnail's is hover-only)", () => {
    const css = readFileSync(join(process.cwd(), "src/styles/player.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const rule = /\.ow-video-frame \.ow-player-star\s*\{([^}]*)\}/.exec(css);
    expect(rule?.[1]).toMatch(/opacity:\s*1;/);
    expect(css).not.toMatch(/is-pointer-active[^{,]*\.ow-player-star/);
  });
});

// ---- the overlays' geometry, from the style sheet (jsdom has no layout) ----

const sheet = (name: string) => readFileSync(join(process.cwd(), "src/styles", name), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** The declarations of the rule for exactly `selector`. */
function ruleBody(css: string, selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const body = new RegExp(`(?:^|\\})\\s*${escaped}\\s*\\{([^}]*)\\}`).exec(css)?.[1];
  if (body === undefined) throw new Error(`no rule ${selector}`);
  return body;
}

function declaration(body: string, property: string): string | undefined {
  return new RegExp(`(?:^|;|\\s)${property}\\s*:\\s*([^;]+);`).exec(body)?.[1].trim();
}

/** Every custom property the expressions below may use: the tokens, then the frame's and the arrows' own. */
function customProperties(): Map<string, string> {
  const player = sheet("player.css");
  const bodies = [ruleBody(sheet("tokens.css"), ":root"), ruleBody(player, ".ow-video-frame"), ruleBody(player, ".ow-player-nav")];
  const vars = new Map<string, string>();
  for (const body of bodies) for (const m of body.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) vars.set(m[1], m[2].trim());
  return vars;
}

/** A length expression (px, %, calc, min, max, clamp, var) in px, `%` of `percentOf`. */
function px(expression: string, percentOf: number, vars = customProperties()): number {
  let text = expression;
  for (let i = 0; i < 10 && text.includes("var("); i++) {
    text = text.replace(/var\((--[\w-]+)\)/g, (_, name: string) => `(${vars.get(name) ?? "NaN"})`);
  }
  const js = text.replace(/(-?[\d.]+)%/g, `($1*${percentOf}/100)`).replace(/(-?[\d.]+)px/g, "$1");
  const evaluate = new Function("clamp", "max", "min", "calc", `return ${js};`) as (...f: unknown[]) => number;
  return evaluate(
    (lo: number, v: number, hi: number) => Math.max(lo, Math.min(v, hi)),
    Math.max,
    Math.min,
    (v: number) => v,
  );
}

describe("Player overlays at every frame size", () => {
  // Frame heights seen from the minimum window (900x600: 228x128) to a large one (1444x813).
  const heights = [100, 128, 160, 220, 329, 385, 419, 813, 1040];

  it("keeps the arrows clear of the star and the busy label, and inside the frame", () => {
    const player = sheet("player.css");
    const nav = ruleBody(player, ".ow-player-nav");
    const star = ruleBody(player, ".ow-video-frame .ow-player-star");
    const busy = ruleBody(player, ".ow-video-busy");
    for (const h of heights) {
      const height = px(declaration(nav, "height")!, h);
      const centre = px(declaration(nav, "top")!, h);
      const top = centre - height / 2;
      const bottom = centre + height / 2;
      const starBottom = px(declaration(star, "top")!, h) + px(declaration(star, "height")!, h);
      const busyBottom = px(declaration(busy, "top")!, h) + px(declaration(busy, "height")!, h);
      expect(top, `frame ${h} px: arrow top vs star bottom ${starBottom}`).toBeGreaterThanOrEqual(starBottom + 4);
      expect(top, `frame ${h} px: arrow top vs busy label bottom`).toBeGreaterThanOrEqual(busyBottom + 4);
      expect(bottom, `frame ${h} px: arrow bottom`).toBeLessThanOrEqual(h - 4);
      expect(height, `frame ${h} px: arrow height`).toBeGreaterThanOrEqual(36);
    }
    // In a large frame they are in the middle of the edges, at full size.
    expect(px(declaration(nav, "top")!, 813)).toBe(813 / 2);
    expect(px(declaration(nav, "height")!, 813)).toBe(64);
    expect(px(declaration(nav, "width")!, 1444)).toBe(44);
  });

  it("are not clickable while hidden; the pointer moving over the video or keyboard focus shows them", () => {
    const player = sheet("player.css");
    const nav = ruleBody(player, ".ow-player-nav");
    expect(declaration(nav, "opacity")).toBe("0");
    expect(declaration(nav, "pointer-events")).toBe("none");
    const shown = ruleBody(player, ".ow-video-frame.is-pointer-active .ow-player-nav,\n.ow-player-nav:focus-visible");
    expect(declaration(shown, "opacity")).toBe("1");
    expect(declaration(shown, "pointer-events")).toBe("auto");
  });
});

