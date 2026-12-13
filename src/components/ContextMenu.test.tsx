import { describe, expect, it } from "vitest";
import { clampToWindow } from "./ContextMenu";

describe("clampToWindow", () => {
  it("keeps a menu that fits where it was opened", () => {
    expect(clampToWindow(100, 180, 1000)).toBe(100);
  });

  it("moves a menu that would cross the right or bottom edge back inside", () => {
    expect(clampToWindow(950, 180, 1000)).toBe(1000 - 180 - 8);
  });

  it("never places a menu before the left or top edge", () => {
    expect(clampToWindow(-20, 180, 1000)).toBe(8);
    expect(clampToWindow(50, 1200, 1000)).toBe(8);
  });
});
