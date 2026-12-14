import { describe, expect, it } from "vitest";
import {
  MIN_SPAN_S,
  clock,
  fullRange,
  isTrimmed,
  moveEnd,
  moveStart,
  playFrom,
  stepFor,
  timeAt,
} from "./trimRange";

describe("trim range", () => {
  it("starts at the ends of the clip and is not trimmed there", () => {
    expect(fullRange(30)).toEqual({ start: 0, end: 30 });
    expect(isTrimmed(fullRange(30), 30)).toBe(false);
    expect(isTrimmed({ start: 0.5, end: 30 }, 30)).toBe(true);
    expect(isTrimmed({ start: 0, end: 29.9 }, 30)).toBe(true);
    // Rounding noise of a handle dragged back to its end is not a trim.
    expect(isTrimmed({ start: 0.0004, end: 29.9996 }, 30)).toBe(false);
  });

  it("keeps the start within the clip and at least the minimum span before the end", () => {
    expect(MIN_SPAN_S).toBe(1);
    expect(moveStart({ start: 0, end: 30 }, 4.2)).toEqual({ start: 4.2, end: 30 });
    expect(moveStart({ start: 0, end: 30 }, -3)).toEqual({ start: 0, end: 30 });
    expect(moveStart({ start: 0, end: 10 }, 9.5)).toEqual({ start: 9, end: 10 });
    expect(moveStart({ start: 0, end: 10 }, 40)).toEqual({ start: 9, end: 10 });
  });

  it("keeps the end within the clip and at least the minimum span after the start", () => {
    expect(moveEnd({ start: 0, end: 30 }, 12, 30)).toEqual({ start: 0, end: 12 });
    expect(moveEnd({ start: 0, end: 30 }, 45, 30)).toEqual({ start: 0, end: 30 });
    expect(moveEnd({ start: 5, end: 30 }, 5.4, 30)).toEqual({ start: 5, end: 6 });
    expect(moveEnd({ start: 5, end: 30 }, -2, 30)).toEqual({ start: 5, end: 6 });
  });

  it("cannot move the handles of a clip shorter than the minimum span", () => {
    expect(moveStart({ start: 0, end: 0.8 }, 0.5)).toEqual({ start: 0, end: 0.8 });
    expect(moveEnd({ start: 0, end: 0.8 }, 0.3, 0.8)).toEqual({ start: 0, end: 0.8 });
  });

  it("steps a tenth of a second, or a second with Shift", () => {
    expect(stepFor("ArrowRight", false)).toBe(0.1);
    expect(stepFor("ArrowLeft", false)).toBe(-0.1);
    expect(stepFor("ArrowUp", true)).toBe(1);
    expect(stepFor("ArrowDown", true)).toBe(-1);
    expect(stepFor("PageUp", false)).toBe(1);
    expect(stepFor("PageDown", false)).toBe(-1);
    expect(stepFor("Enter", false)).toBeNull();
  });

  it("maps a pointer position on the timeline to a time", () => {
    const box = { left: 100, width: 400 };
    expect(timeAt(300, box, 30)).toBe(15);
    expect(timeAt(50, box, 30)).toBe(0);
    expect(timeAt(900, box, 30)).toBe(30);
    expect(timeAt(300, { left: 0, width: 0 }, 30)).toBe(0);
  });

  it("plays from the start handle unless the playhead is inside the selection", () => {
    const range = { start: 4, end: 12 };
    expect(playFrom(2, range, true)).toBe(4);
    expect(playFrom(6, range, true)).toBeNull();
    expect(playFrom(12, range, true)).toBe(4);
    expect(playFrom(11.99, range, true)).toBe(4);
    expect(playFrom(20, range, true)).toBe(4);
    // Handles at the ends: play as a player does.
    expect(playFrom(20, { start: 0, end: 30 }, false)).toBeNull();
  });

  it("shows times as m:ss, rounded down like a player clock", () => {
    expect(clock(0)).toBe("0:00");
    expect(clock(3.99)).toBe("0:03");
    expect(clock(61)).toBe("1:01");
    expect(clock(3600 + 62)).toBe("1:01:02");
    expect(clock(Number.NaN)).toBe("0:00");
    expect(clock(-4)).toBe("0:00");
  });
});
