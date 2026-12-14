import { afterEach, describe, expect, it } from "vitest";
import { preventThumbButtonNavigation } from "./mouseNavigation";

function press(type: string, button: number, target: EventTarget = document.body): boolean {
  const event = new MouseEvent(type, { button, bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  return event.defaultPrevented;
}

describe("preventThumbButtonNavigation", () => {
  let undo: (() => void) | null = null;
  afterEach(() => {
    undo?.();
    undo = null;
  });

  it("cancels the thumb buttons' default actions (back/forward) anywhere in the window", () => {
    undo = preventThumbButtonNavigation();
    const deep = document.createElement("button");
    document.body.append(deep);
    for (const type of ["mousedown", "mouseup", "auxclick"]) {
      expect(press(type, 3, deep), `${type} back`).toBe(true);
      expect(press(type, 4, deep), `${type} forward`).toBe(true);
    }
    deep.remove();
  });

  it("leaves the left, middle and right buttons alone", () => {
    undo = preventThumbButtonNavigation();
    for (const button of [0, 1, 2]) {
      expect(press("mousedown", button)).toBe(false);
      expect(press("mouseup", button)).toBe(false);
    }
  });

  it("can be undone", () => {
    preventThumbButtonNavigation()();
    expect(press("mouseup", 3)).toBe(false);
  });
});
