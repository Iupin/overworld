// How save hotkeys are shown. The setting stores mouse buttons as `Mouse4` (back thumb
// button), `Mouse5` (forward thumb button) and `MouseMiddle`, after any modifiers
// (`Ctrl+Mouse4`); no key has those names. Keyboard hotkeys are shown as stored.

export type MouseButtonName = "Mouse4" | "Mouse5" | "MouseMiddle";

const MOUSE_BUTTONS: Record<MouseButtonName, { label: string; short: string }> = {
  Mouse4: { label: "Mouse 4 (back thumb button)", short: "Mouse 4" },
  Mouse5: { label: "Mouse 5 (forward thumb button)", short: "Mouse 5" },
  MouseMiddle: { label: "Middle mouse button", short: "Middle click" },
};

/**
 * The stored name of a `MouseEvent.button` (1 middle, 3 back, 4 forward); null for the left
 * (0) and right (2) buttons, which can never be the save hotkey, and anything else.
 */
export function mouseButtonName(button: number): MouseButtonName | null {
  switch (button) {
    case 1:
      return "MouseMiddle";
    case 3:
      return "Mouse4";
    case 4:
      return "Mouse5";
    default:
      return null;
  }
}

/** The stored name `part` stands for, in any case (Rust reads the setting that way too). */
function asMouseButtonName(part: string): MouseButtonName | null {
  const lower = part.toLowerCase();
  return (Object.keys(MOUSE_BUTTONS) as MouseButtonName[]).find((name) => name.toLowerCase() === lower) ?? null;
}

/** The parts of a hotkey string: modifiers, then the key ("Ctrl+Shift++" ends in "+"). */
function splitHotkey(hotkey: string): string[] {
  if (hotkey.endsWith("++")) return [...hotkey.slice(0, -2).split("+"), "+"];
  return hotkey.split("+");
}

/** The hotkey for people to read: `Ctrl+Mouse 4 (back thumb button)`, `Alt+F10`. */
export function hotkeyLabel(hotkey: string): string {
  return splitHotkey(hotkey)
    .map((part) => {
      const name = asMouseButtonName(part);
      return name ? MOUSE_BUTTONS[name].label : part;
    })
    .join("+");
}

/** The hotkey's keys for key caps: `["Ctrl", "Mouse 4"]`, `["Alt", "F10"]`. */
export function hotkeyKeys(hotkey: string): string[] {
  return splitHotkey(hotkey).map((part) => {
    const name = asMouseButtonName(part);
    return name ? MOUSE_BUTTONS[name].short : part;
  });
}
