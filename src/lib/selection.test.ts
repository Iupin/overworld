import { describe, expect, it } from "vitest";
import { deletePrompt, keepShown, NO_SELECTION, selectAll, selectRange, toggle, type Selection } from "./selection";

const ids = (sel: Selection) => [...sel.ids].sort((a, b) => a - b);

describe("selection", () => {
  const shown = [5, 3, 9, 1, 7];

  it("toggles a clip in and out and makes it the anchor", () => {
    let sel = toggle(NO_SELECTION, 3);
    expect(ids(sel)).toEqual([3]);
    expect(sel.anchor).toBe(3);
    sel = toggle(sel, 9);
    sel = toggle(sel, 3);
    expect(ids(sel)).toEqual([9]);
    expect(sel.anchor).toBe(3);
  });

  it("selects a range in the shown order from the anchor, either way, adding to the rest", () => {
    let sel = toggle(NO_SELECTION, 3);
    sel = selectRange(sel, 1, shown);
    expect(ids(sel)).toEqual([1, 3, 9]);
    expect(sel.anchor).toBe(3);
    // Backwards from the same anchor, and what was selected stays.
    sel = selectRange(sel, 5, shown);
    expect(ids(sel)).toEqual([1, 3, 5, 9]);
  });

  it("treats a range without an anchor (or with one no longer shown) as a toggle", () => {
    expect(ids(selectRange(NO_SELECTION, 9, shown))).toEqual([9]);
    const stale: Selection = { ids: new Set([4]), anchor: 4 };
    const sel = selectRange(stale, 7, shown);
    expect(ids(sel)).toEqual([4, 7]);
    expect(sel.anchor).toBe(7);
  });

  it("selects everything shown", () => {
    expect(ids(selectAll(shown))).toEqual([1, 3, 5, 7, 9]);
  });

  it("keeps only the clips still shown, and does not bring hidden ones back", () => {
    const sel = selectRange(toggle(NO_SELECTION, 5), 9, shown); // 5, 3, 9
    const narrowed = keepShown(sel, [3, 1]);
    expect(ids(narrowed)).toEqual([3]);
    expect(narrowed.anchor).toBeNull();
    expect(ids(keepShown(narrowed, shown))).toEqual([3]);
    // Nothing hidden: the same selection.
    expect(keepShown(sel, shown)).toBe(sel);
  });
});

describe("deletePrompt", () => {
  it("asks once, with the count", () => {
    expect(deletePrompt(12, 0)).toEqual({ title: "Delete 12 clips?", warning: null });
    expect(deletePrompt(1, 0)).toEqual({ title: "Delete 1 clip?", warning: null });
  });

  it("warns about favourites", () => {
    expect(deletePrompt(12, 3).warning).toBe("3 of these are favourites.");
    expect(deletePrompt(12, 1).warning).toBe("1 of these is a favourite.");
    expect(deletePrompt(4, 4).warning).toBe("All 4 are favourites.");
    expect(deletePrompt(1, 1).warning).toBe("This clip is a favourite.");
  });
});

describe("selection of items of two kinds (string keys)", () => {
  const shown = ["clip:1", "screenshot:1", "clip:2", "screenshot:7"];

  it("tells a clip and a screenshot with the same id apart", () => {
    let sel = toggle(NO_SELECTION, "clip:1");
    sel = toggle(sel, "screenshot:1");
    expect([...sel.ids]).toEqual(["clip:1", "screenshot:1"]);
    sel = toggle(sel, "clip:1");
    expect([...sel.ids]).toEqual(["screenshot:1"]);
  });

  it("selects a range across both kinds in the shown order, and all of them", () => {
    const sel = selectRange(toggle(NO_SELECTION, "screenshot:1"), "screenshot:7", shown);
    expect([...sel.ids].sort()).toEqual(["clip:2", "screenshot:1", "screenshot:7"]);
    expect([...selectAll(shown).ids]).toEqual(shown);
    expect([...keepShown(sel, ["clip:2"]).ids]).toEqual(["clip:2"]);
  });
});

describe("deletePrompt with screenshots", () => {
  it("names the kinds", () => {
    expect(deletePrompt(3, 0, 3).title).toBe("Delete 3 screenshots?");
    expect(deletePrompt(1, 0, 1).title).toBe("Delete 1 screenshot?");
    expect(deletePrompt(5, 0, 2).title).toBe("Delete 3 clips and 2 screenshots?");
    expect(deletePrompt(2, 0, 1).title).toBe("Delete 1 clip and 1 screenshot?");
  });

  it("warns about favourites of both kinds", () => {
    expect(deletePrompt(1, 1, 1).warning).toBe("This screenshot is a favourite.");
    expect(deletePrompt(5, 2, 2).warning).toBe("2 of these are favourites.");
    expect(deletePrompt(3, 3, 1).warning).toBe("All 3 are favourites.");
  });
});
