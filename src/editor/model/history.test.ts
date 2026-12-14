import { describe, expect, it } from "vitest";
import { cancelGesture, canRedo, canUndo, commit, createHistory, endGesture, redo, undo } from "./history";

describe("history", () => {
  it("undoes and redoes committed steps", () => {
    let h = createHistory({ n: 0 });
    h = commit(h, { n: 1 });
    h = commit(h, { n: 2 });
    expect(canUndo(h)).toBe(true);
    expect(canRedo(h)).toBe(false);
    h = undo(h);
    expect(h.present).toEqual({ n: 1 });
    h = undo(h);
    expect(h.present).toEqual({ n: 0 });
    expect(canUndo(h)).toBe(false);
    expect(undo(h)).toBe(h);
    h = redo(h);
    expect(h.present).toEqual({ n: 1 });
    h = redo(h);
    expect(h.present).toEqual({ n: 2 });
    expect(redo(h)).toBe(h);
  });

  it("ignores a commit of the same value and clears redo on a new step", () => {
    const zero = { n: 0 };
    let h = createHistory(zero);
    expect(commit(h, zero)).toBe(h);
    h = commit(h, { n: 1 });
    h = undo(h);
    h = commit(h, { n: 5 });
    expect(canRedo(h)).toBe(false);
    expect(h.past).toEqual([{ n: 0 }]);
  });

  it("coalesces a continuous gesture into one step", () => {
    let h = createHistory({ n: 0 });
    h = commit(h, { n: 1 }, "drag");
    h = commit(h, { n: 2 }, "drag");
    h = commit(h, { n: 3 }, "drag");
    h = endGesture(h);
    expect(h.past).toEqual([{ n: 0 }]);
    expect(h.present).toEqual({ n: 3 });
    // The next drag of the same kind is a new step.
    h = commit(h, { n: 4 }, "drag");
    h = endGesture(h);
    expect(h.past).toEqual([{ n: 0 }, { n: 3 }]);
    expect(undo(h).present).toEqual({ n: 3 });
  });

  it("starts a new step when the gesture changes", () => {
    let h = createHistory({ n: 0 });
    h = commit(h, { n: 1 }, "a");
    h = commit(h, { n: 2 }, "b");
    expect(h.past).toEqual([{ n: 0 }, { n: 1 }]);
  });

  it("drops a gesture that ends where it began", () => {
    let h = createHistory({ n: 0 });
    h = commit(h, { n: 1 }, "drag");
    h = commit(h, { n: 0 }, "drag");
    h = endGesture(h);
    expect(canUndo(h)).toBe(false);
  });

  it("keeps at most the given number of steps", () => {
    let h = createHistory(0);
    for (let i = 1; i <= 10; i++) h = commit(h, i, undefined, 4);
    expect(h.past).toEqual([6, 7, 8, 9]);
  });
});

describe("history: a no-op gesture", () => {
  it("keeps the redo steps when a drag ends where it began", () => {
    let h = createHistory({ n: 0 });
    h = commit(h, { n: 1 });
    h = undo(h);
    expect(canRedo(h)).toBe(true);
    h = commit(h, { n: 5 }, "drag");
    h = commit(h, { n: 0 }, "drag");
    h = endGesture(h);
    expect(canRedo(h)).toBe(true);
    expect(redo(h).present).toEqual({ n: 1 });
  });
});

describe("history: a cancelled gesture", () => {
  it("drops the open gesture's step and gives the redo steps back", () => {
    let h = createHistory({ n: 0 });
    h = commit(h, { n: 1 });
    h = undo(h);
    h = commit(h, { n: 5 }, "drag");
    h = commit(h, { n: 7 }, "drag");
    h = cancelGesture(h, "drag");
    expect(h.present).toEqual({ n: 0 });
    expect(h.past).toEqual([]);
    expect(h.gesture).toBeNull();
    expect(redo(h).present).toEqual({ n: 1 });
  });

  it("leaves another gesture, or a closed one, alone", () => {
    let h = createHistory(0);
    h = commit(h, 1, "other");
    expect(cancelGesture(h, "drag")).toBe(h);
    h = endGesture(h);
    expect(cancelGesture(h, "other")).toBe(h);
  });
});
