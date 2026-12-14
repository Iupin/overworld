import { afterEach, describe, expect, it, vi } from "vitest";
import { trackDrag } from "./drag";

function setup() {
  const el = document.createElement("div");
  document.body.append(el);
  const move = vi.fn();
  const end = vi.fn();
  const stop = trackDrag(el, 1, { move, end });
  return { el, move, end, stop };
}
const pointer = (type: string, init: PointerEventInit) => new PointerEvent(type, { bubbles: true, ...init });

describe("trackDrag", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("reports moves of its pointer while a button is held, then the release", () => {
    const { el, move, end } = setup();
    el.dispatchEvent(pointer("pointermove", { pointerId: 1, buttons: 1, clientX: 10 }));
    el.dispatchEvent(pointer("pointermove", { pointerId: 2, buttons: 1, clientX: 99 })); // another pointer
    expect(move).toHaveBeenCalledTimes(1);
    el.dispatchEvent(pointer("pointerup", { pointerId: 1, clientX: 12 }));
    expect(end).toHaveBeenCalledTimes(1);
    expect(end.mock.calls[0][0]).toBe("up");
    // Ended: nothing more is reported.
    el.dispatchEvent(pointer("pointermove", { pointerId: 1, buttons: 1 }));
    el.dispatchEvent(pointer("pointerup", { pointerId: 1 }));
    expect(move).toHaveBeenCalledTimes(1);
    expect(end).toHaveBeenCalledTimes(1);
  });

  it("a release outside the element still ends it", () => {
    const { end } = setup();
    document.body.dispatchEvent(pointer("pointerup", { pointerId: 1 }));
    expect(end).toHaveBeenCalledWith("up", expect.anything());
  });

  it.each([
    ["pointercancel", () => pointer("pointercancel", { pointerId: 1 })],
    ["lostpointercapture", () => pointer("lostpointercapture", { pointerId: 1 })],
    ["a move with no button held (the release was missed)", () => pointer("pointermove", { pointerId: 1, buttons: 0 })],
  ])("%s ends it as lost", (_name, make) => {
    const { el, move, end } = setup();
    el.dispatchEvent(make());
    expect(end).toHaveBeenCalledTimes(1);
    expect(end.mock.calls[0][0]).toBe("lost");
    expect(move).not.toHaveBeenCalled();
  });

  it("the window losing focus ends it as lost", () => {
    const { end } = setup();
    window.dispatchEvent(new Event("blur"));
    expect(end).toHaveBeenCalledWith("lost", null);
  });

  it("Escape cancels it, and goes no further (no other shortcut sees it)", () => {
    const { end } = setup();
    const other = vi.fn();
    document.addEventListener("keydown", other);
    const esc = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    document.body.dispatchEvent(esc);
    expect(end).toHaveBeenCalledWith("cancel", null);
    expect(other).not.toHaveBeenCalled();
    expect(esc.defaultPrevented).toBe(true);
    // Once ended, Escape is no longer taken.
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(other).toHaveBeenCalledTimes(1);
    document.removeEventListener("keydown", other);
  });

  it("stop() ends tracking without a report", () => {
    const { el, end, stop } = setup();
    stop();
    el.dispatchEvent(pointer("pointerup", { pointerId: 1 }));
    expect(end).not.toHaveBeenCalled();
  });
});
