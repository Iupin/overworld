import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { formatHotkey, HotkeyInput } from "./HotkeyInput";

const key = (init: Partial<KeyboardEvent>) => init as KeyboardEvent;

describe("formatHotkey", () => {
  it("formats Alt+F10", () => {
    expect(formatHotkey(key({ altKey: true, key: "F10" }))).toBe("Alt+F10");
  });

  it("orders modifiers and upper-cases letters", () => {
    expect(formatHotkey(key({ ctrlKey: true, shiftKey: true, key: "s" }))).toBe("Ctrl+Shift+S");
  });

  it("returns null for a modifier on its own", () => {
    expect(formatHotkey(key({ key: "Alt" }))).toBeNull();
    expect(formatHotkey(key({ ctrlKey: true, key: "Control" }))).toBeNull();
    expect(formatHotkey(key({ shiftKey: true, key: "Shift" }))).toBeNull();
    expect(formatHotkey(key({ metaKey: true, key: "Meta" }))).toBeNull();
  });

  it("uses the physical key for letters and digits so Shift does not change them", () => {
    expect(formatHotkey(key({ ctrlKey: true, shiftKey: true, key: "!", code: "Digit1" }))).toBe(
      "Ctrl+Shift+1",
    );
  });

  it("names the space bar", () => {
    expect(formatHotkey(key({ altKey: true, key: " ", code: "Space" }))).toBe("Alt+Space");
  });
});

describe("HotkeyInput", () => {
  it("shows the current hotkey", () => {
    render(<HotkeyInput id="hk" value="Alt+F10" onChange={() => {}} />);
    expect(screen.getByRole("textbox")).toHaveValue("Alt+F10");
  });

  it("reports a pressed combination and ignores modifier-only presses", () => {
    const onChange = vi.fn();
    render(<HotkeyInput id="hk" value="Alt+F10" onChange={onChange} />);
    const input = screen.getByRole("textbox");

    fireEvent.keyDown(input, { key: "Control", ctrlKey: true });
    expect(onChange).not.toHaveBeenCalled();

    fireEvent.keyDown(input, { key: "s", code: "KeyS", ctrlKey: true, shiftKey: true });
    expect(onChange).toHaveBeenCalledWith("Ctrl+Shift+S");
  });
});
