import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import type { MediaFilter } from "../lib/items";
import MediaSwitch, { TRACK_INSET } from "./MediaSwitch";

// The track is laid out at x 100..160: stops at 110, 130, 150 (TRACK_INSET 10).
function layOut() {
  const track = document.querySelector<HTMLElement>(".ow-media-switch-track")!;
  track.getBoundingClientRect = () => ({ left: 100, width: 60, right: 160, top: 0, bottom: 20, height: 20, x: 100, y: 0, toJSON() {} }) as DOMRect;
  return track;
}

function Harness({ initial = "all", onChange }: { initial?: MediaFilter; onChange?: (v: MediaFilter) => void }) {
  const [value, setValue] = useState<MediaFilter>(initial);
  return (
    <MediaSwitch
      value={value}
      onChange={(v) => {
        setValue(v);
        onChange?.(v);
      }}
    />
  );
}

const radio = (name: string) => screen.getByRole("radio", { name });
const checked = () => screen.getAllByRole("radio").find((r) => r.getAttribute("aria-checked") === "true")?.getAttribute("aria-label");

function click(track: HTMLElement, x: number) {
  fireEvent.pointerDown(track, { clientX: x, pointerId: 1, button: 0, buttons: 1, isPrimary: true });
  fireEvent.pointerUp(window, { clientX: x, pointerId: 1, button: 0, buttons: 0 });
}

describe("MediaSwitch", () => {
  it("is a group of three radios, Videos, All and Screenshots, with All checked by default and only it in the tab order", () => {
    render(<Harness />);
    expect(screen.getByRole("radiogroup", { name: "Show" })).toBeInTheDocument();
    expect(screen.getAllByRole("radio").map((r) => r.getAttribute("aria-label"))).toEqual(["Videos", "All", "Screenshots"]);
    expect(checked()).toBe("All");
    expect(radio("All")).toHaveAttribute("tabindex", "0");
    expect(radio("Videos")).toHaveAttribute("tabindex", "-1");
    expect(radio("Screenshots")).toHaveAttribute("tabindex", "-1");
    expect(TRACK_INSET).toBe(10);
  });

  it("marks the three stops on the track and gives each a tooltip", () => {
    render(<Harness />);
    expect(document.querySelectorAll(".ow-media-switch-stop")).toHaveLength(3);
    expect(radio("Videos")).toHaveAttribute("data-tip", "Videos only");
    expect(radio("All")).toHaveAttribute("data-tip", "Videos and screenshots");
    expect(radio("Screenshots")).toHaveAttribute("data-tip", "Screenshots only");
  });

  it("does nothing for a click in the gap between an icon and the track", () => {
    const onChange = vi.fn();
    render(<Harness onChange={onChange} />);
    layOut();
    const group = screen.getByRole("radiogroup", { name: "Show" });
    fireEvent.pointerDown(group, { clientX: 96, pointerId: 1, button: 0, buttons: 1, isPrimary: true });
    fireEvent.pointerUp(window, { clientX: 96, pointerId: 1, button: 0, buttons: 0 });
    fireEvent.click(group, { clientX: 96 });
    expect(onChange).not.toHaveBeenCalled();
    expect(checked()).toBe("All");
  });

  it("goes to the stop nearest the click: from the middle, a click on the left goes left (no cycling)", () => {
    const onChange = vi.fn();
    render(<Harness onChange={onChange} />);
    const track = layOut();
    click(track, 108);
    expect(checked()).toBe("Videos");
    click(track, 152);
    expect(checked()).toBe("Screenshots");
    click(track, 131);
    expect(checked()).toBe("All");
    // Exactly between two stops: the middle.
    click(track, 140);
    expect(checked()).toBe("All");
    expect(onChange.mock.calls.map((c) => c[0])).toEqual(["videos", "screenshots", "all"]);
  });

  it("does not report a click on the stop already chosen", () => {
    const onChange = vi.fn();
    render(<Harness onChange={onChange} />);
    click(layOut(), 130);
    expect(onChange).not.toHaveBeenCalled();
  });

  it("goes to an end with a click on its icon", () => {
    render(<Harness />);
    fireEvent.click(document.querySelector(".ow-media-switch-icon.is-videos")!);
    expect(checked()).toBe("Videos");
    fireEvent.click(document.querySelector(".ow-media-switch-icon.is-screenshots")!);
    expect(checked()).toBe("Screenshots");
  });

  it("lets the knob be dragged; it follows the pointer and snaps to the nearest stop on release", () => {
    render(<Harness />);
    const track = layOut();
    const knob = document.querySelector<HTMLElement>(".ow-media-switch-knob")!;
    fireEvent.pointerDown(track, { clientX: 130, pointerId: 1, button: 0, buttons: 1, isPrimary: true });
    fireEvent.pointerMove(window, { clientX: 146, pointerId: 1, buttons: 1 });
    expect(knob.style.getPropertyValue("--at")).toBe("0.9");
    expect(document.querySelector(".ow-media-switch")).toHaveClass("is-dragging");
    fireEvent.pointerUp(window, { clientX: 146, pointerId: 1, buttons: 0 });
    expect(checked()).toBe("Screenshots");
    expect(knob.style.getPropertyValue("--at")).toBe("1");
    expect(document.querySelector(".ow-media-switch")).not.toHaveClass("is-dragging");
  });

  it("puts the knob back when a drag is cancelled with Escape", () => {
    render(<Harness />);
    const track = layOut();
    fireEvent.pointerDown(track, { clientX: 130, pointerId: 1, button: 0, buttons: 1, isPrimary: true });
    fireEvent.pointerMove(window, { clientX: 110, pointerId: 1, buttons: 1 });
    fireEvent.keyDown(window, { key: "Escape" });
    expect(checked()).toBe("All");
    expect(document.querySelector<HTMLElement>(".ow-media-switch-knob")!.style.getPropertyValue("--at")).toBe("0.5");
  });

  it("ignores a secondary-button press", () => {
    render(<Harness />);
    const track = layOut();
    fireEvent.pointerDown(track, { clientX: 110, pointerId: 1, button: 2, buttons: 2, isPrimary: true });
    fireEvent.pointerUp(window, { clientX: 110, pointerId: 1, button: 2, buttons: 0 });
    expect(checked()).toBe("All");
  });

  it("moves with Left / Right without wrapping, jumps with Home / End, and the focus follows", () => {
    render(<Harness />);
    radio("All").focus();
    fireEvent.keyDown(radio("All"), { key: "ArrowLeft" });
    expect(checked()).toBe("Videos");
    expect(radio("Videos")).toHaveFocus();
    fireEvent.keyDown(radio("Videos"), { key: "ArrowLeft" });
    expect(checked()).toBe("Videos");
    fireEvent.keyDown(radio("Videos"), { key: "End" });
    expect(checked()).toBe("Screenshots");
    expect(radio("Screenshots")).toHaveFocus();
    expect(radio("Screenshots")).toHaveAttribute("tabindex", "0");
    fireEvent.keyDown(radio("Screenshots"), { key: "ArrowRight" });
    expect(checked()).toBe("Screenshots");
    fireEvent.keyDown(radio("Screenshots"), { key: "Home" });
    expect(checked()).toBe("Videos");
    fireEvent.keyDown(radio("Videos"), { key: "ArrowRight" });
    expect(checked()).toBe("All");
  });

  it("chooses a radio a screen reader activates (a click without a pointer)", () => {
    render(<Harness />);
    fireEvent.click(radio("Screenshots"), { detail: 0 });
    expect(checked()).toBe("Screenshots");
  });

  it("lights the icon of the kinds shown", () => {
    const { rerender } = render(<MediaSwitch value="all" onChange={() => {}} />);
    const video = document.querySelector(".ow-media-switch-icon.is-videos")!;
    const camera = document.querySelector(".ow-media-switch-icon.is-screenshots")!;
    expect(video).toHaveClass("is-on");
    expect(camera).toHaveClass("is-on");
    rerender(<MediaSwitch value="videos" onChange={() => {}} />);
    expect(video).toHaveClass("is-on");
    expect(camera).not.toHaveClass("is-on");
  });

  it("is always drawn left to right", () => {
    render(<Harness />);
    expect(screen.getByRole("radiogroup")).toHaveAttribute("dir", "ltr");
  });
});
