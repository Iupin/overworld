import { describe, expect, it } from "vitest";
import { MEDIA_STOPS, stepStop, stopAt, trackFraction } from "./mediaSwitch";

// A track from x=100 to x=160 whose end stops sit 10px inside its edges: stops at 110, 130, 150.
const track = { left: 100, width: 60, inset: 10 };
const at = (x: number) => MEDIA_STOPS[stopAt(x, track)];

describe("stopAt", () => {
  it("goes to the stop nearest the pointer, never cycling", () => {
    expect(at(110)).toBe("videos");
    expect(at(130)).toBe("all");
    expect(at(150)).toBe("screenshots");
    expect(at(118)).toBe("videos");
    expect(at(122)).toBe("all");
    expect(at(138)).toBe("all");
    expect(at(142)).toBe("screenshots");
  });

  it("gives a click exactly between two stops to the middle one", () => {
    expect(at(120)).toBe("all");
    expect(at(140)).toBe("all");
  });

  it("takes the end stop for a click at or beyond the track's ends (the edge, an icon)", () => {
    expect(at(100)).toBe("videos");
    expect(at(40)).toBe("videos");
    expect(at(160)).toBe("screenshots");
    expect(at(400)).toBe("screenshots");
  });

  it("works from the box alone, whatever the page's text direction (the switch is drawn left to right)", () => {
    // The same geometry anywhere on the page: only the position within the track counts.
    expect(MEDIA_STOPS[stopAt(5, { left: 0, width: 60, inset: 10 })]).toBe("videos");
    expect(MEDIA_STOPS[stopAt(1055, { left: 1000, width: 60, inset: 10 })]).toBe("screenshots");
  });

  it("does not throw on a track without size (not laid out): the middle", () => {
    expect(at(Number.NaN)).toBe("all");
    expect(MEDIA_STOPS[stopAt(10, { left: 0, width: 0, inset: 10 })]).toBe("all");
  });
});

describe("trackFraction", () => {
  it("is where the pointer is between the end stops, 0..1, clamped", () => {
    expect(trackFraction(110, track)).toBe(0);
    expect(trackFraction(130, track)).toBe(0.5);
    expect(trackFraction(150, track)).toBe(1);
    expect(trackFraction(0, track)).toBe(0);
    expect(trackFraction(999, track)).toBe(1);
  });
});

describe("stepStop", () => {
  it("moves one stop with Left / Right (and Up / Down), without wrapping", () => {
    expect(stepStop(1, "ArrowLeft")).toBe(0);
    expect(stepStop(0, "ArrowLeft")).toBe(0);
    expect(stepStop(1, "ArrowRight")).toBe(2);
    expect(stepStop(2, "ArrowRight")).toBe(2);
    expect(stepStop(1, "ArrowUp")).toBe(0);
    expect(stepStop(1, "ArrowDown")).toBe(2);
  });

  it("jumps to the ends with Home / End, and ignores other keys", () => {
    expect(stepStop(1, "Home")).toBe(0);
    expect(stepStop(1, "End")).toBe(2);
    expect(stepStop(1, "a")).toBeNull();
    expect(stepStop(1, "Enter")).toBeNull();
  });
});
