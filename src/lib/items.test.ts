import { describe, expect, it } from "vitest";
import type { Clip, Screenshot } from "../types";
import {
  applyItemQuery,
  clipItem,
  countText,
  hiddenByTagFilter,
  itemKey,
  kindCounts,
  parseItemKey,
  screenshotItem,
  type Item,
  type ItemQuery,
} from "./items";

const clip = (id: number, over: Partial<Clip> = {}): Clip => ({
  id,
  path: `D:\\Clips\\Game\\${id}.mp4`,
  gameId: "a",
  gameName: "Game A",
  name: `clip ${id}`,
  createdAt: 1000 + id,
  durationMs: 10_000,
  sizeBytes: 1,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [],
  ...over,
});

const shot = (id: number, over: Partial<Screenshot> = {}): Screenshot => ({
  id,
  path: `D:\\Clips\\Game\\Screenshots\\${id}.png`,
  gameId: "a",
  gameName: "Game A",
  name: `shot ${id}`,
  createdAt: 1000 + id,
  sizeBytes: 1,
  width: 1920,
  height: 1080,
  thumbnailPath: null,
  favourite: false,
  ...over,
});

const base: ItemQuery = { gameId: null, tags: [], text: "", sort: "date", ascending: false, show: "all" };
const keys = (items: Item[]) => items.map((i) => i.key);

describe("item keys", () => {
  it("carry the kind, so a clip and a screenshot with the same id differ", () => {
    expect(itemKey("clip", 3)).toBe("clip:3");
    expect(itemKey("screenshot", 3)).toBe("screenshot:3");
    expect(clipItem(clip(3)).key).not.toBe(screenshotItem(shot(3)).key);
    expect(parseItemKey("screenshot:12")).toEqual({ kind: "screenshot", id: 12 });
    expect(parseItemKey("clip:7")).toEqual({ kind: "clip", id: 7 });
  });
});

describe("applyItemQuery", () => {
  const items = [
    clipItem(clip(1, { createdAt: 100, name: "Boss", durationMs: 30_000, tags: ["funny"] })),
    clipItem(clip(2, { createdAt: 300, name: "chase", durationMs: 5_000, gameId: "b", favourite: true })),
    screenshotItem(shot(1, { createdAt: 200, name: "Sunset" })),
    screenshotItem(shot(2, { createdAt: 400, name: "boss arena", favourite: true, gameId: "b" })),
  ];

  it("shows both kinds in the middle position, only videos on the left, only screenshots on the right", () => {
    expect(keys(applyItemQuery(items, base))).toEqual(["screenshot:2", "clip:2", "screenshot:1", "clip:1"]);
    expect(keys(applyItemQuery(items, { ...base, show: "videos" }))).toEqual(["clip:2", "clip:1"]);
    expect(keys(applyItemQuery(items, { ...base, show: "screenshots" }))).toEqual(["screenshot:2", "screenshot:1"]);
  });

  it("sorts both kinds together by date either way, and by name", () => {
    expect(keys(applyItemQuery(items, { ...base, ascending: true }))).toEqual(["clip:1", "screenshot:1", "clip:2", "screenshot:2"]);
    expect(keys(applyItemQuery(items, { ...base, sort: "name", ascending: true }))).toEqual([
      "clip:1",
      "screenshot:2",
      "clip:2",
      "screenshot:1",
    ]);
  });

  it("puts screenshots last for the duration sorts, either way, newest first among them", () => {
    expect(keys(applyItemQuery(items, { ...base, sort: "duration", ascending: false }))).toEqual([
      "clip:1",
      "clip:2",
      "screenshot:2",
      "screenshot:1",
    ]);
    expect(keys(applyItemQuery(items, { ...base, sort: "duration", ascending: true }))).toEqual([
      "clip:2",
      "clip:1",
      "screenshot:2",
      "screenshot:1",
    ]);
  });

  it("filters both kinds by game, text and favourites", () => {
    expect(keys(applyItemQuery(items, { ...base, gameId: "b" }))).toEqual(["screenshot:2", "clip:2"]);
    expect(keys(applyItemQuery(items, { ...base, text: "BOSS" }))).toEqual(["screenshot:2", "clip:1"]);
    expect(keys(applyItemQuery(items, { ...base, favourites: true }))).toEqual(["screenshot:2", "clip:2"]);
  });

  it("hides screenshots (which have no tags) while a tag filter is active, typed or chosen", () => {
    expect(keys(applyItemQuery(items, { ...base, tags: ["funny"] }))).toEqual(["clip:1"]);
    expect(keys(applyItemQuery(items, { ...base, tagText: "fun" }))).toEqual(["clip:1"]);
    expect(keys(applyItemQuery(items, { ...base, tagText: "  " }))).toEqual(keys(applyItemQuery(items, base)));
  });

  it("orders a clip and a screenshot made in the same second the same way every time", () => {
    const same = [screenshotItem(shot(5, { createdAt: 50 })), clipItem(clip(5, { createdAt: 50 }))];
    expect(keys(applyItemQuery(same, base))).toEqual(["clip:5", "screenshot:5"]);
    expect(keys(applyItemQuery([...same].reverse(), base))).toEqual(["clip:5", "screenshot:5"]);
  });
});

describe("hiddenByTagFilter", () => {
  const items = [
    clipItem(clip(1, { tags: ["funny"] })),
    screenshotItem(shot(1, { name: "boss" })),
    screenshotItem(shot(2, { name: "sunset", gameId: "b" })),
  ];

  it("counts the screenshots the tag filter alone hides", () => {
    expect(hiddenByTagFilter(items, { ...base, tags: ["funny"] })).toBe(2);
    expect(hiddenByTagFilter(items, { ...base, tags: ["funny"], gameId: "b" })).toBe(1);
    expect(hiddenByTagFilter(items, { ...base, tags: ["funny"], text: "boss" })).toBe(1);
  });

  it("is 0 without a tag filter, and when the switch shows only videos", () => {
    expect(hiddenByTagFilter(items, base)).toBe(0);
    expect(hiddenByTagFilter(items, { ...base, tags: ["funny"], show: "videos" })).toBe(0);
  });
});

describe("counts", () => {
  it("counts each kind", () => {
    expect(kindCounts([clipItem(clip(1)), screenshotItem(shot(1)), screenshotItem(shot(2))])).toEqual({ clips: 1, screenshots: 2 });
  });

  it("names both kinds, singular or plural, and leaves a kind with none out", () => {
    expect(countText(12, 5)).toBe("12 clips · 5 screenshots");
    expect(countText(1, 1)).toBe("1 clip · 1 screenshot");
    expect(countText(3, 0)).toBe("3 clips");
    expect(countText(0, 2)).toBe("2 screenshots");
  });

  it("says 0 of what is asked for when nothing is counted", () => {
    expect(countText(0, 0)).toBe("0 clips");
    expect(countText(0, 0, "screenshots")).toBe("0 screenshots");
    expect(countText(0, 0, "all")).toBe("0 clips · 0 screenshots");
  });

  it("joins the kinds with another separator when asked", () => {
    expect(countText(2, 3, "all", " and ")).toBe("2 clips and 3 screenshots");
  });
});
