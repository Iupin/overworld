import { describe, expect, it } from "vitest";
import { hotkeyKeys, hotkeyLabel, mouseButtonName } from "./hotkeys";

describe("mouseButtonName", () => {
  it("names the middle and thumb buttons as the setting stores them", () => {
    expect(mouseButtonName(1)).toBe("MouseMiddle");
    expect(mouseButtonName(3)).toBe("Mouse4");
    expect(mouseButtonName(4)).toBe("Mouse5");
  });

  it("never names the left or right button", () => {
    expect(mouseButtonName(0)).toBeNull();
    expect(mouseButtonName(2)).toBeNull();
    expect(mouseButtonName(5)).toBeNull();
  });
});

describe("hotkeyLabel", () => {
  it("leaves keyboard hotkeys as they are", () => {
    expect(hotkeyLabel("Ctrl+Shift+F8")).toBe("Ctrl+Shift+F8");
    expect(hotkeyLabel("Ctrl+Shift++")).toBe("Ctrl+Shift++");
  });

  it("gives mouse buttons friendly names", () => {
    expect(hotkeyLabel("Mouse4")).toBe("Mouse 4 (back thumb button)");
    expect(hotkeyLabel("Ctrl+Mouse5")).toBe("Ctrl+Mouse 5 (forward thumb button)");
    expect(hotkeyLabel("Shift+MouseMiddle")).toBe("Shift+Middle mouse button");
  });

  it("reads mouse names in any case, as the settings file allows", () => {
    expect(hotkeyLabel("ctrl+mouse4")).toBe("ctrl+Mouse 4 (back thumb button)");
    expect(hotkeyLabel("MOUSEMIDDLE")).toBe("Middle mouse button");
    expect(hotkeyKeys("Alt+mouse5")).toEqual(["Alt", "Mouse 5"]);
  });
});

describe("hotkeyKeys", () => {
  it("splits a hotkey into its keys, with short mouse names", () => {
    expect(hotkeyKeys("Ctrl+Shift+F8")).toEqual(["Ctrl", "Shift", "F8"]);
    expect(hotkeyKeys("Ctrl+Mouse4")).toEqual(["Ctrl", "Mouse 4"]);
    expect(hotkeyKeys("MouseMiddle")).toEqual(["Middle click"]);
    expect(hotkeyKeys("Ctrl+Shift++")).toEqual(["Ctrl", "Shift", "+"]);
  });
});
