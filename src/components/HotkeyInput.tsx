// Capturing a hotkey combination.

import type { KeyboardEvent as ReactKeyboardEvent } from "react";

const MODIFIER_KEYS = new Set(["Alt", "AltGraph", "Control", "Shift", "Meta", "OS", "Super", "Hyper"]);
const IGNORED_KEYS = new Set(["Dead", "Unidentified", "Process"]);

const NUMPAD_CODE = /^Numpad([0-9]|Add|Subtract|Multiply|Divide|Decimal)$/;

/**
 * The physical key for letters, digits and numpad keys (unaffected by Shift, NumLock or
 * layout), else the key name.
 */
function keyName(e: KeyboardEvent): string {
  const code = e.code ?? "";
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (NUMPAD_CODE.test(code)) return code;
  if (e.key === " ") return "Space";
  return e.key.length === 1 ? e.key.toUpperCase() : e.key;
}

const FUNCTION_KEY = /^F([1-9]|1[0-9]|2[0-4])$/;

/**
 * e.g. "Alt+F10" or "Ctrl+Shift+S"; null while only modifiers are held, and for a key
 * without a modifier unless it is F1–F24 (a bare letter would hijack typing everywhere).
 */
export function formatHotkey(e: KeyboardEvent): string | null {
  if (!e.key || MODIFIER_KEYS.has(e.key) || IGNORED_KEYS.has(e.key)) return null;
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Super");
  const name = keyName(e);
  if (parts.length === 0 && !FUNCTION_KEY.test(name)) return null;
  parts.push(name);
  return parts.join("+");
}

interface Props {
  id: string;
  value: string;
  onChange: (hotkey: string) => void;
}

/** A read-only field: focus it and press the combination to record it. */
export function HotkeyInput({ id, value, onChange }: Props) {
  function onKeyDown(e: ReactKeyboardEvent<HTMLInputElement>) {
    if (e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) return; // keep keyboard navigation
    e.preventDefault();
    const hotkey = formatHotkey(e.nativeEvent);
    if (hotkey) onChange(hotkey);
  }

  return (
    <input
      id={id}
      className="ow-input ow-hotkey"
      type="text"
      readOnly
      value={value}
      onKeyDown={onKeyDown}
      title="Click here, then press the key combination"
      spellCheck={false}
    />
  );
}
