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

  it("names numpad keys by their physical key, not the top-row digit", () => {
    expect(formatHotkey(key({ ctrlKey: true, key: "1", code: "Numpad1" }))).toBe("Ctrl+Numpad1");
    expect(formatHotkey(key({ altKey: true, key: "+", code: "NumpadAdd" }))).toBe("Alt+NumpadAdd");
    expect(formatHotkey(key({ ctrlKey: true, key: ".", code: "NumpadDecimal" }))).toBe(
      "Ctrl+NumpadDecimal",
    );
    expect(formatHotkey(key({ key: "5", code: "Numpad5" }))).toBeNull();
  });

  it("names the space bar", () => {
    expect(formatHotkey(key({ altKey: true, key: " ", code: "Space" }))).toBe("Alt+Space");
  });

  it("ignores a key without a modifier unless it is a function key", () => {
    expect(formatHotkey(key({ key: "s" }))).toBeNull();
    expect(formatHotkey(key({ key: " ", code: "Space" }))).toBeNull();
    expect(formatHotkey(key({ key: "1", code: "Digit1" }))).toBeNull();
    expect(formatHotkey(key({ key: "Enter" }))).toBeNull();
    expect(formatHotkey(key({ key: "F25" }))).toBeNull();
  });

  it("accepts a function key F1 to F24 on its own", () => {
    expect(formatHotkey(key({ key: "F9" }))).toBe("F9");
    expect(formatHotkey(key({ key: "F1" }))).toBe("F1");
    expect(formatHotkey(key({ key: "F24" }))).toBe("F24");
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

  it("ignores a bare letter so typing is never hijacked", () => {
    const onChange = vi.fn();
    render(<HotkeyInput id="hk" value="Alt+F10" onChange={onChange} />);
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "s", code: "KeyS" });
    expect(onChange).not.toHaveBeenCalled();
  });
});
