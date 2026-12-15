import { describe, expect, it } from "vitest";
import {
  AUTO_SCROLL_EDGE_PX,
  autoScrollDelta,
  inOrder,
  moveBy,
  moveTo,
  movedText,
  slotAt,
  startsDrag,
} from "./gameOrder";

const order = ["a", "b", "c", "d"];

describe("moveBy", () => {
  it("moves a game one place up or down, by id", () => {
    expect(moveBy(order, "c", -1)).toEqual(["a", "c", "b", "d"]);
    expect(moveBy(order, "a", 1)).toEqual(["b", "a", "c", "d"]);
  });

  it("does nothing past either end or for an unknown game", () => {
    expect(moveBy(order, "a", -1)).toBeNull();
    expect(moveBy(order, "d", 1)).toBeNull();
    expect(moveBy(order, "zz", 1)).toBeNull();
  });

  it("does not change the list it was given", () => {
    const before = [...order];
    moveBy(order, "b", 1);
    expect(order).toEqual(before);
  });
});

describe("moveTo", () => {
  // A slot is a gap between tiles, counted with the dragged tile still in place: 0 is above
  // the first, 4 below the last.
  it("moves to the gap before the slot's tile", () => {
    expect(moveTo(order, "d", 0)).toEqual(["d", "a", "b", "c"]);
    expect(moveTo(order, "a", 4)).toEqual(["b", "c", "d", "a"]);
    expect(moveTo(order, "a", 3)).toEqual(["b", "c", "a", "d"]);
    expect(moveTo(order, "d", 2)).toEqual(["a", "b", "d", "c"]);
  });

  it("is no move when the gap is on either side of the dragged tile", () => {
    expect(moveTo(order, "b", 1)).toBeNull();
    expect(moveTo(order, "b", 2)).toBeNull();
  });

  it("clamps the slot and ignores an unknown game", () => {
    expect(moveTo(order, "b", -3)).toEqual(["b", "a", "c", "d"]);
    expect(moveTo(order, "b", 99)).toEqual(["a", "c", "d", "b"]);
    expect(moveTo(order, "zz", 0)).toBeNull();
  });
});

describe("slotAt", () => {
  const tiles = [
    { top: 0, height: 40 },
    { top: 50, height: 40 },
    { top: 100, height: 40 },
  ];

  it("counts the tiles whose middle is above the pointer", () => {
    expect(slotAt(-10, tiles)).toBe(0);
    expect(slotAt(19, tiles)).toBe(0);
    expect(slotAt(21, tiles)).toBe(1);
    expect(slotAt(69, tiles)).toBe(1);
    expect(slotAt(71, tiles)).toBe(2);
    expect(slotAt(500, tiles)).toBe(3);
  });

  it("is 0 with no tiles", () => {
    expect(slotAt(10, [])).toBe(0);
  });
});

describe("startsDrag", () => {
  it("needs the pointer to travel a few pixels, so a click stays a click", () => {
    expect(startsDrag(0, 0)).toBe(false);
    expect(startsDrag(2, 2)).toBe(false);
    expect(startsDrag(0, 6)).toBe(true);
    expect(startsDrag(-6, 0)).toBe(true);
  });
});

describe("autoScrollDelta", () => {
  const top = 100;
  const bottom = 400;

  it("is 0 away from the edges", () => {
    expect(autoScrollDelta(250, top, bottom)).toBe(0);
    expect(autoScrollDelta(top + AUTO_SCROLL_EDGE_PX + 1, top, bottom)).toBe(0);
  });

  it("scrolls up near the top and down near the bottom, faster closer to the edge", () => {
    const near = autoScrollDelta(top + 4, top, bottom);
    const nearer = autoScrollDelta(top + 1, top, bottom);
    expect(near).toBeLessThan(0);
    expect(nearer).toBeLessThan(near);
    expect(autoScrollDelta(bottom - 4, top, bottom)).toBeGreaterThan(0);
  });

  it("keeps scrolling at full speed past the edge", () => {
    expect(autoScrollDelta(top - 50, top, bottom)).toBe(autoScrollDelta(top, top, bottom));
    expect(autoScrollDelta(bottom + 50, top, bottom)).toBe(autoScrollDelta(bottom, top, bottom));
  });
});

describe("inOrder", () => {
  const games = [
    { gameId: "a", n: 1 },
    { gameId: "b", n: 2 },
    { gameId: "c", n: 3 },
  ];

  it("puts the games in the order of the ids, games not named keep their place after them", () => {
    expect(inOrder(games, ["c", "a"]).map((g) => g.gameId)).toEqual(["c", "a", "b"]);
  });

  it("ignores ids of games that are not there", () => {
    expect(inOrder(games, ["x", "b"]).map((g) => g.gameId)).toEqual(["b", "a", "c"]);
  });
});

describe("movedText", () => {
  it("says the game's new place", () => {
    expect(movedText("Ember Run", ["a", "b", "c"], "b")).toBe("Ember Run moved to position 2 of 3.");
  });
});
