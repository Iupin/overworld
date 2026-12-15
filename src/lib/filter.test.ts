import { describe, expect, it } from "vitest";
import type { Clip } from "../types";
import { applyQuery, formatDuration, type Query } from "./filter";

const clip = (over: Partial<Clip> & Pick<Clip, "id" | "name">): Clip => ({
  path: `D:\\Clips\\Hades\\${over.name}.mp4`,
  gameId: "steam:1145360",
  gameName: "Hades",
  createdAt: 1_700_000_000,
  durationMs: 30_000,
  sizeBytes: 1_000,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [],
  ...over,
});

const query = (over: Partial<Query> = {}): Query => ({
  gameId: null,
  tags: [],
  text: "",
  sort: "date",
  ascending: false,
  ...over,
});

const ids = (clips: Clip[]) => clips.map((c) => c.id);

describe("applyQuery", () => {
  const a = clip({ id: 1, name: "Boss Fight", createdAt: 100, durationMs: 60_000, tags: ["boss", "funny"] });
  const b = clip({ id: 2, name: "angry run", createdAt: 300, durationMs: 15_000, tags: ["boss"] });
  const c = clip({
    id: 3,
    name: "Chase",
    createdAt: 200,
    durationMs: 30_000,
    tags: ["funny"],
    gameId: "steam:1240440",
    gameName: "Halo",
  });
  const all = [a, b, c];

  it("keeps every clip with an empty query, newest first", () => {
    expect(ids(applyQuery(all, query()))).toEqual([2, 3, 1]);
  });

  it("filters to favourites when asked, with the other filters", () => {
    const starred = [{ ...a, favourite: true }, b, { ...c, favourite: true }];
    expect(ids(applyQuery(starred, query({ favourites: true })))).toEqual([3, 1]);
    expect(ids(applyQuery(starred, query({ favourites: true, tags: ["boss"] })))).toEqual([1]);
    expect(ids(applyQuery(starred, query({ favourites: false })))).toEqual([2, 3, 1]);
  });

  it("filters by game", () => {
    expect(ids(applyQuery(all, query({ gameId: "steam:1240440" })))).toEqual([3]);
  });

  it("requires every selected tag", () => {
    expect(ids(applyQuery(all, query({ tags: ["boss", "funny"] })))).toEqual([1]);
    expect(ids(applyQuery(all, query({ tags: ["boss"] })))).toEqual([2, 1]);
  });

  it("filters live by typed tag text: a tag containing it, case-insensitively", () => {
    expect(ids(applyQuery(all, query({ tagText: "FUN" })))).toEqual([3, 1]);
    expect(ids(applyQuery(all, query({ tagText: "  " })))).toEqual([2, 3, 1]);
    expect(ids(applyQuery(all, query({ tags: ["boss"], tagText: "fun" })))).toEqual([1]);
  });

  it("matches tags regardless of case", () => {
    expect(ids(applyQuery(all, query({ tags: ["Funny"] })))).toEqual([3, 1]);
  });

  it("matches text in the name, case-insensitively", () => {
    expect(ids(applyQuery(all, query({ text: "BOSS" })))).toEqual([1]);
    expect(ids(applyQuery(all, query({ text: "  run " })))).toEqual([2]);
  });

  it("sorts by date both ways", () => {
    expect(ids(applyQuery(all, query({ sort: "date", ascending: true })))).toEqual([1, 3, 2]);
    expect(ids(applyQuery(all, query({ sort: "date", ascending: false })))).toEqual([2, 3, 1]);
  });

  it("sorts by name both ways, ignoring case", () => {
    expect(ids(applyQuery(all, query({ sort: "name", ascending: true })))).toEqual([2, 1, 3]);
    expect(ids(applyQuery(all, query({ sort: "name", ascending: false })))).toEqual([3, 1, 2]);
  });

  it("sorts by duration both ways", () => {
    expect(ids(applyQuery(all, query({ sort: "duration", ascending: true })))).toEqual([2, 3, 1]);
    expect(ids(applyQuery(all, query({ sort: "duration", ascending: false })))).toEqual([1, 3, 2]);
  });

  it('puts "clip 10" after "clip 2" by name', () => {
    const clips = [clip({ id: 10, name: "clip 10" }), clip({ id: 2, name: "clip 2" })];
    expect(applyQuery(clips, query({ sort: "name", ascending: true })).map((x) => x.name)).toEqual([
      "clip 2",
      "clip 10",
    ]);
  });

  it("does not modify the input", () => {
    const input = [a, b, c];
    applyQuery(input, query({ sort: "name", ascending: true }));
    expect(input).toEqual([a, b, c]);
  });
});

describe("formatDuration", () => {
  it("formats minutes and seconds", () => {
    expect(formatDuration(30_000)).toBe("0:30");
    expect(formatDuration(65_000)).toBe("1:05");
    expect(formatDuration(3_600_000)).toBe("60:00");
  });

  it("rounds to the nearest second", () => {
    expect(formatDuration(29_980)).toBe("0:30");
  });

  it("shows 0:00 for nonsense input", () => {
    expect(formatDuration(-5)).toBe("0:00");
    expect(formatDuration(Number.NaN)).toBe("0:00");
  });
});
